// The page pressed as a person does, in a real browser without a window: a trial says what is pressed by the name
// that is read on it. Nothing to install: Node 22 or later, and Chrome or Chromium (CHROME=/its/path if it is elsewhere).
//
//   import { trial } from "./page.mjs";
//   await trial("a new machine", { url: "https://127.0.0.1:8443", anyCertificate: true }, async (p) => {
//     await p.signIn(process.env.PASSWORD);              // admin; signIn(password, "ana") for another
//     await p.press("New machine");                      // a button, link, tab, menu entry or tick, by what it says
//     await p.write("Name", "web");                      // a field by its label or its `name`; in a list, the text of the option
//     await p.press("Create and start");                 // it waits until it is there and can be pressed
//     await p.see("Running", 60);                        // a text of the page, waiting up to 60 seconds. p.gone("…") too
//     await p.shot("web.png");                           // a picture; shot("x.png", ".console") only of a part
//     p.check("it has a screen", await p.js(`return !!document.querySelector(".console")`));
//   });
//
// With a dialog or a menu open, only what is inside it is looked for. p.press("Delete…", { in: "li|before-upgrade" }) presses
// inside what has that text, and p.closed() waits for the dialog to close, or fails with what it says is wrong.
// In a page that is not ours: p.click("#kc-login"), p.fill("#username", "ana"), p.go(address). { phone: true } is a phone, pressed with
// a finger. p.key("Control+k"), p.type("…") and p.file(".iso", path) give keys, letters and files. p.passkeys() gives the browser a
// device for passkeys, and p.clipboard() lets the page use the clipboard. p.send(method, params) reaches the rest of the DevTools protocol. open(options) gives a `p` without a trial:
// each one is another browser with an empty profile, so several people can be in at once.
// If something fails, the picture, the text of the page and its errors are left in the folder SHOTS, or in this one, unless the options say
// { pictures: false }; and the program ends with 1. What is written in a field is never said, not even in an error.
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
// See `slow` in installed.py.
const SLOW = existsSync("/run/trial-slow") ? Number(readFileSync("/run/trial-slow", "utf8")) : 1;

const SHOTS = resolve(process.env.SHOTS ?? "."), began = Date.now();
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export const say = (...a) => console.log(`[${((Date.now() - began) / 1000).toFixed(1).padStart(6)}]`, ...a);

function program() {
  const usual = process.platform === "win32" ? ["C:/Program Files/Google/Chrome/Application/chrome.exe", "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe"]
    : ["/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"];
  const found = process.env.CHROME ?? usual.find(existsSync);
  if (!found) throw new Error("There is no Chrome nor Chromium: say where it is with CHROME");
  return found;
}

// Runs in the page. What is seen, what it is called and what is in front of the rest.
const EYES = `
  const seen = (e) => e.checkVisibility({ visibilityProperty: true }) && e.getClientRects().length > 0;
  const clean = (t) => (t ?? "").replace(/\\s+/g, " ").trim();
  const nameOf = (e) => clean(e.getAttribute("aria-label") || e.innerText || e.textContent || e.title);
  const front = () => [...document.querySelectorAll("[role=menu], [role=listbox]")].filter(seen).at(-1) ?? [...document.querySelectorAll("dialog[open]")].at(-1) ?? document.body;
  const inside = (q) => {
    if (!q) return front();
    const [css, text = ""] = q.split("|"), all = [...document.querySelectorAll(css)].filter((e) => seen(e) && clean(e.innerText).includes(text));
    return text ? all.sort((a, b) => a.innerText.length - b.innerText.length)[0] : all[0];
  };
  const best = (all, name, of) => all.find((e) => of(e) === name) ?? all.find((e) => of(e).startsWith(name)) ?? all.find((e) => of(e).includes(name));
  const button = (name, q) => { const w = inside(q); return w && best([...w.querySelectorAll("button, a[href], summary, [role=menuitem], [role=tab], [role=option], label.check")].filter(seen), name, nameOf); };
  const labelOf = (e) => clean(e.getAttribute("aria-label") || e.closest("label")?.querySelector("span")?.innerText || e.closest("label")?.innerText || e.placeholder);
  const control = (name, q) => { const w = inside(q), all = w ? [...w.querySelectorAll("input:not([type=file]), select, textarea")].filter(seen) : []; return best(all, name, labelOf) ?? all.find((e) => e.name === name); };
`;
const KEYS = { Enter: [13, "\r"], Tab: [9], Escape: [27], Backspace: [8], Delete: [46], Home: [36], End: [35], PageUp: [33], PageDown: [34], ArrowLeft: [37], ArrowUp: [38], ArrowRight: [39], ArrowDown: [40],
  Shift: [16, , "ShiftLeft"], Control: [17, , "ControlLeft"], Alt: [18, , "AltLeft"], " ": [32, " ", "Space"] };
