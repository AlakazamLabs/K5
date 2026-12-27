#!/usr/bin/env python3
"""A stand-in for an agent's CLI that asks questions, for terminal_tests.

It draws one scene after another, takes the keys the scene takes, and writes
down every byte it was sent, one JSON object a line:

  {"ev": "key", "hex": "..."}    one read from the terminal
  {"ev": "took", "scene": 0, "choice": 1}
  {"ev": "sent", "text": "..."}  a line of text, with its Enter

argv: <scenes file> <log file>. The scenes file is {"n": 1, "scenes": [...]};
a test swaps the scenes by writing it again with another n. A scene:

  rows    what is drawn; "@1 " at a choice's start is its marker,
          "@box" the line that is typed on
  on, off the marker of the highlighted choice and of the others
  takes   "digits" (one takes a choice at once), "arrows" (then Enter),
          "text", or "nothing"; Esc ends any question, as Claude's does
  after   seconds the idle screen shows before it
With no scene left it shows Claude's input box.
"""
import json
import os
import re
import select
import sys
import termios
import time
import tty

SCENES, LOG = sys.argv[1:3]
RULE = "─" * 100
IDLE = {"rows": [RULE, "❯\u00a0@box", RULE, "  ? for shortcuts"], "takes": "text"}

scenes, seen, at, on, box, shown = [], None, 0, 1, "", IDLE


def note(**event):
    with open(LOG, "a") as f:
        f.write(json.dumps(event) + "\n")


def draw():
    rows = []
    for row in shown["rows"]:
        m = re.search(r"@(\d) ", row)
        if m:
            mark = shown.get("on", "❯ ") if int(m[1]) == on else shown.get("off", "  ")
            row = row[: m.start()] + mark + row[m.end():]
        rows.append(row.replace("@box", box or shown.get("empty", "")))
    sys.stdout.write("\x1b[2J\x1b[H" + "\r\n".join(rows))
    sys.stdout.flush()


def show():
    global shown, on, box
    on, box = 1, ""
    nxt = scenes[at] if at < len(scenes) else IDLE
    if nxt.get("after"):
        shown = IDLE
        draw()
        time.sleep(nxt["after"])
    shown = nxt
    draw()


def went(**event):
    global at
    note(**event)
    if shown is not IDLE:
        at += 1
        show()
    else:
        draw()


def look():
    global scenes, seen, at
    try:
        new = json.load(open(SCENES))
    except (OSError, ValueError):
        return
    if new["n"] != seen:
        scenes, seen, at = new["scenes"], new["n"], 0
        show()


def take(data):
    global on, box
    note(ev="key", hex=data.hex())
    takes = shown["takes"]
    count = len([r for r in shown["rows"] if re.search(r"@\d ", r)])
    if data == b"\x1b" and shown is not IDLE:
        went(ev="esc", scene=at)
    elif takes == "digits" and data.isdigit() and 1 <= int(data) <= count:
        went(ev="took", scene=at, choice=int(data))
    elif takes == "arrows":
        if data in (b"\x1b[A", b"\x1b[B"):
            on = max(1, min(count, on + (1 if data == b"\x1b[B" else -1)))
            draw()
        elif data == b"\r":
            went(ev="took", scene=at, choice=on)
    elif takes == "text":
        for part in re.split(rb"(\r)", data.replace(b"\x1b[200~", b"").replace(b"\x1b[201~", b"")):
            if part == b"\r":
                text = box
                box = ""
                went(ev="sent", text=text)
            else:
                box += part.decode("utf-8", "replace")
        draw()


old = termios.tcgetattr(0)
tty.setraw(0)
try:
    sys.stdout.write("\x1b[?2004h")
    draw()
    while True:
        look()
        if select.select([0], [], [], 0.02)[0]:
            chunk = os.read(0, 65536)
            if not chunk:
                break
            take(chunk)
finally:
    termios.tcsetattr(0, termios.TCSANOW, old)
