#!/usr/bin/env python3
"""The page "How it should be" of a Debian with the package installed, pressed in a real Chrome as the guide says.

    sudo packaging/trial/setup_page.py --deb OXHIVE.deb --image debian-13-generic-amd64.qcow2 --work DIR

The server is a virtual machine (servers.py). What this looks at that setup.py does not is what a person reads and presses,
and the updates of Debian: without the package that installs them, as Debian leaves them, repaired, tried with the program
itself, and undone. Then SSH, that nobody confirms and somebody does, the firewall seen from outside, servers of names that
do not answer, what is kept so, and the console. Each screen is left in DIR. It takes about ten minutes."""
import socket, sys, time

sys.dont_write_bytecode = True
from browser import Browser
from servers import Servers, Trial, check, say, until

TIMERS = "apt-daily.timer apt-daily-upgrade.timer"
OLD_SHOP = "[Unit]\nDescription=The old shop\n[Service]\nExecStart=/usr/bin/python3 -m http.server 8099 -d /usr/share/doc/bash\nDynamicUser=yes\n[Install]\nWantedBy=multi-user.target\n"
# The cells of a row by its first line, and one of its buttons.
ROW = """const r = [...document.querySelectorAll("main tbody tr")].find((r) => r.innerText.trim().split("\\n")[0].trim() === arguments[0]);"""


class Page:
    def __init__(self, web, server, work):
        self.web, self.server, self.work = web, server, work

    def open(self):
        at = self.server.page()
        self.web.go("about:blank")
        self.web.go(f"{at}/#/setup")
        self.web.until("the page or the way in", lambda: self.web.js("return document.querySelector('.login, main tbody tr')"))
        if self.web.js("return document.querySelector('.login')"):
            self.web.enter(at, self.server.password)
            self.web.go(f"{at}/#/setup")
        self.web.reads("Name of the node")

    def row(self, what):
        return self.web.js(ROW + "return r ? r.innerText.replace(/\\s*\\n\\s*/g, ' | ') : ''", what)

    def shows(self, what, words, seconds=90):
        """The page asks again by itself every so often, and here it is opened again."""
        def one():
            self.open()
            return words in self.row(what)
        until(f"{what!r} says {words!r}; the last was {self.row(what)!r}", one, seconds, 3)
        say("PAGE", self.row(what))
        return self.row(what)

    def press(self, what, button):
        def one():
            e = self.web.js(ROW + "return (r && [...r.querySelectorAll('button')].find((b) => b.innerText.startsWith(arguments[1]))) ?? null", what, button)
            if not e:
                return False
            self.web.ask("POST", f"{self.web.at}/element/{next(iter(e.values()))}/click", {})
            return True
        self.web.until(f"{button!r} of {what!r}", one)
        self.web.until("a dialog", lambda: self.web.js("return document.querySelector('dialog[open]')"))

    def shot(self, name):
        self.web.shot(f"{self.work}/{name}.png")

    def closed(self, seconds=60):
        self.web.until("the dialog closed", lambda: not self.web.js("return document.querySelector('dialog[open]')"), seconds)

    def repair(self, what, shot=None, words=()):
        """Shows the change, looks for `words` in it, and makes it."""
        self.press(what, "Repair")
        self.web.reads("Make this change")
        text = self.web.text()
        say("PAGE", " | ".join(text.split("\n")))
        for w in words:
            check(w in text, f"the change of {what!r} shows {w!r}")
        if shot:
            self.shot(shot)
        self.web.press("Make this change", exact=True)

    def details(self, what, words, shot=None):
        self.press(what, "Details")
        self.web.reads(words)
        say("PAGE", " | ".join(self.web.text().split("\n")))
        if shot:
            self.shot(shot)
        self.web.press("Close", exact=True)
        self.closed()


def updates(a, page):
    # Without the package that does it.
    a.sh("DEBIAN_FRONTEND=noninteractive apt-get purge -qy -o DPkg::Lock::Timeout=300 unattended-upgrades", 600)
    page.shows("Security updates of Debian", "Nobody installs them")
    page.details("Security updates of Debian", "sudo apt install unattended-upgrades", "updates-1-nobody")
    a.packages("unattended-upgrades")
    # As Debian has them: what makes servers.py quiet is taken away.
    a.sh(f"systemctl unmask {TIMERS} unattended-upgrades.service && systemctl enable --now {TIMERS} unattended-upgrades.service")
    page.shows("Security updates of Debian", "On")
    first = page.shows("What is installed by itself", "Only security fixes")
    page.shot("updates-2-as-debian-leaves-them")
    say("MEASURE as Debian leaves them:", first, "|", a.sh("apt-config dump | grep -E 'APT::Periodic|Unattended-Upgrade::(Origins|Allowed|Automatic-Reboot)'"))
    check("Differs" in first, "Debian also installs other new versions, and it is told:", first)
    page.repair("What is installed by itself", "updates-3-only-security", ["/etc/apt/apt.conf.d/99oxhive", "Debian-Security"])
    page.closed()
    page.shows("What is installed by itself", "As it should")
    text = a.sh("unattended-upgrade --dry-run --debug 2>&1 | grep -i 'allowed origins'", 300)
    check("Debian-Security" in text and "label=Debian," not in text + "," and text.count("origin=") == 1, "and the program that installs them takes only those:", text)
    # Turned off by hand, and restarting by itself.
    a.sh(f"echo 'APT::Periodic::Unattended-Upgrade \"0\"; Unattended-Upgrade::Automatic-Reboot \"true\";' > /etc/apt/apt.conf.d/60trial; systemctl disable --now {TIMERS}")
    page.shows("Security updates of Debian", "Off")
    page.shows("Restart after an update", "By itself")
    page.shot("updates-4-off")
    page.repair("Security updates of Debian", "updates-5-on", ["Unattended-Upgrade \"1\"", "apt-daily-upgrade.timer"])
    page.closed()
    page.shows("Security updates of Debian", "As it should")
    page.repair("Restart after an update", None, ["Automatic-Reboot \"false\""])
    page.closed()
    page.shows("Restart after an update", "As it should")
    check(a.sh(f"systemctl is-active {TIMERS}").split() == ["active", "active"], "its timers are on")
    page.shot("updates-6-all-good")
    page.web.press("Undo…", exact=True)
    page.web.reads("Put it back")
    page.shot("updates-7-undo")
    page.web.press("Put it back", exact=True)
    page.closed()
    page.shows("What is installed by itself", "Also other new versions")
    check(a.run("test -e /etc/apt/apt.conf.d/99oxhive")[0] != 0, "undone, its file is not there")


