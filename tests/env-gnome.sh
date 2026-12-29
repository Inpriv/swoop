# source me: env-gnome.sh DIR   (after gnome-session.sh DIR has started)
export XDG_RUNTIME_DIR=$1 WAYLAND_DISPLAY=wayland-g XDG_CURRENT_DESKTOP=GNOME XDG_SESSION_TYPE=wayland NO_AT_BRIDGE=1 GTK_A11Y=none
export XDG_CONFIG_HOME=$1/cfg XDG_STATE_HOME=$1/state XDG_DATA_HOME=$1/data OPENROUTER_API_KEY=sk-test
export DBUS_SESSION_BUS_ADDRESS=$(cat $1/bus-address) DBUS_SYSTEM_BUS_ADDRESS=$(cat $1/system-address)
export DISPLAY=$(sed -n 's/.*Using public X11 display \(:[0-9]*\).*/\1/p' $1/shell.log)
unset SWAYSOCK GDK_BACKEND GSK_RENDERER XAUTHORITY
XAUTHORITY=$(ls -t $1/.mutter-Xwaylandauth.* 2>/dev/null | head -1); [ -n "$XAUTHORITY" ] && export XAUTHORITY
dbus-update-activation-environment WAYLAND_DISPLAY DISPLAY XAUTHORITY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE XDG_RUNTIME_DIR XDG_CONFIG_HOME XDG_DATA_HOME
