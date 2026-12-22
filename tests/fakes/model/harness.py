#!/usr/bin/env python3
"""A stand-in for a person's own terminal agent, as `k5 model draft <id>
--command <this>` adds it: a box that is typed into, and an answer given by
running the command it was told to run. Modelled on qwen.py.

It takes --session-id <id> (a new chat), --resume <id> (an old one) and
--model <llm> (as goose it gets --name <id> instead, and its GOOSE_MODE is
logged), prints what it got on its screen, and writes every start,
message, answer and stop as one JSON line to ~/.fake-harness/log.jsonl, so a
test can tell what reached it: its argv, the LLM, the chat id, whether its
model server (OPENAI_BASE_URL, e.g. tests/fakes/model/ollama.py) answered,
and the keys that stopped it. A chat's messages are kept in
~/.fake-harness/chats/<id>.json, so a reopened chat knows what was said.

It answers in a Thread by running `<cli> thread <address> "<answer>"`:
<address> is the [thread:NAME] of the message, else its own sidecar address
(from the "[k2 sidecar] You are <address>," line it was started with) when
the message says ping or wake. <cli> is the one the message names
("running: k5 thread"), else FAKE_HARNESS_CLI, else k5 or k2 on its PATH.

  "from 1 to 400"  counts with a line every 0.1 s until esc stops it
  "17 plus 25"     42
  "two numbers"    17 and 25, when this chat was asked 17 plus 25 before
  ping / wake      pong / awake, with how many messages this chat had
"""
import json
import os
import re
import select
import shutil
import subprocess
import sys
import termios
import time
import tty
import urllib.request

args, flags, i = sys.argv[1:], {}, 0
while i < len(args):
    if args[i].startswith("--") and i + 1 < len(args) and not args[i + 1].startswith("--"):
        flags[args[i]] = args[i + 1]
        i += 2
    else:
        flags[args[i]] = ""
        i += 1
if "--version" in flags:
    print("0.0.0-harness-stand-in")
    sys.exit(0)

home = os.path.join(os.path.expanduser("~"), ".fake-harness")
os.makedirs(os.path.join(home, "chats"), exist_ok=True)
LOG = os.path.join(home, "log.jsonl")
PID = os.getpid()


def log(event, **what):
    with open(LOG, "a") as f:
        f.write(json.dumps({"pid": PID, "at": round(time.time(), 3), "event": event, **what}) + "\n")


chat_id = flags.get("--resume") or flags.get("--session-id") or ""
chat = os.path.join(home, "chats", (chat_id or "none-%d" % PID) + ".json")
kept = json.load(open(chat)) if "--resume" in flags and os.path.exists(chat) else {"said": [], "address": ""}
said, own = kept["said"], {"address": kept.get("address", ""), "cli": ""}


def keep():
    json.dump({"said": said, "address": own["address"]}, open(chat, "w"))


# Its model server, as its own requests would reach it.
base = os.environ.get("OPENAI_BASE_URL", "")
served, served_error = None, None
if base:
    try:
        with urllib.request.urlopen(base.rstrip("/") + "/models", timeout=5) as r:
            served = [m["id"] for m in json.load(r)["data"]]
    except Exception as e:  # told on its screen and in its log, never hidden
        served_error = "%s: %s" % (type(e).__name__, e)
log(
    "start",
    argv=sys.argv[1:],
    model=flags.get("--model"),
    session_id=flags.get("--session-id"),
    resume=flags.get("--resume"),
    resumed_messages=len(said),
    base_url=base,
    api_key_set=bool(os.environ.get("OPENAI_API_KEY")),
    # Standing in for Goose too: whether it would ask before a tool call.
    goose_mode=os.environ.get("GOOSE_MODE"),
    served=served,
    served_error=served_error,
    cwd=os.getcwd(),
)

