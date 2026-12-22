#!/usr/bin/env python3
"""A stand-in for matrix.py in selftest.sh's run-all check: the rows run
until TERM, or with $FAKE_MATRIX_RULE pass at once after adding that line
to the stand-in ruleset; the unpin rows end at once. Each step logged
($FAKE_LOG) and printed."""
import os, signal, sys, time


def say(m):
    print(m, flush=True)
    with open(os.environ['FAKE_LOG'], 'a') as f:
        f.write(m + '\n')


if any('unpin_' in a for a in sys.argv):
    say('matrix: the unpin rows')
    sys.exit(0)


def term(*_):
    say('matrix: TERM, its VM released')
    sys.exit(1)


signal.signal(signal.SIGTERM, term)
if os.environ.get('FAKE_MATRIX_RULE'):
    with open(os.environ['FAKE'] + '/ruleset', 'a') as f:
        f.write(os.environ['FAKE_MATRIX_RULE'] + '\n')
    say('matrix: all rows ok, a rule left behind')
    sys.exit(0)
say('matrix: running')
time.sleep(120)
say('matrix: never cut off')
