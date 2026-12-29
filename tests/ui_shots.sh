#!/bin/bash
# Drives the real app through its states and saves a screenshot of each.
cd "$(dirname "$0")/.."; . tests/env.sh ${1:-/tmp/s1}; unset GSK_RENDERER GTK_A11Y
target/release/swoop quit 2>/dev/null; pkill -f fake_openrouter; pkill -f tests/pad.py
cat > /tmp/ui.json <<'J'
["type Dear Ana, the tide tables are attached.\\nHigh water is at 14:20 on Thursday.\nsay The draft is ready. Two things are worth a look before it goes out",
 {"text":"point 180 60 The date looks wrong\nclick 500 992 Send\n","ttft":900},
 {"text":"done Sent the tide tables to Ana","ttft":300}]
J
setsid python3 tests/fake_openrouter.py 8901 --script /tmp/ui.json --ttft 700 --gap 12 >/tmp/fake.out 2>&1 &
setsid ${SWOOP_PYTHON:-/usr/bin/python3} tests/pad.py /tmp/pad.json >/dev/null 2>&1 &
sleep 2; target/release/swoop open; sleep 0.8; grim /tmp/u1.png
target/release/swoop do "send Ana the tide tables" > /tmp/do.out 2>&1 &
sleep 0.5; grim /tmp/u2.png; sleep 1.3; grim /tmp/u3.png; sleep 2.2; cp /tmp/fake_last.jpg /tmp/seen.jpg; grim /tmp/u4.png; target/release/swoop yes; sleep 0.45; grim /tmp/u5.png; sleep 1; grim /tmp/u6.png
cat /tmp/pad.json; echo; grep -c . /tmp/do.out
