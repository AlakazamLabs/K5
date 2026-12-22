#!/usr/bin/env python3
"""cli_brand_copy.py <file>...: turns tests/cli scripts into their brand K5 copies, in place
(inside a final-run job's own checkout, never in a working tree): K2's home folder (~/.k2) and
K2's name in what a script expects and calls become K5's. Settings' names (K2_X), programs
(k2-daemon), a workspace's own .k2 folder and file names stay.

FR_COPY_LABELS (env, a regex alternation): the extra federation host labels whose
<label>.k2.dev becomes <label>.k5.dev, beside the generic ones below.

A heuristic, as the 0.47.7 final run used it: a script it turns wrong shows up red in the
K5 column with its reason, and is fixed in the script (brand-aware tests are a 0.47.8 item)."""
import os
import re
import sys

WS = r"(?:WT|WS|REPO|WORK|PROJ|ws|repo|proj|work|project|WORKSPACE|A_WS|B_WS|WS_A|WS_B|ALPHA|BETA|alpha|beta|DIR|root)"
OWN = r"/(?:handoffs|agent|agents|skills|wiki|heartbeats|inbox|context|work|reviews|widgets|prds|notes|done|PROJECT|AGENTS|ROLE|compute\.toml|config)\b"
LABELS = r"[a-z-]+-one|[a-z-]+-two|bravo|charlie|zulu|relay"
extra = os.environ.get("FR_COPY_LABELS", "").strip()
if extra:
    LABELS = extra + "|" + LABELS
HOST = re.compile(r"\b(" + LABELS + r")\.k2\.dev")
KEEP_LINE = re.compile(r"instanceof|typeof|fromEnv|\bin k2\b|for k2 |local k2|\$k2|k2 line|label k2|ops::k2|[ (]k2 K2|k2\.thread")


def copy(path):
    homes = names = 0
    out = []
    for line in open(path).read().split("\n"):
        if line.lstrip().startswith("#"):
            out.append(line)
            continue

        def home(m, line=line):
            nonlocal homes
            before = line[max(0, m.start() - 24):m.start()]
            after = line[m.end():m.end() + 24]
            if re.match(OWN, after):
                return m.group(0)  # a workspace's own .k2 folder
            if re.search(r"(?:\$\{?|/|\b)" + WS + r'\}?"?$', before):
                return m.group(0)
            homes += 1
            return "/.k5"

        keep = line.replace("~/.k2/zen", "~/\x01/zen")  # K5's Zen pages still name ~/.k2/zen
        line = re.sub(r"/\.k2(?![A-Za-z0-9_-])", home, keep).replace("\x01", ".k2")
        line = HOST.sub(r"\1.k5.dev", line)
        if KEEP_LINE.search(line):
            out.append(line)  # a variable, a widget's own object, a Postal label
            continue

        def cmd(m):
            nonlocal names
            names += 1
            return m.group(0).replace("k2", "k5", 1)

        line = re.sub(r"(?<![A-Za-z0-9_./$-])k2(?=\\? [a-z<\-\[\"'(/]|\(\)|'|`|\"|:|,|\))", cmd, line)

        def prod(m):
            nonlocal names
            names += 1
            return "K5"

        line = re.sub(r"(?<![A-Za-z0-9_$/{.-])K2(?![A-Za-z0-9_=|)-]|\$)", prod, line)
        # K5's own card text still says K2 here (a fault of the text, reported on its own).
        line = line.replace("Update K5 to answer this card", "Update K2 to answer this card")
        out.append(line)
    open(path, "w").write("\n".join(out))
    print(f"BRANDCOPY {os.path.basename(path)}: {homes} homes, {names} names")


if __name__ == "__main__":
    for f in sys.argv[1:]:
        copy(f)
