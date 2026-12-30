"""The conversation with the program that asks with graphics. It has no privileges and decides nothing: it asks for what
there is, shows it, and sends back what a person chose. Everything is checked here again, as if anybody had written it.

One JSON object on each line. A request is `{"ask": WHAT, ...}`, and it has one answer: `{"ok": ...}` or `{"error": TEXT}`,
where the text is for the person, in the chosen language. While it installs, events come by themselves:

    {"event": "step", "step": "copy", "done": BYTES, "of": BYTES}     without numbers if they are not known
    {"event": "done", "address": "192.0.2.10", "may_change": false}   the address can be empty
    {"event": "stopped", "why": TEXT}

    shown     page                            the questions of that page are drawn. Without the first in a minute, they are asked in text
    begin                                     languages, keyboards and steps, as [id, name], the time zones, and the minimum of a password
    language  language                        changes the texts from here on, and the keyboard to the usual one if none was chosen
    keyboard  keyboard                        changes the keyboard of the console
    zones     text                            the time zones that a text may mean, a city or a country; without it, the likely ones
    zone      zone                            chooses one
    drives                                    looks again
    cards                                     looks again, with the address that the network gives now
    accept    drive words                     whether that is what has to be written to lose what the drive has
    seconds   drive                           what each of the others would be as the second one of a mirror with that one
    name      name
    network   address gateway dns
    password  password again
    plan      name drives words mac address gateway dns password again     checks all, and gives a number to it. Two drives are a mirror
    install   plan                            only the last plan that was shown, and only once
    leave     how                             "reboot" or "poweroff", after `done`

If the program ends before `install`, the questions are asked in text. If it ends later, it goes on installing."""
import contextlib, fcntl, json, os, secrets, socket, subprocess, termios, tty

import install as i
import zones

HERE = "/usr/lib/oxhive-install"
PROGRAM = f"{HERE}/oxhive-installer"
MOST = 1 << 16
# To read the letters and draw the first screen, on a slow computer.
PATIENCE = 60
TEXT, LIST = str, list
PAGES = "Language", "Drive", "NotEmpty", "Second", "SecondNotEmpty", "Network", "Access", "Review"
ASKS = {
    "shown": {"page": TEXT}, "begin": {}, "language": {"language": TEXT}, "keyboard": {"keyboard": TEXT}, "zones": {"text": TEXT}, "zone": {"zone": TEXT}, "drives": {}, "cards": {}, "accept": {"drive": TEXT, "words": TEXT}, "seconds": {"drive": TEXT}, "name": {"name": TEXT},
    "network": {"address": TEXT, "gateway": TEXT, "dns": LIST}, "password": {"password": TEXT, "again": TEXT},
    "plan": {"name": TEXT, "drives": LIST, "words": LIST, "mac": TEXT, "address": TEXT, "gateway": TEXT, "dns": LIST, "password": TEXT, "again": TEXT},
    "install": {"plan": TEXT}, "leave": {"how": TEXT},
}


def drive(d):
    return {"id": d.path, "size": d.size, "size_text": i.t(i.Size(d.size)), "name": d.model or i.t(i.Said("Unknown maker")), "serial": d.serial, "bus": d.bus, "refused": i.t(d.refused), "holds": [i.t(h) for h in d.holds],
        "parts": [{"size": p.size, "size_text": i.t(i.Size(p.size)), "what": i.t(p.what), "label": p.label} for p in d.parts], "asks_for": d.asks_for()}


def card(c):
    return {"mac": c.mac, "name": c.maker or c.name, "port": c.name, "cable": c.cable, "now": c.now}


