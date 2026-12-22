#!/usr/bin/env python3
"""A stand-in for matrix.py in selftest.sh's run-all check: the rows run
until TERM; the unpin rows end at once. Each step logged ($FAKE_LOG) and
printed."""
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
say('matrix: running')
time.sleep(120)
say('matrix: never cut off')
