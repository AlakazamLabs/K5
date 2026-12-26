"""An agent CLI that takes a while to go on with an old conversation. Until it
is ready it reads what is typed and drops it, as a CLI does that draws its
screen again when the conversation has been read.

Its folder has `slow`: "<seconds> <early|blank>". `early`: its input box is on
the screen from the start; `blank`: nothing is, and bracketed paste is off.
It writes one JSON line for each thing that happens to `log`.
"""
import json, os, select, sys, time, tty

wait, look = open("slow").read().split()
log = open("log", "a", buffering=1)
start = time.monotonic()
tty.setraw(0)


def note(what, text):
    log.write(json.dumps({"at": round(time.monotonic() - start, 2), what: text}) + "\n")


def out(s):
    sys.stdout.write(s)
    sys.stdout.flush()


def draw(rows, box=""):
    rule = "─" * 60
    out("\x1b[2J\x1b[H" + "\r\n".join(rows + [rule, "❯\u00a0" + box, rule, "  ? for shortcuts"]))


# A message on the command line is the first turn.
first = sys.argv[-1] if len(sys.argv) > 1 and "[from " in sys.argv[-1] else ""
if look == "early":
    out("\x1b[?2004h")
    draw(["an old conversation"])
ready = start + float(wait)
while time.monotonic() < ready:
    if select.select([0], [], [], 0.05)[0]:
        note("lost", os.read(0, 65536).decode("utf-8", "replace"))
out("\x1b[?2004h")
if first:
    note("got", first)
draw(["an old conversation", "ready"])
box = ""
while True:
    data = os.read(0, 65536).decode("utf-8", "replace")
    if not data:
        break
    for mark in ("\x1b[200~", "\x1b[201~"):
        data = data.replace(mark, "")
    for part in data.replace("\r", "\0\r\0").split("\0"):
        if part != "\r":
            box += part
        elif box:
            note("got", box)
            box = ""
    draw(["an old conversation", "ready"], box.split("\n")[0][:50])
