"""An agent on a start screen K2 doesn't know: it draws what its folder's name
says, and writes down every Enter, with the text it sent."""
import os, sys, tty

menu = os.path.basename(os.getcwd()) == "menu"
log = open("log", "a", buffering=1)
tty.setraw(0)


def out(s):
    sys.stdout.write(s)
    sys.stdout.flush()


out("\x1b[?2004hWelcome to the new start screen\r\n\r\n")
if menu:
    out("Pick a color\r\n\r\n❯ 1. Red\r\n  2. Blue\r\n")
else:
    # What an agent wrote, that reads like a question.
    out("Do you want to proceed with the plan? Action required: none.\r\n")
    out("> 1. First item\r\n> 2. Second item\r\n\r\n  your message :: ")
text = ""
while True:
    data = os.read(0, 65536).decode()
    for mark in ("\x1b[200~", "\x1b[201~"):
        data = data.replace(mark, "")
    for c in data:
        if c != "\r":
            text += c
            if not menu:
                out(c)
        elif text or menu:
            log.write("enter " + text + "\n")
            text = ""
