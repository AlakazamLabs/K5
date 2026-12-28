#!/usr/bin/env python3
"""A stand-in Admin Agent in its own terminal: what arrives goes line by line
into <dir>/inbox; each order <dir>/<n>.order (a JSON list of words) is run as
the CLI from here, with this terminal's own rights, its answer in <n>.done.

standin_admin.py <dir> <bash> <cli>"""
import json, os, subprocess, sys, threading, time

where, bash, cli = sys.argv[1:]


def listen():
    with open(where + "/inbox", "a") as inbox:
        for line in sys.stdin:
            inbox.write(line)
            inbox.flush()


with open(where + "/env", "w") as has:
    # Names only: some of the values are its rights.
    has.write(" ".join(sorted(k for k in os.environ if k.startswith(("K2_", "K5_")))) + f"; its port {os.environ.get('K2_PORT')}")
threading.Thread(target=listen, daemon=True).start()
print("ready", flush=True)
n = 1
while True:
    order = f"{where}/{n}.order"
    if not os.path.exists(order):
        time.sleep(0.05)
        continue
    r = subprocess.run([bash, cli, *json.load(open(order))], capture_output=True, text=True, stdin=subprocess.DEVNULL)
    with open(f"{where}/{n}.new", "w") as f:
        json.dump({"code": r.returncode, "out": r.stdout, "err": r.stderr}, f)
    os.rename(f"{where}/{n}.new", f"{where}/{n}.done")
    n += 1