class Talk:
    def __init__(self, drawn=lambda page: None):
        self.drawn = drawn
        self.keyboard, self.drives, self.cards = "us", [], []
        self.zone, self.text, self.by_hand = "", "", False
        self.plan = self.number = self.how = None
        self.begun = self.ended = self.touched = False

    def answer(self, raw):
        try:
            if len(raw) > MOST:
                raise i.Stop("The program that asks sent something that is not understood")
            try:
                q = json.loads(raw)
                what = q.pop("ask")
                wanted = ASKS[what]
            except (ValueError, KeyError, TypeError, AttributeError, RecursionError):
                raise i.Stop("The program that asks sent something that is not understood") from None
            if set(q) != set(wanted) or any(type(q[k]) is not wanted[k] for k in wanted) or not all(type(x) is str for v in q.values() if type(v) is list for x in v):
                raise i.Stop("The program that asks sent something that is not understood")
            if self.begun and what != "leave":
                raise i.Stop("It is already installing")
            return {"ok": getattr(self, "on_" + what)(**q)}
        except i.Stop as e:
            return {"error": i.t(e.said)}

    def on_shown(self, page):
        if page not in PAGES:
            raise i.Stop("The program that asks sent something that is not understood")
        self.drawn(page)

    def on_begin(self):
        return {"language": i.LANG, "languages": list(i.LANGUAGES.items()), "keyboard": self.keyboard, "keyboards": [(k, i.t(v)) for k, v in i.KEYBOARDS.items()], "steps": [(k, i.t(v)) for k, v in i.STEPS.items()], "zones": self.places(), "password_least": i.LEAST}

    def on_language(self, language):
        i.good_language(language)
        if not self.touched and self.keyboard != i.USUAL[language]:
            self.keyboard = i.USUAL[language]
            i.use_keyboard(self.keyboard)
        return self.on_begin()

    def on_keyboard(self, keyboard):
        i.use_keyboard(keyboard)
        self.keyboard, self.touched = keyboard, True
        return self.places()

    def places(self):
        """What is proposed is only what nobody can doubt, and never over what a person chose or is writing."""
        if not self.by_hand:
            self.zone = zones.ONLY.get(self.keyboard, "") if self.touched and not self.text.strip() else ""
        found = zones.find(self.text, i.LANG) if self.text.strip() else zones.likely(self.keyboard, i.LANG)
        more = max(len(found) - zones.MOST, 0)
        found = found[:zones.MOST]
        if self.zone and self.zone not in [z for z, _ in found]:
            # UTC is the last of the likely ones, and stays.
            found = [(self.zone, zones.name(self.zone, i.LANG)), *found[:zones.MOST - 2], *found[-1:]] if len(found) == zones.MOST else [(self.zone, zones.name(self.zone, i.LANG)), *found]
        rows = [{"id": z, "name": shown, "now": now, "far": far} for z, shown in found for now, far in [zones.hour(z)]]
        return {"zone": self.zone, "proposed": bool(self.zone) and not self.by_hand, "rows": rows, "more": more, "nothing": "" if rows else i.t(i.NOT_FOUND)}

    def on_zones(self, text):
        # Whoever writes looks for another one, so the one before does not go on by itself.
        self.text, self.by_hand = text, False
        return self.places()

    def on_zone(self, zone):
        self.zone, self.by_hand = i.good_zone(zone), True
        return self.places()

    def on_drives(self):
        self.drives, self.plan = i.drives(), None
        return [drive(d) for d in self.drives]

    def on_cards(self):
        self.cards = i.network_cards()
        return [card(c) | {"proposed": i.proposed(c.mac)} for c in self.cards]

    def on_accept(self, drive, words):
        self.chosen(drive, words)

    def on_seconds(self, drive):
        d = self.there(drive)
        return [{"id": o.path, "why": i.t(i.together(d, o)), "alike": i.alike(d, o), "unused": i.t(i.unused(d, o))} for o in self.drives if o is not d and not o.refused]

    def on_name(self, name):
        i.good_name(name)

    def on_network(self, address, gateway, dns):
        i.good_network(address, gateway, dns)

    def on_password(self, password, again):
        i.good_password(password)
        if password != again:
            raise i.Stop("They are not the same.")

    def there(self, path):
        d = next((d for d in self.drives if d.path == path), None)
        if not d:
            raise i.Stop("That drive is not there any more. Look again")
        return d

    def chosen(self, path, words):
        d = self.there(path)
        if d.refused:
            raise i.Stop("The drive {serial} cannot be used: {why}", serial=d.serial or d.path, why=d.refused)
        if not d.accepts(words):
            raise i.Stop("That is not it. Nothing was erased.")
        return d

    def on_plan(self, name, drives, words, mac, address, gateway, dns, password, again):
        self.plan = None
        i.good_name(name)
        i.good_network(address, gateway, dns)
        self.on_password(password, again)
        if len(drives) not in (1, 2) or len(words) != len(drives):
            raise i.Stop("The program that asks sent something that is not understood")
        all_ = i.pair([self.chosen(d, w) for d, w in zip(drives, words)])
        c = next((c for c in self.cards if c.mac == mac), None)
        if not c:
            raise i.Stop("There is no network card {mac}. There are: {known}", mac=mac, known=", ".join(c.mac for c in self.cards) or i.Said("none"))
        if not self.zone:
            raise i.Stop("Choose a time zone to go on. UTC is one of them.")
        self.plan, self.number = i.Plan(name, self.keyboard, self.zone, all_, mac, address, gateway, dns, password=password), secrets.token_hex(8)
        return {"plan": self.number, "name": name, "keyboard": i.t(i.KEYBOARDS[self.keyboard]), "zone": self.plan.place(), "network": i.t(self.plan.net()), "card": card(c), "drives": [drive(d) for d in all_], "unused": i.t(i.unused(*all_)) if len(all_) > 1 else "", "others": [drive(o) for o in self.drives if o not in all_]}

    def on_install(self, plan):
        if not self.plan or plan != self.number:
            raise i.Stop("That plan is not the last one that was shown. Nothing was erased")
        self.begun = True

    def on_leave(self, how):
        if how not in ("reboot", "poweroff") or not self.ended:
            raise i.Stop("It has not ended yet")
        self.how = how

    def where(self):
        """Where its page will be. The one that DHCP gives can be another one after restarting."""
        fixed = self.plan.address != "dhcp"
        return {"address": self.plan.address.split("/")[0] if fixed else next((c.now for c in self.cards if c.mac == self.plan.mac), ""), "may_change": not fixed}


