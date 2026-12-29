#!/bin/sh
# Answers GNOME's permission window once, the way a person would. Run after env-gnome.sh.
T="${SWOOP_PYTHON:-/usr/bin/python3} $(dirname "$0")/gnome_tool.py"
rm -f "$XDG_STATE_HOME/swoop/gnome-permission"
"${SWOOP_BIN:-$(dirname "$0")/../target/release/swoop}" doctor > "$XDG_RUNTIME_DIR/allow.log" 2>&1 &
sleep "${1:-4}"
eval "$($T windows | sed -n 's/.*xdg-desktop-portal-gnome.*"r": \[\([0-9]*\), \([0-9]*\), \([0-9]*\), .*/X=\1 Y=\2 W=\3/p' | tail -1)"
$T click $((X + W - 77)) $((Y + 157)); sleep .5; $T click $((X + W - 45)) $((Y + 23)); wait
grep -E 'Desktop|Screenshots' "$XDG_RUNTIME_DIR/allow.log"