// The place of each sign in a keyboard of the United States, which is what the screen of a machine sends.
const SIGNS = { "-": "Minus", "=": "Equal", "[": "BracketLeft", "]": "BracketRight", ";": "Semicolon", "'": "Quote", "`": "Backquote", "\\": "Backslash", ",": "Comma", ".": "Period", "/": "Slash" };
const ABOVE = { "_": "-", "+": "=", "{": "[", "}": "]", ":": ";", '"': "'", "~": "`", "|": "\\", "<": ",", ">": ".", "?": "/", "!": "1", "@": "2", "#": "3", $: "4", "%": "5", "^": "6", "&": "7", "*": "8", "(": "9", ")": "0" };

/** Opens a browser at `url`. Its certificate has to be good, as for a person, unless `anyCertificate`: then there are no passkeys.
 * An authority that the user trusts (~/.pki/nssdb) counts. `hosts` gives names their address; `more` are options of Chrome. */
export async function open({ url, size = [1280, 800], phone = false, anyCertificate = false, hosts = {}, more = [], dark = false } = {}) {
  if (typeof WebSocket !== "function") throw new Error("It needs Node 22 or later");
  const profile = mkdtempSync(join(tmpdir(), "oxhive-page-"));
  const map = Object.entries(hosts).map(([name, to]) => `MAP ${name} ${to}`).join(",");
  const chrome = spawn(program(), ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "--disable-extensions", "--lang=en-US", ...(process.getuid?.() === 0 ? ["--no-sandbox"] : []),
    ...(anyCertificate ? ["--ignore-certificate-errors"] : []), ...(map ? [`--host-resolver-rules=${map}`] : []), ...more, "about:blank"], { stdio: "ignore" });
  const end = () => chrome.kill();
  process.once("exit", end);
  let port;
  for (let i = 0; !port; i++) {
    if (i > 150 || chrome.exitCode !== null) throw new Error("The browser did not start");
    await sleep(200);
    try { port = Number(readFileSync(join(profile, "DevToolsActivePort"), "utf8").split("\n")[0]); } catch { /* not yet */ }
  }
  let tab;
  for (let i = 0; !tab; i++) {
    if (i > 50) throw new Error("The browser has no page");
    tab = (await fetch(`http://127.0.0.1:${port}/json`).then((r) => r.json())).find((x) => x.type === "page");
    if (!tab) await sleep(200);
  }
  const ws = new WebSocket(tab.webSocketDebuggerUrl), waiting = new Map(), errors = [], workers = [];
  await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = () => no(new Error("The browser does not answer")); });
  let last = 0;
  ws.onmessage = (m) => {
    const d = JSON.parse(m.data);
    if (d.id) { waiting.get(d.id)?.(d); waiting.delete(d.id); }
    if (d.method === "Target.attachedToTarget") workers.push(d.params.sessionId);
    if (d.method === "Runtime.exceptionThrown") errors.push(d.params.exceptionDetails.exception?.description ?? d.params.exceptionDetails.text);
    if (d.method === "Log.entryAdded" && d.params.entry.level === "error") errors.push(`${d.params.entry.text} ${d.params.entry.url ?? ""}`);
  };
  const send = (method, params = {}, sessionId) => new Promise((ok, no) => { const id = ++last; waiting.set(id, (d) => (d.error ? no(new Error(`${method}: ${d.error.message}`)) : ok(d.result))); ws.send(JSON.stringify({ id, method, params, sessionId })); });
  /** Runs it in the page and gives what it returns, which has to be said with `return`. It can use await. */
  const js = async (code) => {
    const r = await send("Runtime.evaluate", { expression: `(async () => {${EYES}${code}\n})()`, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description?.split("\n")[0].replace(/^Error: /, "") ?? r.exceptionDetails.text);
    return r.result.value;
  };
  /** Until it gives something, and that is what it returns. While the page changes, what fails is asked again. */
  const until = async (what, code, seconds = 15) => {
    let why = "";
    for (const limit = Date.now() + seconds * SLOW * 1000; ;) {
      try { const v = await (typeof code === "function" ? code() : js(code)); if (v) return v; } catch (e) { why = `: ${e.message}`; }
      if (Date.now() > limit) throw new Error(`After ${seconds} s, ${what}${why}`);
      await sleep(150);
    }
  };
  const touch = (type, points) => send("Input.dispatchTouchEvent", { type, touchPoints: points.map(([x, y]) => ({ x, y })) });
  /** At a point of the window, with the finger if it is a phone. */
  /** What a hand has done so far: presses, lines or pieces that were dragged, and fields that were written or chosen. */
  const done = { presses: 0, drags: 0, fields: 0 };
  const tap = async (x, y, { right = false, times = 1 } = {}) => {
    done.presses++;
    if (phone) { await touch("touchStart", [[x, y]]); await sleep(40); await touch("touchEnd", []); } else {
      const button = right ? "right" : "left";
      await send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
      for (let n = 1; n <= times; n++) for (const type of ["mousePressed", "mouseReleased"]) await send("Input.dispatchMouseEvent", { type, x, y, button, clickCount: n });
    }
    await sleep(200);
  };
  /** Where the middle of it is, once it is still, can be used and nothing covers it. */
  const place = (what, finder, seconds) => until(what, `const e = ${finder};
    if (!e) throw new Error("it is not there");
    if (e.disabled || e.getAttribute("aria-disabled") === "true" || e.querySelector(":scope > input:disabled")) throw new Error("it is off" + (e.title ? ": " + e.title : ""));
    // A link that goes on in the next line has a piece in each one, and the middle of both together may be of neither.
    const still = () => { const r = [...e.getClientRects()].sort((a, b) => b.width * b.height - a.width * a.height)[0] ?? e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; }, wait = () => new Promise((r) => setTimeout(r, 60));
    let a = still(), x, y, top;
    const free = () => { x = a[0] + a[2] / 2; y = a[1] + a[3] / 2; top = document.elementFromPoint(x, y); return top && (e.contains(top) || top.contains(e) || top.closest("label")?.contains(e)); };
    // Outside the window, or under the bar of a long dialog: a person moves the page until it is seen.
    if (a[1] < 0 || a[1] + a[3] > innerHeight || a[0] < 0 || !free()) e.scrollIntoView({ block: "center" });
    await wait(); a = still(); await wait();
    if (a.join() !== still().join()) throw new Error("it moves");
    if (!free()) throw new Error("something covers it: " + (top?.cloneNode().outerHTML ?? "nothing is seen").slice(0, 120));
    return [x, y];`, seconds);
  const named = (name, q) => `button(${JSON.stringify(name)}, ${JSON.stringify(q ?? null)})`, called = (name, q) => `control(${JSON.stringify(name)}, ${JSON.stringify(q ?? null)})`;
  /** Its value goes to the browser apart from the code, so that no error can repeat it. */
  const put = async (finder, value, what, seconds) => {
    done.fields++;
    const at = await place(`${what} cannot be written`, finder, seconds);
    if (await js(`return ${finder}.tagName`) === "SELECT") {
      await js(`const e = ${finder}, o = best([...e.options], ${JSON.stringify(String(value))}, (x) => clean(x.textContent)) ?? [...e.options].find((x) => x.value === ${JSON.stringify(String(value))});
        if (!o) throw new Error("The list has only: " + [...e.options].map((x) => clean(x.textContent)).join(", "));
        e.value = o.value; for (const t of ["input", "change"]) e.dispatchEvent(new Event(t, { bubbles: true }));`);
    } else { await tap(...at); done.presses--; await js(`${finder}.select?.()`); await send("Input.insertText", { text: String(value) }); }
    await sleep(100);
  };

  const p = {
    send, js, until, tap, touch, errors, sleep, phone, done,
    /** In the last worker that the page started after the first time that this was called. */
    async worker(code) {
      await send("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: false, flatten: true });
      if (!workers.length) await sleep(500);
      if (!workers.length) throw new Error("The page has no worker");
      return (await send("Runtime.evaluate", { expression: code, returnByValue: true }, workers.at(-1))).result.value;
    },
    async go(to) { await send("Page.navigate", { url: new URL(to, url).href }); await sleep(300); await until("the page did not load", `return document.readyState === "complete"`, 30); },
    async signIn(password, user = "admin") {
      if (!password) throw new Error("signIn needs the password");
      await p.go(url);
      await p.write("User", user, { seconds: 40 });
      await p.write("Password", password);
      await p.press("Log in");
      const wrong = await until("it did not let us in", `const e = document.querySelector("form .error")?.innerText; return e ? { e } : !document.querySelector("input[name=password]") && {}`, 40);
      if (wrong.e) throw new Error(`It did not let us in: ${wrong.e}`);
    },
    /** From one point to another without letting go, as a hand does it. A finger holds first. `over` runs before it is let go. */
    async drag(from, to, { steps = 8, finger = phone, hold = finger ? 550 : 0, stop = 60, over } = {}) {
      done.drags++;
      const way = Array.from({ length: steps }, (_, i) => from.map((v, k) => v + ((to[k] - v) * (i + 1)) / steps)), mouse = (type, [x, y]) => send("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1 });
      if (finger) await touch("touchStart", [from]); else { await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: from[0], y: from[1] }); await mouse("mousePressed", from); }
      if (hold) await sleep(hold);
      for (const at of way) { if (finger) await touch("touchMove", [at]); else await mouse("mouseMoved", at); await sleep(16); }
      await sleep(stop);
      await over?.();
      if (finger) await touch("touchEnd", []); else await mouse("mouseReleased", to);
      await sleep(150);
    },
    async press(name, { in: q, seconds = 15, ...how } = {}) { await tap(...await place(`"${name}" cannot be pressed`, named(name, q), seconds), how); },
    /** The same by CSS, or by CSS and text: "td|web". */
    async click(css, { seconds = 15, ...how } = {}) { await tap(...await place(`${css} cannot be pressed`, `inside(${JSON.stringify(css)})`, seconds), how); },
    write: (label, value, { in: q, seconds = 15 } = {}) => put(called(label, q), value, `the field "${label}"`, seconds),
    fill: (css, value, { seconds = 15 } = {}) => put(`inside(${JSON.stringify(css)})`, value, css, seconds),
    /** What a field has now. */
    value: (label, q) => js(`const e = ${called(label, q)}; return e && (e.type === "checkbox" ? e.checked : e.tagName === "SELECT" ? clean(e.selectedOptions[0]?.textContent) : e.value)`),
    see: (text, seconds = 15) => until(`"${text}" is not on the page`, `return clean(document.body.innerText).includes(${JSON.stringify(text)})`, seconds),
    gone: (text, seconds = 15) => until(`"${text}" is still on the page`, `return !clean(document.body.innerText).includes(${JSON.stringify(text)})`, seconds),
    /** Until no dialog is open. What it says that is wrong ends the wait. */
    async closed(seconds = 30) {
      const wrong = await until("the dialog is still open", `const d = [...document.querySelectorAll("dialog[open]")].at(-1); if (!d) return { ok: true };
        const e = [...d.querySelectorAll(".error, input:invalid, select:invalid, textarea:invalid")].filter(seen).map((x) => x.validationMessage ? labelOf(x) + ": " + x.validationMessage : clean(x.innerText)).filter(Boolean)[0]; return e && { e }`, seconds);
      if (wrong.e) throw new Error(`The dialog says: ${wrong.e}`);
    },
    /** All that can be read, or what a part of the page says. */
    text: (css = "body") => js(`return inside(${JSON.stringify(css)})?.innerText ?? null`),
    /** The file that a person would choose. `accept` is the kind that the field says, such as ".iso". */
    async file(accept, path) {
      const { result } = await send("Runtime.evaluate", { expression: `[...document.querySelectorAll("input[type=file]")].filter((e) => e.accept.includes(${JSON.stringify(accept)})).at(-1)` });
      if (!result.objectId) throw new Error(`Nothing asks for a file ${accept}`);
      await send("DOM.setFileInputFiles", { objectId: result.objectId, files: [resolve(path)] });
    },
    /** One key, such as "Enter", "a" or "Control+k". */
    async key(what) {
      const parts = what.length > 1 ? what.split(/\+(?=.)/) : [what], k = parts.pop(), hold = parts.map((m) => (m === "Ctrl" ? "Control" : m));
      if (hold.some((m) => !["Alt", "Control", "Shift"].includes(m)) || (k.length > 1 && !KEYS[k])) throw new Error("There is no such key");
      const event = (type, name, sign, bits) => {
        const [v, , code] = KEYS[name] ?? [], plain = name.length === 1 ? (ABOVE[name] ?? name).toUpperCase() : name;
        return send("Input.dispatchKeyEvent", { type: type === "up" ? "keyUp" : sign ? "keyDown" : "rawKeyDown", key: name, modifiers: bits, windowsVirtualKeyCode: v ?? (/^[A-Z0-9]$/.test(plain) ? plain.charCodeAt(0) : 0),
          code: code ?? (v ? name : /^[A-Z]$/.test(plain) ? `Key${plain}` : /^\d$/.test(plain) ? `Digit${plain}` : SIGNS[plain] ?? ""), ...(sign ? { text: sign } : {}) });
      };
      if (k.length === 1 && !hold.length && (ABOVE[k] || /[A-Z]/.test(k))) hold.push("Shift");
      const bits = hold.reduce((n, m) => n | { Alt: 1, Control: 2, Shift: 8 }[m], 0);
      for (const m of hold) await event("down", m, "", bits);
      await event("down", k, bits & 3 ? "" : KEYS[k] ? KEYS[k][1] ?? "" : k, bits);
      await sleep(25);
      await event("up", k, "", bits);
      for (const m of [...hold].reverse()) await event("up", m, "", 0);
      await sleep(40);
    },
    /** Letter by letter, as with a keyboard: this is how the screen of a machine is written to. */
    async type(text) { for (const c of text) await p.key(c === "\n" ? "Enter" : c); },
    /** Lets the page read and write the clipboard, as a person who says yes when the browser asks. */
    clipboard: () => send("Browser.grantPermissions", { permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"], origin: new URL(url).origin }),
    /** A device of this browser that keeps passkeys and says that the person is there. It stays when the tab goes to another site. */
    async passkeys(more = {}) {
      await send("WebAuthn.enable");
      const { authenticatorId } = await send("WebAuthn.addVirtualAuthenticator", { options: { protocol: "ctap2", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true, ...more } });
      return { id: authenticatorId, kept: async () => (await send("WebAuthn.getCredentials", { authenticatorId })).credentials.map((c) => ({ id: c.credentialId, at: c.rpId, uses: c.signCount })),
        /** Whether the person passes the check of the device. */
        person: (there) => send("WebAuthn.setUserVerified", { authenticatorId, isUserVerified: there }), remove: () => send("WebAuthn.removeVirtualAuthenticator", { authenticatorId }) };
    },
    async shot(file, css, scale = 1) {
      const r = css && await js(`const r = inside(${JSON.stringify(css)}).getBoundingClientRect(); return [r.x, r.y, r.width, r.height]`);
      const { data } = await send("Page.captureScreenshot", { format: "png", ...(r && { clip: { x: r[0], y: r[1], width: r[2], height: r[3], scale } }) }), to = resolve(SHOTS, file);
      mkdirSync(SHOTS, { recursive: true });
      writeFileSync(to, Buffer.from(data, "base64"));
      return to;
    },
    async close() {
      process.off("exit", end);
      await Promise.race([send("Browser.close").catch(() => {}), sleep(2000)]);
      ws.close();
      end();
      await sleep(300);
      try { rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch { /* it is among the temporary files */ }
    },
  };
  for (const domain of ["Page", "Runtime", "DOM", "Log"]) await send(`${domain}.enable`);
  const [width, height] = phone ? [390, 844] : size;
  await send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: phone ? 2 : 1, mobile: phone });
  if (phone) await send("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: dark ? "dark" : "light" }] });
  if (url) await p.go(url);
  return p;
}

/** Runs one trial, says what is good and what failed, and closes the browser. The program ends with 1 if something failed. */
export async function trial(name, options, body) {
  if (process.env.ONLY ? process.env.ONLY !== name : options.asked) return true;
  const failed = [];
  let p;
  say(`== ${name}`);
  try {
    p = await open(options);
    p.check = (what, good, detail = "") => { say(good ? "ok    " : "FAILED", what, good ? "" : detail); if (!good) failed.push(what); return !!good; };
    await body(p);
  } catch (e) { say("FAILED", e.message); failed.push(e.message); }
  if (failed.length && p && options.pictures !== false) {
    const file = `failed-${name.replace(/[^a-z0-9]+/gi, "-")}`;
    // One that does not answer any more has no picture.
    try { say("seen:", await Promise.race([p.shot(`${file}.png`), sleep(20000).then(() => { throw new Error(); })])); writeFileSync(resolve(SHOTS, `${file}.txt`), `${await p.text()}\n\n${p.errors.join("\n")}\n`); } catch { /* the browser is gone */ }
  }
  await p?.close();
  say(failed.length ? `== ${name}: ${failed.length} failed` : `== ${name}: good`);
  if (failed.length) process.exitCode = 1;
  return !failed.length;
}
