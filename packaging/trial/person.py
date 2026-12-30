"""Somebody in front of the screen of a machine of Oxhive: reads what it has with tesseract, and presses its keys and its mouse as the page does."""
import difflib, http.server, io, json, os, re, subprocess, threading, time, urllib.request

from PIL import Image, ImageChops, ImageFilter, ImageOps

from installed import slow

# As QEMU calls the keys of a keyboard of the United States.
PLAIN = {" ": "spc", "-": "minus", "=": "equal", "/": "slash", ".": "dot", ",": "comma", ";": "semicolon", "'": "apostrophe", "`": "grave_accent", "\\": "backslash", "[": "bracket_left", "]": "bracket_right"}
ABOVE = dict(zip('!@#$%^&*()_+{}:"~|<>?', ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "minus", "equal", "bracket_left", "bracket_right", "semicolon", "apostrophe", "grave_accent", "backslash", "comma", "dot", "slash"]))


class Lost(Exception):
    """The screen never got to what was expected."""


def plain(text):
    """Without what is read wrong most often: spaces, signs, and letters that look the same."""
    return re.sub(r"[^a-z0-9]", "", text.lower().translate(str.maketrans("1i|!05", "llllos")))


def within(want, text):
    """Whether it is somewhere in the text, with one letter in seven read wrong, too many or missing."""
    if want in text:
        return True
    most, row = len(want) // 7, list(range(len(want) + 1))
    if not most:
        return False
    for c in text:
        old, row[0] = row[0], 0
        for n, w in enumerate(want, 1):
            old, row[n] = row[n], min(old + (c != w), row[n] + 1, row[n - 1] + 1)
        if row[-1] <= most:
            return True
    return False


def buttons(image, grey):
    """Only what is written in light letters on a colour, without the edges of the button."""
    r, g, b = image.convert("RGB").split()
    colour = ImageChops.subtract(ImageChops.lighter(ImageChops.lighter(r, g), b), ImageChops.darker(ImageChops.darker(r, g), b)).point(lambda v: 255 if v > 70 else 0)
    # With its letters filled in.
    whole = colour.filter(ImageFilter.MaxFilter(9)).filter(ImageFilter.MinFilter(9)).resize(grey.size)
    return ImageChops.composite(grey.point(lambda v: 255 - min(255, max(0, v - 140) * 3)), Image.new("L", grey.size, 255), whole)


def read(image):
    """The words of a picture with their places, in the order in which they are read."""
    grey = image.convert("L")
    by = 3 if image.width < 1000 else 2
    grey = grey.resize((grey.width * by, grey.height * by), Image.LANCZOS)
    # As it is, the other way round, what is darker than what it has around, and what the buttons with a colour say: neither what is on grey nor
    # on a colour is read in the first two.
    around = grey.filter(ImageFilter.BoxBlur(12 * by))
    darker = ImageChops.subtract(around, grey).point(lambda v: 0 if v > 28 else 255)
    turns = (grey, ImageOps.invert(grey), darker, buttons(image, grey))
    out = [None] * len(turns)

    def one(n):
        b = io.BytesIO()
        turns[n].save(b, "PNG")
        r = subprocess.run(["tesseract", "stdin", "stdout", "--psm", "11", "tsv"], input=b.getvalue(), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=os.environ | {"OMP_THREAD_LIMIT": "2"})
        found = []
        for line in r.stdout.decode(errors="replace").splitlines()[1:]:
            c = line.split("\t")
            if len(c) == 12 and c[11].strip() and float(c[10]) > 20:
                found.append((c[11], int(c[6]) / by, int(c[7]) / by, int(c[8]) / by, int(c[9]) / by, tuple(c[2:5])))
        out[n] = found
    threads = [threading.Thread(target=one, args=(n,)) for n in range(len(turns))]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    return out


def lines(words):
    """What is read, by lines."""
    rows = {}
    for w in words:
        rows.setdefault(w[5], []).append(w[0])
    return "\n".join(" ".join(r) for r in rows.values())


