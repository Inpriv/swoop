#!/bin/sh
# Starts a headless GNOME for tests: [SECOND=WxH] gnome-session.sh DIR [WxH]
# Needs gnome-shell, pipewire, wireplumber, xdg-desktop-portal-gnome and python-dbusmock
# (stand-ins for the system services a container does not have).
D=$1; mkdir -p "$D/cfg" "$D/state"; chmod 700 "$D"
unset DISPLAY WAYLAND_DISPLAY SWAYSOCK DBUS_SESSION_BUS_ADDRESS GDK_BACKEND GSK_RENDERER
export XDG_RUNTIME_DIR="$D" XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=GNOME XDG_CONFIG_HOME="$D/cfg" XDG_STATE_HOME="$D/state" XDG_DATA_HOME="$D/data" NO_AT_BRIDGE=1
export HERE="$(cd "$(dirname "$0")" && pwd)" SIZE="${2:-1920x1080}" MOCK="${SWOOP_PYTHON:-/usr/bin/python3} -m dbusmock"
exec dbus-run-session -- sh -c '
  D=$XDG_RUNTIME_DIR; SESSION=$DBUS_SESSION_BUS_ADDRESS; echo "$SESSION" > "$D/bus-address"
  dbus-daemon --session --fork --print-address > "$D/system-address"
  export DBUS_SYSTEM_BUS_ADDRESS=$(cat "$D/system-address")
  for t in logind upower; do $MOCK --system --template $t > "$D/mock-$t.log" 2>&1 & done; sleep 1.2
  gsettings set org.gnome.desktop.interface enable-animations "${ANIMATIONS:-true}"
  gsettings set org.gnome.shell welcome-dialog-last-shown-version 999
  gsettings set org.gnome.desktop.session idle-delay 0
  # A key that is let go late on a busy machine must not count twice.
  gsettings set org.gnome.desktop.peripherals.keyboard repeat false
  gsettings set org.gnome.shell enabled-extensions "['"'"'swoop@inpriv.xyz'"'"']"
  pipewire > "$D/pipewire.log" 2>&1 &
  sleep 0.5; (wireplumber -c policy.conf || wireplumber) > "$D/wireplumber.log" 2>&1 &
  # GNOME starts this through systemd, which is not here. It tells X11 windows how far
  # to scale up. It starts after the shell, when Xwayland can be used.
  (for x in /usr/libexec/gsd-xsettings /usr/lib/gsd-xsettings; do [ -x $x ] && sleep 6 && set -- "$D" && . "$HERE/env-gnome.sh" && exec $x; done) > "$D/xsettings.log" 2>&1 &
  exec gnome-shell --headless --unsafe-mode --wayland-display=wayland-g --virtual-monitor "$SIZE" ${SECOND:+--virtual-monitor $SECOND} > "$D/shell.log" 2>&1'
