"""The page pressed in a real browser, by the protocol that all of them have. Needs Chrome and chromedriver, in the PATH or
where CHROMEWEBDRIVER says. What is looked for is an XPath, and what is not found leaves a picture of what there was."""
import base64, json, os, subprocess, time, urllib.error, urllib.request

from installed import wait

PORT = 9515


class Page:
    def __init__(self, work, width=1200, height=1000):
        self.work = work
        self.driver = subprocess.Popen([os.path.join(os.environ.get("CHROMEWEBDRIVER", ""), "chromedriver"), f"--port={PORT}"], stdout=subprocess.DEVNULL)
        self.at = f"http://127.0.0.1:{PORT}/session"
        # As root, which these trials need, it has no sandbox of its own. It only opens our page.
        options = {"args": ["--headless=new", "--no-sandbox", f"--window-size={width},{height}"]}
        for _ in range(30):
            try:
                self.at += "/" + self.ask("POST", "", {"capabilities": {"alwaysMatch": {"goog:chromeOptions": options}}})["sessionId"]
                return
            except urllib.error.HTTPError as e:
                self.driver.kill()
                raise SystemExit(f"the browser does not start: {e.read()[:1000]}")
            except OSError:
                time.sleep(1)
        self.driver.kill()
        raise SystemExit("the browser does not start")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        try:
            self.ask("DELETE", "")
        except OSError:
            pass
        self.driver.kill()
        self.driver.wait()

    def ask(self, method, path, body=None):
        r = urllib.request.Request(self.at + path, None if body is None else json.dumps(body).encode(), {"content-type": "application/json"}, method=method)
        return json.load(urllib.request.urlopen(r, timeout=60))["value"]

    def go(self, url):
        self.ask("POST", "/url", {"url": url})

    def enter(self, url, user, password):
        self.go(url)
        self.write("//input[@name='user']", user)
        self.write("//input[@name='password']", password)
        self.press("//button[normalize-space(.)='Log in']")
        self.find("//button[contains(@class,'user')]")

    def lost(self, what):
        self.picture("lost")
        raise SystemExit(f"{what}. The page says: {self.text('//body')[:3000]}")

    def now(self, xpath):
        try:
            return next(iter(self.ask("POST", "/element", {"using": "xpath", "value": xpath}).values()))
        except urllib.error.HTTPError:
            return None

    def find(self, xpath, seconds=30):
        return wait(lambda: self.now(xpath), seconds) or self.lost(f"it is not in the page: {xpath}")

    def gone(self, xpath, seconds=30):
        return wait(lambda: not self.now(xpath), seconds)

    def press(self, xpath, seconds=30):
        def done():
            e = self.now(xpath)
            try:
                return e and self.ask("POST", f"/element/{e}/click", {}) is None
            except urllib.error.HTTPError:
                return False  # something is over it, or it has just been drawn again
        if not wait(done, seconds):
            self.lost(f"it cannot be pressed: {xpath}")

    def write(self, xpath, text):
        e = self.find(xpath)
        self.ask("POST", f"/element/{e}/clear", {})
        self.ask("POST", f"/element/{e}/value", {"text": text})

    def text(self, xpath):
        e = self.now(xpath)
        return self.ask("GET", f"/element/{e}/text") if e else ""

    def picture(self, name):
        with open(f"{self.work}/page-{name}.png", "wb") as f:
            f.write(base64.b64decode(self.ask("GET", "/screenshot")))
