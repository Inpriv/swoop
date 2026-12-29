#!/bin/bash
# Draws every kind of mark on the test page and saves a screenshot: marks.sh DIR OUT
cd "$(dirname "$0")/.."; . tests/env.sh ${1:-/tmp/s1}; unset GSK_RENDERER GTK_A11Y
S=target/release/swoop
cat > /tmp/marks.json <<'J'
["click 175 306 Search trains\ncircle 716 124 Direct, €14.50\nbox 176 306 Starts the search\nunderline 220 383 Good to know\nbox 568 367 The view\narrow 476 305 Zoom in\nsquare 790 317\nbox 136 430 470 621 The sale\nunderline 200 556 Worth it\ncircle 230 491\ncircle 26 65\nbox 547 499 Month\ncircle 257 657 New here\ndone Marked twelve things"]
J
mkdir -p $1/cfg/swoop; printf '[api]\nbase_url = "http://127.0.0.1:8902/api/v1"\n' > $1/cfg/swoop/config.toml
setsid python3 tests/fake_openrouter.py 8902 --script /tmp/marks.json --ttft 300 --gap 3 >/tmp/fake2.out 2>&1 & A=$!
setsid google-chrome --ozone-platform=wayland --app=file://$PWD/tests/fit.html --user-data-dir=$1/chrome --no-first-run --disable-gpu --disable-infobars --test-type=webdriver >/dev/null 2>&1 & C=$!
sleep 5; swaymsg -q 'fullscreen enable'; sleep .6
$S open; sleep .8; $S do "show me around" > /tmp/marks.out 2>&1 & sleep ${3:-3.2}; grim $2; $S quit; kill $A $C; cat /tmp/marks.out