def ssh(a, page):
    a.sh("printf 'PasswordAuthentication yes\\n' > /etc/ssh/sshd_config.d/10-trial.conf && systemctl reload ssh")
    says = lambda: a.sh("sshd -T | grep -i '^passwordauthentication'").split()[1]
    what = "Entering by SSH with a password"
    page.shows(what, "Possible")
    page.shot("ssh-1-differs")
    page.repair(what, "ssh-2-change", ["/etc/ssh/sshd_config.d/00-oxhive.conf", "Time to confirm it"])
    page.web.reads("A change waits for you to confirm it")
    page.shot("ssh-3-waits")
    began = time.time()
    check(says() == "no", "sshd says that it is made")
    until("nobody confirms it, and it is undone", lambda: says() == "yes", 260, 2)
    say(f"MEASURE undone {time.time() - began:.0f} s after it was made")
    page.open()
    page.web.reads("nobody confirmed the change in time, so it was undone")
    page.shot("ssh-4-undone")
    page.repair(what)
    page.web.press("It works: keep it", exact=True)
    page.shows(what, "As it should")
    check(says() == "no", "confirmed, it stays")


def firewall(a, page):
    def reached():
        try:
            socket.create_connection((a.ip, 8099), 3).close()
            return True
        except OSError:
            return False
    a.sh("cat > /etc/systemd/system/old-shop.service && systemctl daemon-reload && systemctl enable --now old-shop", input=OLD_SHOP)
    until("the old shop is reached from outside", reached, 30)
    page.shows("old-shop", "Open to the network: TCP 8099")
    page.repair("old-shop", "firewall-1-change", ["tcp dport 8099 drop", "Nobody reaches old-shop from outside"])
    page.web.reads("A change waits for you to confirm it")
    check(not reached(), "it is closed from outside")
    check(a.run("python3 -c \"import socket; socket.create_connection(('127.0.0.1', 8099), 3)\"")[0] == 0, "and open inside")
    # From the console, as whoever stayed outside would do it.
    say("CONSOLE", a.sh("/usr/lib/oxhive/oxhive-keeper undo"))
    until("the console opens it again", reached, 20)
    page.open()
    page.repair("old-shop")
    page.web.press("It works: keep it", exact=True)
    page.shows("old-shop", "As it should")
    a.restart()
    until("its page answers", lambda: a.api("GET", "/modules")[0] == 200, 240)
    page.shows("old-shop", "As it should", 240)
    check(not reached(), "closed after the node started again")


def definition(a, page):
    page.open()
    page.web.press("Definition…", exact=True)
    page.web.write("ntp", "192.0.2.5")
    page.web.write("dns", "192.0.2.53")
    page.shot("definition-1")
    page.web.press("Save", exact=True)
    page.closed()
    page.shows("Servers of time", "192.0.2.5")
    page.press("Servers of time", "Details")
    page.web.press("Keep it so…", exact=True)
    page.web.write("reason", "The server of time of the office comes in March")
    page.web.press("Keep it so", exact=True)
    page.closed()
    page.shows("Servers of time", "Kept so")
    if "Repair" in page.shows("Servers of names", "192.0.2.53"):
        before = a.sh("getent hosts deb.debian.org")
        page.repair("Servers of names", "definition-2-names")
        page.web.reads("all is as it was", 120)
        page.shot("definition-3-refused")
        check(a.sh("getent hosts deb.debian.org") != "" and before != "", "the names are found as before")
        page.web.press("Cancel", exact=True)
    else:
        page.details("Servers of names", "It is not repaired from here", "definition-2-names")
    say("CONSOLE", a.sh("/usr/lib/oxhive/oxhive-keeper look"))


T = Trial(__doc__, [updates, ssh, firewall, definition], minutes=30)
with T, Servers(["node-a"], memory=3072, cpus=2, image=T.image, work=f"{T.work}/servers") as S, Browser(f"{T.work}/browser.log") as web:
    a = S["node-a"]
    a.install(T.deb)
    a.sh("systemctl enable --now systemd-timesyncd")
    web.enter(a.page(), a.password)

    def after(part, _, good):
        if not good:
            web.shot(f"{T.work}/{part.__name__}-broke.png")
    T.run(a, Page(web, a, T.work), after=after)
T.end()
