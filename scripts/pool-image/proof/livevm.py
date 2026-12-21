#!/usr/bin/env python3
"""livevm.py NETWORK TIMEOUT -- argv...: one VM for live.sh, in the
background. Prints `KEY <key>`, then `READY` once the guest is up, the job's
output, `END <its end>`, and releases the VM. Killed (SIGKILL), it releases
nothing: that is live.sh's "the node went away". Host and image from
LIVE_HOST and LIVE_IMAGE; the grant key is testpins.py's."""
import json, os, sys, threading, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rootplay, testpins

i = sys.argv.index('--')
net, t, argv = sys.argv[1], int(sys.argv[2]), sys.argv[i + 1:]
v = rootplay.Vm(rootplay.make_grant(testpins.key('grant'), os.environ['LIVE_HOST'], os.environ['LIVE_IMAGE'], network=net, max_secs=max(60, t)))
print('KEY', v.key, flush=True)
out = lambda s, b: (sys.stdout.buffer.write(b), sys.stdout.flush())
j = threading.Thread(target=lambda: v.job(argv, timeout=t, sink=out), daemon=True)
j.start()
while v.ready is None and j.is_alive():
    time.sleep(0.05)
print('READY' if v.ready else 'NOT READY', flush=True)
j.join()
print('END', json.dumps(v.end), flush=True)
v.release()
print('RELEASED', flush=True)
