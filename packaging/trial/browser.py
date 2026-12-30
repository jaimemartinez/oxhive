"""A real Chrome for the trials, with what comes with Python and the program chromedriver: it presses what a person would press."""
import base64, http.client, json, shutil, socket, subprocess, time

# What can be seen and pressed: an element that is hidden or off does not count.
FIND = """
const [text, exact] = arguments, there = document.querySelector("dialog[open]:last-of-type") ?? document;
const said = (e) => (e.innerText.trim() || e.getAttribute("aria-label") || "").trim();
return [...there.querySelectorAll("button, a, [role=menuitem]")].find((e) => e.checkVisibility() && !e.disabled && e.getAttribute("aria-disabled") !== "true"
  && (exact ? said(e).replace(/…$/, "") === text.replace(/…$/, "") : said(e).startsWith(text))) ?? null;
"""


class Browser:
    def __init__(self, log="/dev/null", more=()):
        self.more = more
        self.log = open(log, "ab")
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        program = shutil.which("chromedriver")
        if not program:
            raise SystemExit("chromedriver is missing")
        self.p, self.at = subprocess.Popen([program, f"--port={self.port}"], stdout=self.log, stderr=self.log), None

    def __enter__(self):
        end = time.time() + 30
        while True:
            try:
                # A page that waits for a person would wait for ever: no sandbox, because the trial runs as root.
                args = ["--headless=new", "--no-sandbox", "--window-size=1280,1000", "--disable-dev-shm-usage", *self.more]
                self.at = "/session/" + self.ask("POST", "/session", {"capabilities": {"alwaysMatch": {"goog:chromeOptions": {"args": args}}}})["sessionId"]
                return self
            except OSError:
                if time.time() > end:
                    self.__exit__()
                    raise
                time.sleep(0.2)

    def __exit__(self, *_):
        try:
            if self.at:
                self.ask("DELETE", self.at)
        except (OSError, RuntimeError):
            pass
        self.p.kill()
        self.p.wait()
        self.log.close()

    def ask(self, method, path, body=None):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=120)
        c.request(method, path, None if body is None else json.dumps(body), {"content-type": "application/json"})
        r = c.getresponse()
        v = json.loads(r.read())["value"]
        if r.status != 200:
            raise RuntimeError(v["message"].splitlines()[0])
        return v

    def go(self, url):
        self.ask("POST", self.at + "/url", {"url": url})

    def js(self, text, *args):
        return self.ask("POST", self.at + "/execute/sync", {"script": text, "args": args})

    def text(self):
        """What is read now: of the dialog, if there is one."""
        return self.js("return (document.querySelector('dialog[open]:last-of-type') ?? document.body).innerText")

    def until(self, what, f, seconds=60):
        end, last = time.time() + seconds, None
        while time.time() < end:
            try:
                v = f()
                if v:
                    return v
            except RuntimeError as e:
                last = e
            time.sleep(0.2)
        raise SystemExit(f"the page never got to: {what} ({last})\n{self.text()[:3000]}")

    def reads(self, text, seconds=60):
        self.until(f"saying {text!r}", lambda: text in self.text(), seconds)

    def press(self, text, exact=False, seconds=60):
        """With the mouse, as a person: what is covered by something else cannot be pressed."""
        def one():
            e = self.js(FIND, text, exact)
            if not e:
                return False
            self.ask("POST", f"{self.at}/element/{next(iter(e.values()))}/click", {})
            return True
        self.until(f"a button {text!r}", one, seconds)

    def write(self, name, text):
        """In a field, by its name."""
        e = self.until(f"a field {name!r}", lambda: self.js("return (document.querySelector('dialog[open]:last-of-type') ?? document).querySelector(`[name='${arguments[0]}']`)", name))
        at = f"{self.at}/element/{next(iter(e.values()))}"
        self.ask("POST", at + "/clear", {})
        self.ask("POST", at + "/value", {"text": text})

    def choose(self, name, label):
        """One of a list, by what it says."""
        done = """const s = (document.querySelector("dialog[open]:last-of-type") ?? document).querySelector(`select[name='${arguments[0]}']`);
          const o = s && [...s.options].find((o) => o.text === arguments[1]); if (!o) return false;
          s.value = o.value; for (const e of ["input", "change"]) s.dispatchEvent(new Event(e, { bubbles: true })); return true;"""
        self.until(f"{label!r} in {name!r}", lambda: self.js(done, name, label))

    def tick(self, name):
        e = self.until(f"a box {name!r}", lambda: self.js("return (document.querySelector('dialog[open]:last-of-type') ?? document).querySelector(`[name='${arguments[0]}']`)", name))
        self.ask("POST", f"{self.at}/element/{next(iter(e.values()))}/click", {})

    def enter(self, url, password, user="admin"):
        """Opens the page of a node and signs in by its form."""
        self.go(url)
        self.write("user", user)
        self.write("password", password)
        self.press("Log in", exact=True)
        self.until("being inside", lambda: not self.js("return document.querySelector('.login')"))

    def shot(self, path):
        with open(path, "wb") as f:
            f.write(base64.b64decode(self.ask("GET", self.at + "/screenshot")))
