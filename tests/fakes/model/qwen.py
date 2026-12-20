#!/usr/bin/env python3
"""A stand-in for a terminal agent (Qwen Code's flags): a box that is typed
into, and an answer given by running the command it was told to run.

What it does wrong can be switched on, for the tests of what a person is told,
with FAKE_QWEN in its environment:
  closes    ends at once            slow     says it is ready after 1 s
  two       needs two Returns       asks     asks before it runs a command
  quiet     answers in its terminal only
  late      answers after 40 s, with a clock on its screen
  stubborn  esc doesn't stop it
"""
import json
import os
import re
import select
import subprocess
import sys
import termios
import time
import tty

wrong = os.environ.get("FAKE_QWEN", "")
args, flags, i = sys.argv[1:], {}, 0
while i < len(args):
    if args[i].startswith("--") and i + 1 < len(args) and not args[i + 1].startswith("--"):
        flags[args[i]] = args[i + 1]
        i += 2
    else:
        flags[args[i]] = ""
        i += 1
if "--version" in flags:
    print("0.0.0-stand-in")
    sys.exit(0)
if wrong == "closes":
    print("no such LLM")
    sys.exit(3)
store = os.path.join(os.path.expanduser("~"), ".fake-qwen")
os.makedirs(store, exist_ok=True)
chat = os.path.join(store, (flags.get("--session-id") or flags.get("--resume") or "none") + ".json")
said = json.load(open(chat)) if "--resume" in flags and os.path.exists(chat) else []
told = flags.get("--append-system-prompt", "")

out = lambda s: (sys.stdout.write(s), sys.stdout.flush())
old = termios.tcgetattr(0)
tty.setcbreak(0)
out("Qwen stand-in (%s)\r\n" % flags.get("--model", "its own LLM"))
if wrong == "slow":
    time.sleep(1)
out("\x1b[?2004h> ")


def key(wait):
    r, _, _ = select.select([0], [], [], wait)
    return os.read(0, 65536).decode("utf-8", "replace") if r else ""


def work(text):
    """One message: its answer, by the command it was told."""
    said.append(text)
    json.dump(said, open(chat, "w"))
    addr = re.search(r"\[thread:([^\]]+)\]", text)
    if "from 1 to 400" in text:
        for n in range(1, 401):
            out("\r\n%d" % n)
            if key(0.1) == "\x1b" and wrong != "stubborn":
                out("\r\nstopped\r\n> ")
                return
        return
    answer = "42" if "17 plus 25" in text else "17 and 25" if "two numbers" in text and any("17 plus 25" in s for s in said[:-1]) else "hello"
    for n in range(40 if wrong == "late" and "17 plus 25" in text else 0):
        time.sleep(1)
        out("\r\nthinking %d s" % (n + 1))
    how = re.search(r"running: (\S+) thread", text) or re.search(r": (\S+) thread NAME \"", told)
    if wrong == "quiet" or not addr or not how:
        out("\r\n" + answer + "\r\n> ")
        return
    if wrong == "asks" and "--yolo" not in flags:
        out("\r\nAllow this command to run?\r\n  1. Yes, allow once\r\n  2. No\r\n")
        key(600)
        return
    r = subprocess.run([how.group(1), "thread", addr.group(1), answer], capture_output=True, text=True)
    out("\r\nran: %s thread %s (%d)\r\n%s\r\n> " % (how.group(1), addr.group(1), r.returncode, (r.stdout + r.stderr).strip()[:300].replace("\n", "\r\n")))


try:
    box, returns = "", 0
    while True:
        k = key(3600)
        if not k:
            continue
        for part in re.split(r"(\x1b\[20[01]~|\r|\n)", k):
            if part in ("\r", "\n"):
                returns += 1
                if box.strip() and returns >= (2 if wrong == "two" else 1):
                    text, box, returns = box, "", 0
                    work(text)
            elif part and not part.startswith("\x1b"):
                box, returns = box + part, 0
                out(part)
finally:
    termios.tcsetattr(0, termios.TCSADRAIN, old)