out = lambda s: (sys.stdout.write(s), sys.stdout.flush())
old = termios.tcgetattr(0)
tty.setcbreak(0)
out("Harness stand-in: model %s, %s\r\n" % (flags.get("--model", "-"), ("chat %s reopened (%d messages)" % (chat_id, len(said))) if "--resume" in flags else "new chat %s" % (chat_id or "-")))
out("model server %s: %s\r\n" % (base or "-", ("%d LLMs" % len(served)) if served is not None else (served_error or "not asked")))
out("\x1b[?2004h> ")


def key(wait):
    r, _, _ = select.select([0], [], [], wait)
    return os.read(0, 65536).decode("utf-8", "replace") if r else ""


def escapes(raw):
    """The lone esc presses in what was read: not a paste's brackets."""
    return len(re.findall(r"\x1b(?!\[)", raw))


def cli_for(text):
    told = re.search(r"running: (\S+) thread", text)
    if told:
        own["cli"] = told.group(1)
    for name in (own["cli"], os.environ.get("FAKE_HARNESS_CLI", ""), "k5", "k2"):
        if name and shutil.which(name):
            return name
    return ""


def answer_in_thread(addr, answer, text):
    cli = cli_for(text)
    if not cli:
        log("reply", addr=addr, text=answer, rc=None, out="no k5 or k2 on PATH")
        out("\r\nno k5 or k2 on PATH\r\n> ")
        return
    r = subprocess.run([cli, "thread", addr, answer], capture_output=True, text=True)
    got = (r.stdout + r.stderr).strip()[:300]
    log("reply", addr=addr, text=answer, cli=cli, rc=r.returncode, out=got)
    out("\r\nran: %s thread %s (%d)\r\n%s\r\n> " % (cli, addr, r.returncode, got.replace("\n", "\r\n")))


def work(text):
    """One message: kept, logged, and answered as the module says."""
    said.append(text)
    pointer = text.startswith("[k2 sidecar]")
    me = re.search(r"You are (\S+?),", text) or re.search(r"opened for (\S+)", text)
    if pointer and me:
        own["address"] = me.group(1)
    keep()
    log("message", text=text, chat=chat_id)
    addr = re.search(r"\[thread:([^\]]+)\]", text)
    if "from 1 to 400" in text:
        log("working", chat=chat_id)
        for n in range(1, 401):
            out("\r\n%d" % n)
            raw = key(0.1)
            if escapes(raw):
                log("interrupted", line=n, escapes=escapes(raw))
                # A second press, as a stop key of two sends it, is read too.
                more = escapes(key(0.5))
                if more:
                    log("key", name="esc", count=more)
                out("\r\nstopped\r\n> ")
                return
        log("finished", chat=chat_id)
        out("\r\n> ")
        return
    if "17 plus 25" in text:
        answer = "42"
    elif "two numbers" in text:
        answer = "17 and 25" if any("17 plus 25" in s for s in said[:-1]) else "I don't know"
    elif re.search(r"\bping\b", text):
        answer = "pong (%d messages in this chat)" % len(said)
    elif re.search(r"\bwake\b", text):
        answer = "awake (%d messages in this chat)" % len(said)
    else:
        answer = None
    # A Thread's message is answered there; ping and wake in its own Thread.
    to = addr.group(1) if addr else ("" if pointer else own["address"])
    if answer and to:
        answer_in_thread(to, answer, text)
    else:
        out("\r\n" + (answer or "ok") + "\r\n> ")


try:
    box = ""
    while True:
        k = key(3600)
        if not k:
            continue
        lone = escapes(k)
        if lone:
            log("key", name="esc", count=lone)
        for part in re.split(r"(\x1b\[20[01]~|\r|\n)", k):
            if part in ("\r", "\n"):
                if box.strip():
                    text, box = box, ""
                    work(text)
            elif part and not part.startswith("\x1b[20"):
                box += part.replace("\x1b", "")
                out(part.replace("\x1b", ""))
finally:
    log("exit")
    termios.tcsetattr(0, termios.TCSADRAIN, old)
