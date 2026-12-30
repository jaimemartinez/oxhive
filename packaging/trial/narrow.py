#!/usr/bin/env python3
"""A wide rule narrowed with what was seen, in the page, and gone back to. In a virtual server with the package installed and
machines with an Ubuntu that call each other.

    sudo packaging/trial/narrow.py --throwaway --deb DEB --image DEBIAN --inside UBUNTU --work DIR

Oxhive needs seven days, of which it looked at least at half. They are not lived here: the clock of the server is moved
forward day by day while the module works, and there are calls on each one. That gives days with some seconds, and Oxhive
has to say so. Then only that, how long it looked, is changed in the files that it wrote."""
import argparse, json, sys, time

sys.dont_write_bytecode = True
from pressed import Page
from inside import OBEYS, Inside, begin, image, must, task
from installed import check, failed, wait
from servers import Servers

DAY = 86400
WIDE = {"name": "wide", "from": {"group": "callers"}, "to": "data", "services": ["tcp/5430-5440"]}


class Trial:
    def __init__(self, s):
        self.s, self.a = s, s["a"]

    def networks(self):
        return self.a.api("GET", "/networks")[1]["data"]

    def change(self, f):
        v = self.networks()
        f(v["intent"])
        must(task(self.a, "PUT", "/networks", {"revision": v["revision"], "intent": v["intent"], "accept_risk": True}))
        if p := self.networks().get("pending"):
            must(task(self.a, "POST", "/networks/confirm", {"id": p["id"]}))

    def seen(self):
        return self.a.api("GET", "/networks/seen/office")[1]

    def draft(self):
        return self.a.api("GET", "/networks/drafts/wide")[1]

    def restart(self):
        """As with an update: it writes down what it had. Several in a few seconds are allowed too."""
        self.a.sh("systemctl restart oxhive-net")
        check(wait(lambda: self.a.run("nft list table bridge oxhive_seen")[0] == 0, 60), "it looks again")

    def tomorrow(self, days=1):
        self.a.sh(f"date -s @$(($(date +%s) + {days * DAY}))")

    def prepare(self):
        self.s.install(A.deb)
        a = self.a
        a.run("DEBIAN_FRONTEND=noninteractive apt-get install -y nftables curl", limit=600)
        a.sh("systemctl enable --now oxhive-net")
        check(wait(lambda: a.api("GET", "/networks")[1].get("state") == "ok", 90), "its networks answer")
        node = self.networks()["node"]
        self.change(lambda i: i["networks"].append({"name": "office", "kind": {"local": {"node": node}}, "cidrs": ["10.8.0.0/24"], "dhcp": {}}))
        image(a, A.inside, OBEYS, A.work)
        self.web, self.data, self.old = [Inside(a, 100 + i, n, "office") for i, n in enumerate(("web", "data", "old"))]
        begin([self.web, self.data, self.old])
        def rules(i):
            i["groups"] += [{"name": "callers", "vms": ["vm-100", "vm-102"]}, {"name": "data", "vms": ["vm-101"]}]
            i["rules"].append(WIDE)
        check(not self.web.call(self.data, "tcp", 5432), "without a rule nothing gets in")
        self.change(rules)
        check(all(m.call(self.data, "tcp", p) for m in (self.web, self.old) for p in (5432, 5433, 5434)), "with a wide one everything does")

    def days(self):
        print("--- days, with the clock moved")
        a = self.a
        s, v = a.api("PUT", "/networks/seen/office", {"on": True})
        check(s == 200, "it is kept", s, v)
        check(wait(lambda: a.run("nft list table bridge oxhive_seen")[0] == 0, 60), "it looks")
        self.web.call(self.data, "tcp", 5432)
        self.old.call(self.data, "tcp", 5433)
        self.restart()
        since = int(a.sh("date +%s")) // DAY
        # The first one goes by with the module working, and nobody restarts it.
        self.web.call(self.data, "tcp", 5432)
        self.tomorrow()
        day = lambda d: next((x for x in self.seen()["days"] if x["day"] == d), None)
        got = wait(lambda: (day(since + 1) or {}).get("seconds") and day(since + 1), 420)
        check(got and got["seconds"] < 900, "with the clock a day forward, it has the new day and does not say that it looked all night:", got)
        for _ in range(6):
            self.web.call(self.data, "tcp", 5432)
            self.restart()
            self.tomorrow()
        self.web.call(self.data, "tcp", 5432)
        self.restart()
        v = self.seen()
        check([x["day"] for x in v["days"]] == list(range(since, since + 8)), "each day has its own:", [(x["day"], x["seconds"]) for x in v["days"]])
        check(all(x["seconds"] < 900 for x in v["days"]), "with the little that it looked")
        lines = {(l["from_vm"], l["service"]): l["days"] for l in v["lines"]}
        check(lines.get(("vm-100", "tcp/5432"), 0) >= 7 and lines.get(("vm-102", "tcp/5433")) == 1, "and the calls, by day:", lines)
        none = self.draft()["proposal"]["none"]
        check(none and "7 days" in none and "there are 0" in none, "so nothing is proposed yet:", none)
        self.since = since

        print("--- the same files, as if it had looked the whole day")
        a.sh(f"""systemctl stop oxhive-net
python3 - <<'END'
import glob, json, os, re
f = [f for f in glob.glob("/var/lib/oxhive*/**/seen/[0-9]*.json", recursive=True) if re.fullmatch(r"\\d+\\.json", os.path.basename(f))]
assert len(f) == 8, f
for f in f:
    day = int(os.path.basename(f)[:-5])
    if day == {since + 7}:
        continue
    v = json.load(open(f))
    v["office"]["watched"] = [[day * 86400, day * 86400 + 86399]]
    with open(f, "w") as o:
        json.dump(v, o)
END
systemctl start oxhive-net""")
        check(wait(lambda: not self.draft().get("proposal", {"none": "?"})["none"], 60), "now there are proposals")
        print(json.dumps(self.draft(), indent=1)[:4000])

    def rule_menu(self, page, name):
        page.press(f"//button[@aria-label='Actions for {name}']")

    def narrow(self):
        print("--- narrowed in the page")
        dialog = "//dialog[@aria-label='Narrow wide']"
        with Page(A.work) as page:
            page.enter(self.a.page(), "admin", self.a.first_password())
            page.go(self.a.page() + "/#/networks")
            self.rule_menu(page, "wide")
            page.press("//*[self::button or @role='menuitem'][contains(.,'Narrow it')]")
            page.press(f"{dialog}//li[contains(.,'tcp/5432')]//button[normalize-space(.)='Add']")
            stopped = f"{dialog}//li[.//button[normalize-space(.)='Allow']]"
            page.find(f"{stopped}[contains(.,'old') and contains(.,'tcp/5433')]")
            check(True, "it says what it would have stopped:", page.text(stopped))
            page.picture("draft")
            check(self.web.call(self.data, "tcp", 5434), "a draft stops nothing")
            page.press(f"{stopped}[contains(.,'tcp/5433')]//button[normalize-space(.)='Allow']")
            check(page.gone(f"{stopped}[contains(.,'tcp/5433')]"), "and allowed, it would not")
            page.press(f"{dialog}//button[normalize-space(.)='Change the rule…']")
            page.picture("change")
            page.press("//dialog//button[normalize-space(.)='Apply']")
            check(page.gone("//dialog", 60), "changed")
            check(wait(lambda: "wide" not in [r["name"] for r in self.networks()["intent"]["rules"]], 60), "the wide rule is gone:", self.networks()["intent"]["rules"])
            time.sleep(3)
            check(self.web.call(self.data, "tcp", 5432) and self.old.call(self.data, "tcp", 5433), "what was seen goes on getting in")
            check(not self.web.call(self.data, "tcp", 5433) and not self.old.call(self.data, "tcp", 5434), "and the rest does not")

            print("--- and gone back to")
            page.go(self.a.page() + "/#/vms")
            page.go(self.a.page() + "/#/networks")
            page.press("//button[normalize-space(.)='Go back…']")
            check(page.find("//dialog//h3[.='They come back']/following-sibling::ul[1]//li[contains(.,'tcp/5430-5440')]"), "it tells which one comes back")
            page.picture("back")
            page.press("//dialog//button[normalize-space(.)='Continue']")
            page.press("//dialog//button[normalize-space(.)='Apply']")
            check(page.gone("//dialog", 60), "changed")
            check(wait(lambda: self.old.call(self.data, "tcp", 5434), 60), "and everything gets in as before")

    def failing(self):
        """A program that cannot start, and somebody who tries it many times in a row."""
        print("--- the network module cannot start for a while")
        a, program = self.a, "/usr/lib/oxhive/oxhive-net"
        rules = lambda: self.web.call(self.data, "tcp", 5432) and not self.data.call(self.web, "tcp", 5432)
        check(rules(), "a call with a rule gets in, and one without it does not")
        a.sh(f"chmod a-x {program}; kill -9 $(systemctl show -p MainPID --value oxhive-net)")
        try:
            check(all(a.run("systemctl restart oxhive-net")[0] for _ in range(8)), "eight starts in a row fail")
            time.sleep(20)
            state = a.run("systemctl show -p ActiveState,SubState,Result oxhive-net")[1].split()
            check("ActiveState=activating" in state, "it goes on trying:", state)
            check(rules(), "and the rules stay as they were")
        finally:
            a.sh(f"chmod a+x {program}")
        since = time.time()
        check(wait(lambda: a.api("GET", "/networks")[1].get("state") == "ok", 60), f"mended, it comes back in {time.time() - since:.0f} s with nobody starting it")
        check(rules(), "with the same rules")

    def cleaned(self):
        print("--- after its 35 days")
        self.tomorrow(33)
        self.web.call(self.data, "tcp", 5432)
        self.restart()
        v = self.seen()
        today = self.since + 7 + 33
        kept = [x["day"] for x in v["days"]]
        check(kept and min(kept) > today - 36 and self.since + 7 in kept, "only the old ones are gone:", [today - d for d in kept], "days ago")
        files = self.a.sh("find /var/lib/oxhive* -path '*seen*' -name '[0-9]*.json' -printf '%f '").split()
        check(len(files) == len(kept), "and their files too:", files)


def main():
    # On an AMD, a third machine inside of a server that is virtual itself does not start in fifty minutes with KVM. There QEMU
    # emulates them, and each one starts in a minute or two. In an Intel this changes nothing.
    with Servers(["a"], image=A.image, memory=4096, cpus=4, qemu={"a": ["-cpu", "host,svm=off"]}) as s:
        t = Trial(s)
        t.prepare()
        t.days()
        t.narrow()
        t.failing()
        t.cleaned()
        if failed:
            print(t.a.run("journalctl -u oxhive-net --no-pager -n 80")[1])


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--throwaway", action="store_true", required=True)
    for n in ("deb", "image", "inside", "work"):
        p.add_argument(f"--{n}", required=True)
    A = p.parse_args()
    main()
    sys.exit(bool(failed))
