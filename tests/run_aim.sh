#!/bin/sh
# usage: run_aim.sh N SIZE  (session env already set)
${SWOOP_PYTHON:-/usr/bin/python3} tests/aim.py $1 $2 --full > /tmp/aim.out 2>&1 &
P=$!; sleep ${START:-3}; timeout 90 ${SWOOP_BIN:-target/release/swoop} do --here "click every target" > /tmp/do.out; tail -${3:-3} /tmp/do.out
python3 tests/aim_report.py /tmp/aim.out; kill $P
