#!/usr/bin/env python3
"""A stand-in for an agent's CLI, for held_prompt_tests.

It draws the screens of Claude Code, Codex and Cursor (an input box, a
permission prompt, a question menu), takes typed input the way they do, and writes what
it received to a log, one JSON object a line:

  {"ev": "key", "hex": "..."}       bytes typed while a prompt was open
  {"ev": "answered", "by": "enter"} an Enter that picked the open prompt's option
  {"ev": "submit", "text": "..."}   the text in its input box, sent with Enter

argv: <claude|codex|cursor-agent> <scene file> <log file>. A test changes the scene by
writing "<number> <scene>" to the scene file. Every byte it reads, whatever
the scene, goes to "<log file>.bytes" too (hex).
"""
import json
import os
import select
import sys
import termios
import tty

KIND, SCENE_FILE, LOG_FILE = sys.argv[1:4]
COLS = 100
RULE = "─" * COLS

CLAUDE_RM = [
    RULE,
    " Bash command",
    "",
    "   rm -rf build/cache",
    "   Remove the build cache",
    "",
    " Do you want to proceed?",
    " ❯ 1. Yes",
    "   2. Yes, and don't ask again for rm commands in /tmp/demo",
    "   3. No",
    "",
    " Esc to cancel · Tab to amend",
]
# The next request's prompt.
CLAUDE_RM2 = [r.replace("build/cache", "old/logs").replace("the build cache", "the old logs") for r in CLAUDE_RM]
CLAUDE_QUESTION = [
    RULE,
    " ☐ Colour",
    "",
    "Which colour should the button be?",
    "",
    "❯ 1. Red",
    "     The brand's own",
    "  2. Blue",
    "     As it is today",
    "  3. Type something.",
    RULE,
    "  4. Chat about this",
    "",
    "Enter to select · ↑/↓ to navigate · Esc to cancel",
]
CODEX_RM = [
    "  Would you like to run the following command?",
    "",
    "  $ rm -rf build/cache",
    "",
    "› 1. Yes, proceed (y)",
    "  2. Yes, and don't ask again for commands that start with `rm` (p)",
    "  3. No, and tell Codex what to do differently (esc)",
    "",
    "  Press enter to confirm or esc to cancel",
]
CURSOR_TOOL = [
    RULE,
    " notes: add_note",
    "",
    " Run this MCP tool?",
    "  → Run (once) (y)",
    "    Allowlist MCP Tool (tab)",
    "    Reject & propose changes (p)",
    "    Skip (esc or n)",
]
CURSOR_SANDBOX = [
    RULE,
    " $ npm install",
    "",
    " Run this command outside the sandbox?",
    "  → Run outside sandbox (once) (y)",
    "    Run in Sandbox (shift+tab)",
    "    Skip & tell the agent what to do instead (esc or n)",
]
CLAUDE_TRUST = [
    RULE,
    " Do you trust the files in this folder?",
    "",
    " /tmp/demo",
    "",
    " ❯ 1. Yes, proceed",
    "   2. No, exit",
    "",
    " Enter to confirm · Esc to exit",
]
QUOTED = [
    "⏺ It stopped at this prompt:",
    "",
    "  Do you want to proceed?",
    "  ❯ 1. Yes",
    "    2. Yes, and don't ask again",
    "    3. No",
    "",
    "  Esc to cancel · Tab to amend",
    "",
]

UNKNOWN_MENU = ["Pick a color", "", "❯ 1. Red", "  2. Blue"]
PROSE = [
    "⏺ Do you want to proceed with the plan? Action required: none.",
    "",
    "> 1. First item",
    "> 2. Second item",
    "",
    "  Press enter to confirm is what the old page said.",
]

scene, seen, box, history, pending = "idle", "", "", [], b""


def note(**event):
    with open(LOG_FILE, "a") as f:
        f.write(json.dumps(event) + "\n")


