

# Appended by the packaging tests to their stub project's copies of
# k2sign.py and check-daemon-asset.py (never to the real files): their stub
# daemons are shell scripts, so the packed daemon's native exec smoke runs,
# and the stub packer puts the __K2EMBED payload after a "# __K2EMBED" line
# (helper_daemon.packed). A Mach-O is read by the real section reader.
_k2embed_section_macho = k2embed_section


def k2embed_section(b):
    i = b.find(b"\n# __K2EMBED\n")
    if b[:2] == b"#!" and i >= 0:
        return i + 13, b[i + 13:]
    return _k2embed_section_macho(b)
