#!/usr/bin/env python3
"""The commands that Oxhive tells people to type work as they are written in a node of the image, where one is root and there is no `sudo`.

    packaging/orders.py

It looks at what people read of the program: its page, its messages and the files that come in the package, and at the documents where
they speak of the node. It fails with each line that is wrong. packaging/iso/trial_guide.py types them in a node."""
import re, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# These speak of others: who may use `sudo` in a node that has it, and what is run inside the machines.
OTHERS = {"crates/oxhive-keeper/src/things/keys.rs", "crates/oxhive-vm/src/guest-freebsd.sh", "crates/oxhive-vm/src/guest-agent.sh", "crates/oxhive-vm/src/seed.rs", "crates/oxhive-vm/src/ups.rs",
    "crates/oxhive-vm/src/guest-arm.sh", "crates/oxhive-vm/ui/arm-fast.js", "crates/oxhive-vm/ui/grow.js"}
SAID = ["crates/*/src/**/*", "crates/*/ui/**/*", "packaging/etc/**/*", "packaging/systemd/**/*", "packaging/deb/**/*"]


def wrong(name, line):
    if name.startswith("docs/"):
        return "says `sudo` in the node" if re.search(r"\bsudo(edit)?\b[^`]*\boxhive\b(?!-arm-)", line) and "of=/dev/" not in line else None
    if name in OTHERS:
        return None
    if re.search(r"\bsudo(edit)?\b", line):
        return "says `sudo`, which a node does not have: root types it. For the user of Oxhive, `runuser -u oxhive --`; for a file, `nano`"
    # The image comes without the lists of packages, so in a new node nothing would be found.
    if re.search(r"\bapt(-get)? install (?!--only-upgrade)", line) and not re.search(r"\bapt(-get)? update\b", line):
        return "installs a package without `apt update` before"
    return None


def main():
    bad = seen = 0
    for path in sorted({p for g in [*SAID, "docs/**/*.md"] for p in ROOT.glob(g) if p.is_file()}):
        try:
            text = path.read_text(encoding="utf-8")
        except UnicodeDecodeError:
            continue
        seen += 1
        name = path.relative_to(ROOT).as_posix()
        for n, line in enumerate(text.splitlines(), 1):
            if why := wrong(name, line):
                bad += 1
                print(f"{name}:{n}: {why}: {line.strip()[:160]}")
    print(f"{seen} files, {bad} commands that a node would not take")
    return bad > 0


if __name__ == "__main__":
    # It has to see what it is for.
    assert wrong("crates/a/ui/a.js", '"sudo systemctl restart oxhive"') and wrong("docs/A.md", "`sudo -u oxhive x`") and wrong("packaging/etc/a", "apt install runc")
    assert not wrong("docs/A.md", "`sudo apt install nginx`") and not wrong("crates/a/ui/a.js", "apt update && apt install runc")
    sys.exit(main())
