#!/usr/bin/env python3
"""Takes away each rule of docs/engine-specs/must-not.md, one at a time, and sees its test fail.

A test that goes on passing without what it tries proves nothing. Rules 1 and 2 are not here: a device has no way of its own to the registers of others, so there is nothing to take away but in the base.

without.py [PACKAGE]
"""
import os
import pathlib
import re
import resource
import signal
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
CHIPS = "crates/oxhive-engine-chips/src/"
USB = "crates/oxhive-engine-usb/src/"
# Rule, package, file, what is there, what is put in its place, and the test that has to fail.
RULES = [
    (3, "oxhive-engine-chips", CHIPS + "floppy/mod.rs", "        if let Some(ask) = self.s.work.take() {\n            cx.forget(ask);\n        }\n        self.s.grant = None;", "        self.s.grant = None;", "rule_3_what_was_under_way_comes_back_to_nobody"),
    (7, "oxhive-engine-chips", CHIPS + "floppy/mod.rs", "(u32::from(c[6]) + 1).checked_sub(c[4].into())", "Some(u32::from(c[6]) + 1 - u32::from(c[4]))", "rule_7_and_8_each_command_of_the_floppy"),
    (8, "oxhive-engine-chips", CHIPS + "hpet/mod.rs", "match OTHERS.get(n) {", "match Some(&OTHERS[n]) {", "rule_7_and_8_each_place_with_each_extreme"),
    (13, "oxhive-engine-chips", CHIPS + "keyboard/mod.rs", "if self.s.keys_asked.is_none() && self.s.keys.wants()", "if self.s.keys.wants()", "rule_13_what_waits_has_an_end"),
    (22, "oxhive-engine-chips", CHIPS + "floppy/mod.rs", "let good = counts\n", "let good = true || counts\n", "rule_22_a_state_that_was_changed"),
    (3, "oxhive-engine-usb", USB + "xhci/transfers.rs", "                self.say(to, Order::Cancel(number), cx);\n", "", "nothing_is_written_after_the_controller_halted_or_began_again"),
    (3, "oxhive-engine-usb", USB + "uhci/mod.rs", "            self.say(a.port, a.route, Order::Cancel(a.number), cx);\n", "            let _ = (a, &cx);\n", "nothing_goes_to_memory_that_the_guest_took_back"),
    (14, "oxhive-engine-usb", USB + "gadget.rs", "Some(is) if is != p.timed =>", "Some(is) if is != p.timed && p.number == u32::MAX =>", "an_end_that_is_of_the_other_kind"),
    (14, "oxhive-engine-usb", USB + "xhci/commands.rs", "let right = kind != 0 && (kind >= 4) == (id & 1 != 0);", "let right = kind != 0 || id == 0;", "an_end_that_goes_the_other_way_than_its_number_is_refused"),
]


# Without its rule a test may never end, or ask for all the memory that there is: it has so many seconds and so many bytes.
SECONDS = 900
BYTES = 4 << 30


def run(package, test):
    """What it says, and whether it was cut."""
    cargo = ["cargo", "test", "--locked", "-p", package]
    built = subprocess.run([*cargo, "--no-run"], cwd=ROOT, capture_output=True, text=True)
    if built.returncode != 0:
        return built.stdout + built.stderr, False
    limit = lambda: resource.setrlimit(resource.RLIMIT_AS, (BYTES, BYTES))
    with tempfile.TemporaryFile() as out:
        # In a group of its own, so that the test ends with its cargo.
        ran = subprocess.Popen([*cargo, test], cwd=ROOT, stdout=out, stderr=subprocess.STDOUT, preexec_fn=limit, start_new_session=True)
        try:
            ended = ran.wait(SECONDS)
        except subprocess.TimeoutExpired:
            ended = None
            os.killpg(ran.pid, signal.SIGKILL)
            ran.wait()
        long = out.seek(0, 2)
        out.seek(0)
        text = out.read(1 << 19)
        if long > 1 << 20:
            out.seek(-(1 << 19), 2)
        text = (text + out.read()).decode(errors="replace")
    return text, ended is None or "SIGABRT" in text or "SIGKILL" in text


def main():
    only = sys.argv[1:]
    bad = 0
    for rule, package, file, there, instead, test in RULES:
        if only and package not in only:
            continue
        path = ROOT / file
        whole = path.read_text(encoding="utf-8")
        if whole.count(there) != 1:
            print(f"rule {rule}: {file} has not one of: {there.strip()}")
            bad += 1
            continue
        try:
            path.write_text(whole.replace(there, instead), encoding="utf-8", newline="\n")
            out, cut = run(package, test)
        finally:
            path.write_text(whole, encoding="utf-8", newline="\n")
        failed = re.search(rf"^test \S*{test} \.\.\. FAILED", out, re.M)
        said = "its test fails, as it has to" if failed else "ITS TEST DOES NOT END" if cut else "it does not compile" if "could not compile" in out else "NOTHING FAILS"
        print(f"rule {rule}, {package}, {test}: {said}", flush=True)
        if not failed:
            bad += 1
            print("\n".join(out.splitlines()[-30:]))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