def prompt():
    if scene in ("idle", "quoted", "trap", "other", "prose", "newbox", "status", "lookalike", "unboxed"):
        return None
    if scene == "menu":
        return UNKNOWN_MENU
    if KIND == "codex":
        return CODEX_RM
    if KIND == "cursor-agent":
        return CURSOR_SANDBOX if scene == "sandbox" else CURSOR_TOOL
    if scene == "trust":
        return CLAUDE_TRUST
    return {"question": CLAUDE_QUESTION, "rm2": CLAUDE_RM2}.get(scene, CLAUDE_RM)


def input_box():
    lines = box.split("\n")
    # `newbox`: another version of the CLI, that draws its box another way.
    new = scene == "newbox"
    if KIND == "codex":
        first = lines[0] if box else "Ask Codex to do anything"
        return ["", "› " + first] + ["  " + l for l in lines[1:]] + ["", "  gpt-5, high" if new else "  gpt-5 · 97% context left"]
    if KIND in ("gemini", "agy"):
        return [RULE, "> " + lines[0]] + ["  " + l for l in lines[1:]] + [RULE, " " * 60 + "auto · model-3"]
    if KIND == "cursor-agent":
        rows = [("  → " if i == 0 else "    ") + l for i, l in enumerate(lines if box else ["Add a follow-up"])]
        return ["  " + "▄" * 96] + rows + ["  " + "▀" * 96, "  Composer 2 · 12%"]
    # Claude Code puts a no-break space after its glyph.
    rows = [RULE, ("» " if new else "❯\u00a0") + lines[0]] + ["  " + l for l in lines[1:]] + [RULE]
    if scene == "status":
        # A person's own status line, and no row of Claude's under it.
        return rows + ["  Ship it today?", "  1. Yes", "  2. No", "  ❯ main"]
    return rows + ["  All commands with ctrl+k" if new else "  ? for shortcuts"]


def draw():
    rows = ["fake-agent-cli " + (seen or "0"), ""]
    if scene == "quoted":
        rows += CURSOR_TOOL + [""] if KIND == "cursor-agent" else QUOTED
    rows += history[-4:]
    # `lookalike`: text that draws a list of choices. `unboxed`: a picture of
    # a prompt is the last thing there, with no box under it.
    views = {"other": ["  Background tasks", "", "  (none)"], "prose": PROSE, "lookalike": ["  The old menu was:", "  → Keep (y)", "    Drop (n)"], "unboxed": QUOTED}
    rows += views.get(scene) or prompt() or input_box()
    sys.stdout.write("\x1b[2J\x1b[H" + "\r\n".join(rows))
    sys.stdout.flush()


def look_at_scene():
    global scene, seen
    try:
        words = open(SCENE_FILE).read().split()
    except OSError:
        return
    if len(words) == 2 and words[0] != seen:
        seen, scene = words
        draw()


def take(data):
    """One read from the terminal."""
    global scene, box, pending
    with open(LOG_FILE + ".bytes", "a") as f:
        f.write(data.hex())
    if prompt() is not None:
        note(ev="key", hex=data.hex())
        if b"\r" in data:
            note(ev="answered", by="enter")
            scene = "idle"
            draw()
        return
    data = pending + data
    pending = b""
    for mark in (b"\x1b[200~", b"\x1b[201~"):
        data = data.replace(mark, b"")
    cut = data.rfind(b"\x1b")
    if cut >= 0:
        data, pending = data[:cut], data[cut:]
    text = data.decode("utf-8", "replace")
    for part in text.replace("\r", "\x00\r\x00").split("\x00"):
        if part == "\r":
            if box:
                note(ev="submit", text=box)
                history.append("> " + box.split("\n")[0])
                box = ""
        else:
            box += part
    if scene == "trap" and box:
        # A prompt opens after the text went into the box, before its Enter.
        scene = "rm"
    draw()


old = termios.tcgetattr(0)
tty.setraw(0)
try:
    sys.stdout.write("\x1b[?2004h")
    draw()
    while True:
        ready, _, _ = select.select([0], [], [], 0.02)
        if ready:
            chunk = os.read(0, 65536)
            if not chunk:
                break
            take(chunk)
        look_at_scene()
finally:
    termios.tcsetattr(0, termios.TCSANOW, old)