class Person:
    def __init__(self, api, vm, folder, name):
        self.api, self.vm, self.folder, self.name, self.n, self.size = api, vm, folder, name, 0, (1280, 800)
        self.words = [[], []]

    def screen(self):
        r = urllib.request.Request(f"http://127.0.0.1:8080/api/vms/{self.vm}/screen", headers={"x-oxhive": "1", "cookie": self.api.cookie})
        try:
            with urllib.request.urlopen(r, timeout=30) as a:
                i = Image.open(io.BytesIO(a.read())).convert("RGB")
        except OSError:
            return None
        self.size = i.size
        return i

    def disk(self):
        """How much its first disk takes up."""
        try:
            return os.stat(f"/var/lib/oxhive/vms/{self.vm}/disk-0.qcow2").st_blocks
        except OSError:
            return None

    def look(self):
        """Reads it anew. Gives the picture, or nothing if there is none."""
        i = self.screen()
        self.words = read(i) if i else [[], []]
        return i

    def said(self):
        return max((lines(w) for w in self.words), key=len)

    def has(self, text):
        want = plain(text)
        if len(want) < 3:
            # Almost all signs, as `C:\\>`: as it is.
            return any(text.lower() in "".join(x[0] for x in w).lower() for w in self.words)
        return any(within(want, plain("".join(x[0] for x in w))) for w in self.words)

    def where(self, text):
        """The middle of those words. The last of them on the screen, because the buttons go below what speaks of them."""
        want, best = plain(text), None
        for w in self.words:
            for a in range(len(w)):
                got = ""
                for b in range(a, min(a + 8, len(w))):
                    if w[b][5][:2] != w[a][5][:2]:
                        break
                    got += plain(w[b][0])
                    if got == want or len(want) > 6 and difflib.SequenceMatcher(None, got, want).ratio() > 0.9:
                        x, y = (w[a][1] + w[b][1] + w[b][3]) / 2, (w[a][2] + w[b][2] + w[b][4]) / 2
                        if not best or y > best[1]:
                            best = (x, y)
        return best

    def keep(self, what, image=None):
        """The picture stays with the others, in their order."""
        image = image or self.screen()
        self.n += 1
        to = f"{self.name}-{self.n:02}-{re.sub(r'[^a-z0-9]+', '-', what.lower()).strip('-')[:40]}.png"
        if image:
            image.save(f"{self.folder}/{to}")
        print(f"    picture {to if image else 'NONE, for ' + what}", flush=True)
        return image

    def send(self, *events):
        s, v = self.api.call("POST", f"/vms/{self.vm}/input", list(events))
        if s >= 300:
            raise Lost(f"it does not take the keys: {s} {v}")

    def press(self, keys):
        """Some keys at once, such as `ctrl-alt-t`."""
        codes = keys.split("-")
        self.send(*({"type": "key", "code": c, "down": True} for c in codes))
        time.sleep(0.04)
        self.send(*({"type": "key", "code": c, "down": False} for c in reversed(codes)))
        time.sleep(0.05)

    def write(self, text):
        for c in text:
            self.press("ret" if c == "\n" else f"shift-{ABOVE[c]}" if c in ABOVE else f"shift-{c.lower()}" if c.isupper() else PLAIN.get(c, c))

    def click(self, x, y, times=1):
        w, h = self.size
        self.send({"type": "move", "x": int(x * 32767 / w), "y": int(y * 32767 / h)})
        time.sleep(0.3)
        for _ in range(times):
            self.send({"type": "button", "button": "left", "down": True})
            time.sleep(0.06)
            self.send({"type": "button", "button": "left", "down": False})
            time.sleep(0.08)

    def do(self, *what):
        """`=text` is written, `@words` are clicked where they are, twice with `@@words`, `!0.5,0.9` is clicked there, as a part of the screen, for what is not read, `~3` waits, and the rest are keys."""
        for a in what:
            if callable(a):
                a(self)
            elif a[0] == "=":
                self.write(a[1:])
            elif a[0] == "~":
                time.sleep(float(a[1:]))
            elif a[0] == "!":
                x, y = map(float, a[1:].split(","))
                self.click(x * self.size[0], y * self.size[1])
            elif a[0] == "@":
                words = a.lstrip("@")
                at = self.where(words)
                if not at:
                    print(f"    nothing says {words!r} to be clicked", flush=True)
                    return False
                print(f"    pressed {words!r} at {at[0]:.0f}, {at[1]:.0f}", flush=True)
                self.click(*at, times=len(a) - len(words))
            else:
                self.press(a)
        return True

    def until(self, *texts, seconds=300, ends=None):
        """Which of them comes first."""
        end = time.monotonic() + seconds * slow
        while True:
            self.look()
            for t in texts:
                if self.has(t):
                    return t
            if ends and ends():
                return None
            if time.monotonic() > end:
                self.keep("lost")
                raise Lost(f"after {seconds} s the screen does not say {' or '.join(map(repr, texts))}. It says:\n{self.said()[:1500]}")
            time.sleep(2)

    def steps(self, *each, seconds=300):
        """One after the other: what it has to say, and what is done then."""
        for text, *what in each:
            self.until(text, seconds=seconds)
            self.keep(text)
            time.sleep(1)
            self.do(*what)

    def wake(self):
        """What makes a screen that is off come back: moving the mouse, pressing its button, or a key."""
        off = lambda: (self.look(), self.has("output is not active"))[1]
        if off():
            for how, act in (("the mouse moves", lambda: [self.send({"type": "move", "x": x, "y": 9000}) for x in range(4000, 30000, 1500)]), ("its button is pressed", lambda: self.click(self.size[0] * 0.9, self.size[1] * 0.5)), ("a key is pressed", lambda: self.press("shift"))):
                act()
                time.sleep(5)
                on = not off()
                print(f"    THE SCREEN WAS OFF, and {'comes back' if on else 'stays off'} when {how}", flush=True)
                if on:
                    return

    def follow(self, rules, ends, seconds, every=300):
        """Whatever it asks, in the order in which it asks it. Each rule is what it says, what is done, and how many times at most (one).
        If nothing moves in ten minutes, neither on its screen nor in its disk, it waits for something that nobody knows how to answer."""
        began, used, kept, was = time.monotonic(), {}, 0, None
        moved, before, touched = began, (None, None), 0
        while not ends():
            now = time.monotonic() - began
            if now - touched > 100:
                # Without anybody touching it, a desktop switches its screen off.
                touched = now
                try:
                    for x in (32000, 31900):
                        self.send({"type": "move", "x": x, "y": 16000})
                except Lost:
                    pass  # It has a mouse that is not told a place.
            i = self.screen()
            # As small as a stamp, where a cursor that blinks is nothing.
            after = i and i.convert("L").resize((160, 100), Image.BOX), self.disk()
            if after[1] != before[1] or (after[0] is None) != (before[0] is None) or after[0] and max(ImageChops.difference(after[0], before[0]).getextrema()) > 60:
                moved, before = time.monotonic(), after
            if now > seconds or time.monotonic() - moved > 600:
                self.look()
                self.keep("lost")
                v = self.api.vm(self.vm)
                print("    THE MACHINE:", json.dumps({k: v.get(k) for k in v if k not in ("settings", "disks")}), flush=True)
                print(subprocess.run("ps -eo pid,stat,time,pcpu,rss,args | grep [q]emu-system | cut -c1-90; free -m", shell=True, stdout=subprocess.PIPE, text=True).stdout, flush=True)
                raise Lost(f"it did not end in {now:.0f} s. The screen says:\n{self.said()[:1500]}")
            left = any(used.get(n, 0) < (most[0] if most else 1) for n, (_, _, *most) in enumerate(rules))
            if now - kept > every:
                kept = now
                self.look()
                self.keep(f"minute {now / 60:.0f}")
                self.wake()
                print("      which says: " + " / ".join(self.said().splitlines())[:700], flush=True)
            if not left:
                # Reading takes processor from what is being installed.
                time.sleep(8)
                continue
            self.look()
            for n, (text, what, *most) in enumerate(rules):
                texts = [text] if isinstance(text, str) else text
                if used.get(n, 0) < (most[0] if most else 1) and all(self.has(t) for t in texts):
                    # What is still being drawn is read again before it is answered.
                    time.sleep(1.5)
                    self.look()
                    if not all(self.has(t) for t in texts):
                        break
                    self.keep(texts[0])
                    if (n, self.said()) == was:
                        time.sleep(4)
                    was = (n, self.said())
                    used[n] = used.get(n, 0) + 1
                    self.do(*what)
                    time.sleep(2)
                    break
            else:
                time.sleep(3)


class Web:
    """What the installers ask for by the network, and what they tell. Only this computer and its machines get to it."""

    def __init__(self, port, folder):
        self.pages, self.asked, web = {}, [], self

        class One(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                name = self.path.strip("/").split("?")[0]
                web.asked.append(name)
                print(f"    asked for /{name}", flush=True)
                body = web.pages.get(name)
                self.send_response(200 if body is not None or name == "end" else 404)
                b = (body or "").encode()
                self.send_header("content-length", str(len(b)))
                self.end_headers()
                self.wfile.write(b)

            def do_POST(self):
                b = self.rfile.read(int(self.headers.get("content-length", 0)))
                name = re.sub(r"[^a-z0-9-]", "", self.path)
                with open(f"{folder}/said-{name}.txt", "wb") as f:
                    f.write(b)
                print(f"    told in said-{name}.txt, which ends with:\n" + b.decode(errors="replace")[-1500:], flush=True)
                self.send_response(200)
                self.send_header("content-length", "0")
                self.end_headers()

            def log_message(self, *_):
                pass
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", port), One)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
