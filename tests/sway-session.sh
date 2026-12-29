#!/bin/sh
# Starts a headless Sway for tests: sway-session.sh DIR [WxH]
D=$1; mkdir -p "$D"; chmod 700 "$D"
cat > "$D/config" <<C
output HEADLESS-1 resolution ${2:-1920x1080} position 0 0
output * bg #5d6f80 solid_color
default_border none
xwayland disable
C
unset DISPLAY WAYLAND_DISPLAY
export XDG_RUNTIME_DIR="$D" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman XDG_CURRENT_DESKTOP=sway SWAYSOCK="$D/sway.sock"
exec sway --unsupported-gpu -c "$D/config" > "$D/sway.log" 2>&1