def converse(hear, send, install, drawn=lambda page: None):
    """`hear` gives the lines, and `send` takes an object. False if it ended with nothing written; otherwise how to leave.
    What stops the installation goes on to the caller, once it was told."""
    talk = Talk(drawn)

    def tell(v):
        try:
            send(v)
        except OSError:
            # The program ended. What was accepted is still done.
            pass

    def step(name, done=None, of=None):
        i.log(f"step {name}") if done is None else None
        tell({"event": "step", "step": name, "done": done, "of": of})

    for raw in hear:
        tell(talk.answer(raw))
        if talk.how:
            return talk.how
        if talk.begun and not talk.ended:
            try:
                install(talk.plan, step)
            except i.Stop as e:
                tell({"event": "stopped", "why": i.t(e.said)})
                raise
            talk.ended = True
            tell({"event": "done", **talk.where()})
    return "reboot" if talk.ended else False


def can_draw():
    """Not on a serial console, nor with little memory, nor if somebody asked for text when starting."""
    with open("/proc/cmdline") as f:
        if "oxhive.text" in f.read().split():
            return False
    with open("/proc/meminfo") as f:
        memory = int(f.readline().split()[1])
    return os.path.exists(PROGRAM) and os.path.exists("/dev/fb0") and memory > 900 * 1024


def with_screen():
    """False if the questions have to be asked in text."""
    if not can_draw():
        return False
    ours, theirs = socket.socketpair()
    with ours, theirs, open("/dev/tty1", "rb") as console, open(i.LOG, "a") as errors, for_drawing(console):
        try:
            # Nobody, except for the screen and the mouse. The keyboard is the console, already open.
            p = subprocess.Popen([PROGRAM, HERE], stdin=console, stdout=theirs, stderr=errors, user="nobody", group="nogroup", extra_groups=["video", "input"], cwd="/", env={"PATH": "/usr/bin", "LANG": "C.UTF-8"})
        except OSError as e:
            i.log(f"the program that asks does not start: {e}")
            return False
        theirs.close()
        ours.settimeout(PATIENCE)

        def drawn(page):
            if ours.gettimeout():
                ours.settimeout(None)
                i.show("/dev/ttyS0", "The questions are on the screen, with graphics\n")
            i.asks(page)

        lines = ours.makefile("rb")

        def hear():
            while True:
                try:
                    line = lines.readline(MOST + 1)
                except OSError as e:
                    i.log(f"the program that asks does not answer: {e}")
                    return
                if not line:
                    return
                yield line

        def install(plan, step):
            last = [None]

            def also(name, *far):
                if name != last[0]:
                    last[0] = name
                    i.show("/dev/ttyS0", i.STEPS[name] + "\n")
                step(name, *far)
            i.install(plan, also)
            i.show("/dev/ttyS0", "\nOXHIVE-INSTALL done\n")

        try:
            return converse(hear(), lambda v: ours.sendall(json.dumps(v).encode() + b"\n"), install, drawn)
        except i.Stop:
            # It shows why, until somebody closes it.
            p.wait()
            raise
        finally:
            if p.poll() is None:
                p.kill()
                # If the kernel holds it, nobody waits for it.
                with contextlib.suppress(subprocess.TimeoutExpired):
                    p.wait(10)
            i.log(f"the program that asks ended: {p.returncode}")


@contextlib.contextmanager
def for_drawing(console):
    """The kernel does not write over the drawing, and each key comes as soon as it is pressed. All is put back."""
    KDSETMODE, TEXT_MODE, GRAPHICS = 0x4B3A, 0, 1
    before = termios.tcgetattr(console)
    try:
        tty.setraw(console)
        fcntl.ioctl(console, KDSETMODE, GRAPHICS)
        yield
    finally:
        fcntl.ioctl(console, KDSETMODE, TEXT_MODE)
        termios.tcsetattr(console, termios.TCSAFLUSH, before)
