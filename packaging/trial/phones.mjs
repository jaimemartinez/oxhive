// The page in the browsers that people have: Safari of an iPhone and of an iPad (in the simulators of Xcode), Safari of a Mac and Firefox.
// Against a made-up node (phones-node.mjs): what is looked at is the page, and not what it governs.
// node packaging/trial/phones.mjs KIND FOLDER     KIND: ios (UDID says which simulator and FINGER where WebDriverAgent was compiled, with Appium in 4723), safari, firefox (their drivers in 4444), chrome (CHROME, and SIZE as 820x1180)
// ONLY=screen,dialogs does only those parts. The pictures and the names that a screen reader gets are left in FOLDER.
import { execFile, spawn } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { promisify } from "node:util";
import { got, page, serve, unanswered } from "./phones-node.mjs";

const [kind, folder] = process.argv.slice(2), { UDID, FINGER, CHROME } = process.env, PORT = 8231, URL_ = `http://127.0.0.1:${PORT}/`;
const only = process.env.ONLY?.split(","), look = readFileSync(new URL("phones-look.js", import.meta.url), "utf8");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms)), run = promisify(execFile);
// Waited for without stopping: the made-up node is in this same process.
const order = async (...a) => (await run(a[0], a.slice(1), { encoding: "utf8", timeout: 120000 })).stdout;
mkdirSync(folder, { recursive: true });
let bad = 0, good = 0;
const say = (ok, what, more = "") => { ok ? good++ : bad++; console.log(`${ok ? "ok" : "FAIL"} ${what}${!ok && more !== "" ? `\n     ${typeof more === "string" ? more : JSON.stringify(more)}` : ""}`); return ok; };

// ---- The hands: what each browser is told from outside. Places are those of the page ----

// Not with `fetch`: it does not wait more than five minutes, and the first time what holds the finger in a simulator is compiled.
const driver = (base) => async (method, path, body) => {
  const text = await new Promise((ok, no) => {
    const q = request(base + path, { method, headers: { "content-type": "application/json" }, timeout: 1200000 }, async (r) => { let t = ""; try { for await (const d of r) t += d; ok(t); } catch (e) { no(e); } });
    q.on("error", no).on("timeout", () => q.destroy(new Error(`${path}: it does not answer`)));
    q.end(body && JSON.stringify(body));
  }), v = JSON.parse(text).value;
  if (v?.error) throw new Error(`${path}: ${v.error}: ${String(v.message).slice(0, 300)}`);
  return v;
};

async function apple() {
  const ask = driver("http://127.0.0.1:4723");
  const s = `/session/${(await ask("POST", "/session", { capabilities: { alwaysMatch: { platformName: "iOS", "appium:automationName": "XCUITest", "appium:udid": UDID, "appium:bundleId": "com.apple.mobilesafari", "appium:noReset": true, "appium:connectHardwareKeyboard": false, "appium:forceSimulatorSoftwareKeyboardPresence": true,
    "appium:wdaLaunchTimeout": 600000, "appium:simulatorStartupTimeout": 600000, "appium:newCommandTimeout": 1200, "appium:usePrebuiltWDA": true, "appium:derivedDataPath": FINGER, "appium:showXcodeLog": true } } })).sessionId}`;
  const mobile = (what, args) => ask("POST", `${s}/execute/sync`, { script: `mobile: ${what}`, args: [args] });
  // Where the page begins on the glass. A sheet over all of it takes the finger, so that nothing is pressed while it is found out.
  let base = null, sideways = false;
  async function find() {
    await page(`const e = document.createElement("div"); e.id = "sheet"; e.popover = "manual"; e.style.cssText = "position: fixed; inset: 0; width: 100vw; height: 100vh; margin: 0; padding: 0; border: 0; opacity: .01";
      for (const t of ["pointerdown", "mousedown", "touchstart"]) e.addEventListener(t, (x) => { x.preventDefault(); }, { passive: false }); ([...document.querySelectorAll("dialog[open]")].at(-1) ?? document.body).append(e); e.showPopover(); pressed = null;`);
    try {
      const w = await page("return [innerWidth, innerHeight]"), to = { x: Math.round(w[0] / 2), y: Math.round(w[1] / 2) };
      await mobile("tap", to);
      // Safari asks about the password when it wants to, over the page.
      const p = await until("", "return pressed", 8).catch(async () => { console.log(`     something of the browser was over the page: ${await refuse("Not Now")}`); await mobile("tap", to); return until("no finger reached the page", "return pressed", 8); });
      const k = await page("return visualViewport.scale"); base = { x: to.x - p.x * k, y: to.y - p.y * k };
    } finally { await page(`document.getElementById("sheet")?.remove(); pressed = null;`); }
  }
  /** What is seen of the page moves inside of it when the keyboard opens. */
  const glass = async ({ x, y }) => { if (!base) await find(); const v = await page("return [visualViewport.offsetLeft, visualViewport.offsetTop, visualViewport.scale]"); return { x: base.x + (x - v[0]) * v[2], y: base.y + (y - v[1]) * v[2] }; };
  /** Something of the system or of the browser, and not of the page. */
  const outside = async (using, value) => (await ask("POST", `${s}/elements`, { using, value })).map((e) => Object.values(e)[0]);
  async function refuse(name, seconds = 10) {
    for (const end = Date.now() + seconds * 1000; Date.now() < end; await sleep(1000)) {
      const [e] = await outside("-ios predicate string", `type == 'XCUIElementTypeButton' AND label == '${name}'`);
      if (e) await ask("POST", `${s}/element/${e}/click`, {});
      else if (!await mobile("alert", { action: "accept", buttonLabel: name }).then(() => true, () => false)) continue;
      await sleep(1000);
      return true;
    }
    return false;
  }
  const fingers = (...paths) => ask("POST", `${s}/actions`, { actions: paths.map((steps, i) => ({ type: "pointer", id: `finger${i}`, parameters: { pointerType: "touch" }, actions: steps })) });
  const path = (a, b, ms) => [{ type: "pointerMove", duration: 0, ...a }, { type: "pointerDown", button: 0 }, { type: "pause", duration: 60 }, { type: "pointerMove", duration: ms, ...b }, { type: "pointerUp", button: 0 }];
  const whole = (p) => ({ x: Math.round(p.x), y: Math.round(p.y) });
  return {
    finger: true,
    tap: async (p) => mobile("tap", await glass(p)),
    hold: async (p) => mobile("touchAndHold", { ...await glass(p), duration: 1 }),
    drag: async (a, b) => fingers(path(whole(await glass(a)), whole(await glass(b)), 400)),
    pinch: async (p, from, to) => { const c = await glass(p); await fingers(path(whole({ x: c.x - from, y: c.y }), whole({ x: c.x - to, y: c.y }), 500), path(whole({ x: c.x + from, y: c.y }), whole({ x: c.x + to, y: c.y }), 500)); },
    /** With the keyboard of the glass, key by key. */
    async type(text) {
      for (const c of text) {
        const key = { "\n": "return", " ": "space", "\b": "delete" }[c] ?? c;
        // The keyboard may change its keys, as from capitals to small ones, between looking for one and touching it. Then nothing was touched.
        for (let i = 0; ; i++) try {
          const e = await ask("POST", `${s}/element`, { using: "-ios predicate string", value: `(type == 'XCUIElementTypeKey' OR type == 'XCUIElementTypeButton') AND (name ==[c] '${key}' OR label ==[c] '${key}')${c === "\n" ? " OR name == 'Return' OR name == 'go' OR name == 'Go'" : ""}` });
          await ask("POST", `${s}/element/${Object.values(e)[0]}/click`, {});
          break;
        } catch (e) { if (i === 2 || !/stale element/.test(e.message)) throw e; await sleep(500); }
      }
    },
    keyboard: async () => (await ask("POST", `${s}/elements`, { using: "class name", value: "XCUIElementTypeKeyboard" })).length > 0,
    async lying(on) { if (on === sideways) return; await ask("POST", `${s}/orientation`, { orientation: on ? "LANDSCAPE" : "PORTRAIT" }); sideways = on; base = null; await sleep(1500); },
    // The simulator does not always answer the first time.
    async dark(on) { for (let i = 0; ; i++) try { await order("xcrun", "simctl", "ui", UDID, "appearance", on ? "dark" : "light"); break; } catch (e) { if (i === 2) throw e; await sleep(5000); } await sleep(800); },
    async larger(on) { await order("xcrun", "simctl", "ui", UDID, "content_size", on ? "accessibility-large" : "large"); await sleep(800); },
    // Some systems give it as the glass is, also when it lies.
    shot: async (file) => { await order("xcrun", "simctl", "io", UDID, "screenshot", file); if (sideways && /pixelHeight: (\d+)[^]*pixelWidth: (\d+)/.exec(await order("sips", "-g", "pixelHeight", "-g", "pixelWidth", file)).slice(1).map(Number).reduce((h, w) => h > w)) await order("sips", "-r", "270", file); },
    /** What the browser asks over the page. */
    refuse,
    /** The browser, from the beginning. */
    async afresh(url) { await order("xcrun", "simctl", "terminate", UDID, "com.apple.mobilesafari").catch(() => {}); await sleep(2000); await this.open(url); await sleep(4000); },
    // The first times, a simulator that has just started may not answer.
    async open(url) { for (let i = 0; ; i++) try { await order("xcrun", "simctl", "openurl", UDID, url); break; } catch (e) { if (i === 4) throw e; await sleep(10000); } base = null; },
    /** What the system gives to whoever does not see the screen. */
    async heard() {
      const xml = await ask("GET", `${s}/source`), at = xml.indexOf("<XCUIElementTypeWebView");
      return [...xml.slice(at, xml.indexOf("</XCUIElementTypeWebView>")).matchAll(/<XCUIElementType(\w+)([^>]*)>/g)].map(([, type, a]) => ({ type, name: / label="([^"]*)"/.exec(a)?.[1] ?? "", value: / value="([^"]*)"/.exec(a)?.[1] ?? "", traits: / traits="([^"]*)"/.exec(a)?.[1] ?? "" }));
    },
    end: () => ask("DELETE", s),
  };
}

/** Firefox and Safari of a computer. Each session of Firefox has its own settings: what the system would say. */
async function desk() {
  const ask = driver("http://127.0.0.1:4444"), firefox = kind === "firefox";
  let s = null, last = URL_, dark = false, big = false, size = [1280, 860];
  async function begin() {
    if (s) await ask("DELETE", s);
    const prefs = { "layout.css.prefers-color-scheme.content-override": dark ? 0 : 1, "font.size.variable.x-western": big ? 32 : 16 };
    s = `/session/${(await ask("POST", "/session", { capabilities: { alwaysMatch: firefox ? { browserName: "firefox", "moz:firefoxOptions": { args: ["-headless"], prefs } } : { browserName: "safari" } } })).sessionId}`;
    await sized();
  }
  const sized = async () => { await ask("POST", `${s}/window/rect`, { x: 0, y: 0, width: size[0], height: size[1] }); await sleep(400); };
  const mouse = (steps) => ask("POST", `${s}/actions`, { actions: [{ type: "pointer", id: "mouse", parameters: { pointerType: "mouse" }, actions: steps }] });
  const to = (p, duration = 0) => ({ type: "pointerMove", duration, origin: "viewport", x: Math.round(p.x), y: Math.round(p.y) }), down = { type: "pointerDown", button: 0 }, up = { type: "pointerUp", button: 0 };
  const NAMED = { Tab: "\uE004", Enter: "\uE007", Escape: "\uE00C", "\n": "\uE007", ArrowDown: "\uE015" };
  const press = (keys, held) => ask("POST", `${s}/actions`, { actions: [{ type: "key", id: "keys", actions: [...(held ? [{ type: "keyDown", value: held }] : []), ...keys.flatMap((k) => [{ type: "keyDown", value: NAMED[k] ?? k }, { type: "keyUp", value: NAMED[k] ?? k }]), ...(held ? [{ type: "keyUp", value: held }] : [])] }] });
  /** With other settings it is another browser, where nobody has signed in. */
  async function again() { await begin(); await ask("POST", `${s}/url`, { url: last }); await page(`await fetch("/api/login", { method: "POST", body: '{"password":"let me in"}' })`); await ask("POST", `${s}/refresh`, {}); }
  await begin();
  return {
    finger: false,
    tap: (p) => mouse([to(p), down, up]),
    drag: (a, b) => mouse([to(a), down, ...[.25, .5, .75, 1].map((k) => to({ x: a.x + (b.x - a.x) * k, y: a.y + (b.y - a.y) * k }, 80)), up]),
    type: (text) => press([...text]),
    // Safari goes to the links and the buttons with Option.
    tab: () => press(["Tab"], firefox ? undefined : "\uE00A"),
    key: (k) => press([k]),
    async window(w, h) { size = [w, h]; await sized(); },
    async dark(on) { dark = on; if (firefox) await again(); else await order("osascript", "-e", `tell application "System Events" to tell appearance preferences to set dark mode to ${on}`); await sleep(1000); },
    ...(firefox && { larger: async (on) => { big = on; await again(); await sleep(1000); } }),
    // Without a graphics card, the picture that Safari gives of itself comes without its letters.
    shot: async (file) => (firefox ? writeFileSync(file, Buffer.from(await ask("GET", `${s}/screenshot`), "base64")) : order("screencapture", "-x", file)),
    open: async (url) => { last = url; await ask("POST", `${s}/url`, { url }); },
    /** The role and the name that the browser itself works out. */
    async heard() {
      const all = await ask("POST", `${s}/execute/sync`, { script: `const top = [...document.querySelectorAll("dialog[open]")].at(-1) ?? document; return [...top.querySelectorAll("button, a[href], input, select, textarea, summary, canvas, [role], nav, main, h1, h2, table, dialog, section, img")].filter((e) => e.checkVisibility()).slice(0, 220)`, args: [] });
      const out = [];
      for (const e of all) { const id = Object.values(e)[0]; try { out.push({ type: await ask("GET", `${s}/element/${id}/computedrole`), name: await ask("GET", `${s}/element/${id}/computedlabel`), value: "", traits: "" }); } catch { /* it went with a refresh */ } }
      return out;
    },
    end: () => ask("DELETE", s),
  };
}

/** Chrome with a small window, to try this same script anywhere. */
async function chrome() {
  const profile = `${folder}/profile`, b = spawn(CHROME, ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
  const at = await new Promise((ok) => { let t = ""; b.stderr.on("data", (d) => { t += d; const m = /127\.0\.0\.1:\d+/.exec(t); if (m) ok(m[0]); }); });
  const tab = (await (await fetch(`http://${at}/json`)).json()).find((x) => x.type === "page"), sock = new WebSocket(tab.webSocketDebuggerUrl), waits = new Map();
  await new Promise((r) => { sock.onopen = r; });
  let n = 0, size = (process.env.SIZE ?? "375x667").split("x").map(Number), shown = [];
  sock.onmessage = (m) => { const d = JSON.parse(m.data); waits.get(d.id)?.(d); waits.delete(d.id); };
  const send = (method, params = {}) => new Promise((ok, no) => { waits.set(++n, (d) => (d.error ? no(new Error(`${method}: ${d.error.message}`)) : ok(d.result))); sock.send(JSON.stringify({ id: n, method, params })); });
  const sized = () => send("Emulation.setDeviceMetricsOverride", { width: size[0], height: size[1], deviceScaleFactor: 2, mobile: true });
  const touch = (type, ...p) => send("Input.dispatchTouchEvent", { type, touchPoints: p.map(({ x, y }, id) => ({ x, y, id })) });
  const between = async (paths, ms = 300) => { await touch("touchStart", ...paths.map((p) => p[0])); for (let i = 1; i <= 8; i++) { await touch("touchMove", ...paths.map(([a, z]) => ({ x: a.x + (z.x - a.x) * i / 8, y: a.y + (z.y - a.y) * i / 8 }))); await sleep(ms / 8); } await touch("touchEnd"); };
  await sized();
  await send("Emulation.setTouchEmulationEnabled", { enabled: true });
  return {
    finger: true,
    tap: async (p) => { await touch("touchStart", p); await touch("touchEnd"); },
    hold: async (p) => { await touch("touchStart", p); await sleep(900); await touch("touchEnd"); },
    drag: (a, b) => between([[a, b]]),
    pinch: (p, from, to) => between([[{ x: p.x - from, y: p.y }, { x: p.x - to, y: p.y }], [{ x: p.x + from, y: p.y }, { x: p.x + to, y: p.y }]]),
    type: async (text) => { for (const c of text) if (c === "\n") for (const type of ["rawKeyDown", "char", "keyUp"]) await send("Input.dispatchKeyEvent", { type, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" }); else await send("Input.insertText", { text: c }); },
    lying: async (on) => { if (on !== size[0] > size[1]) size.reverse(); await sized(); await sleep(300); },
    dark: (on) => { shown = [{ name: "prefers-color-scheme", value: on ? "dark" : "light" }]; return send("Emulation.setEmulatedMedia", { features: shown }); },
    larger: (on) => send("Page.setFontSizes", { fontSizes: { standard: on ? 32 : 16 } }),
    shot: async (file) => writeFileSync(file, Buffer.from((await send("Page.captureScreenshot")).data, "base64")),
    open: (url) => send("Page.navigate", { url }),
    heard: async () => (await send("Accessibility.getFullAXTree")).nodes.filter((x) => !x.ignored).map((x) => ({ type: x.role?.value ?? "", name: x.name?.value ?? "", value: "", traits: "" })),
    end: async () => { await send("Browser.close").catch(() => {}); b.kill(); await sleep(500); try { rmSync(profile, { recursive: true, force: true }); } catch { /* still held */ } },
  };
}

// ---- What is done in the page, the same in all of them ----

async function until(what, code, seconds = 15) {
  for (const end = Date.now() + seconds * 1000; ;) { const v = await page(code); if (v) return v; if (Date.now() > end) throw new Error(what); await sleep(200); }
}
/** The middle of what has that name, over all the rest that is open, and in sight. */
const FIND = `const vis = (e) => e.checkVisibility({ visibilityProperty: true }) && e.getClientRects().length, top = document.querySelector(".menu") ?? [...document.querySelectorAll("dialog[open]")].at(-1) ?? document;
  const all = [...top.querySelectorAll("button, a, summary, label, input, select, textarea, canvas, [role=option]")].filter(vis), text = (e) => (e.getAttribute("aria-label") ?? e.textContent).trim();
  const find = (n) => (/^[.#\\[]/.test(n) ? [...top.querySelectorAll(n)].find(vis) : all.find((e) => text(e) === n) ?? all.find((e) => text(e).startsWith(n)));`;
async function place(n) {
  const p = await until(`there is no ${n}`, `${FIND} let e = find(${JSON.stringify(n)}); if (!e || e.disabled) return null; if (e.tagName === "LABEL") e = e.querySelector("input, select, textarea") ?? e;
    let r = e.getBoundingClientRect(); const v = visualViewport; if (r.top < v.offsetTop + 4 || r.bottom > v.offsetTop + v.height - 4) { e.scrollIntoView({ block: "center" }); await new Promise((r) => setTimeout(r, 250)); r = e.getBoundingClientRect(); }
    pressed = null; return { x: r.left + r.width / 2, y: r.top + r.height / 2 };`);
  return p;
}
async function press(n) {
  const p = await place(n);
  await hands.tap(p);
  await sleep(350);
  const there = await page("return pressed").catch(() => null);
  if (there && Math.hypot(there.x - p.x, there.y - p.y) > 12) throw new Error(`the finger went to ${Math.round(there.x)}, ${Math.round(there.y)} ("${there.on}") and not to ${n} in ${Math.round(p.x)}, ${Math.round(p.y)}`);
}
const go = async (path) => { await page(`location.hash = ${JSON.stringify(`#${path}`)}`); await until(`${path} does not come`, `return location.hash === ${JSON.stringify(`#${path}`)} && !document.querySelector("main.loading") && document.querySelector("main h1, main .console, main .detail")`); await sleep(700); };
const close = () => page(`document.querySelectorAll("dialog[open]").forEach((d) => d.close()); document.querySelectorAll("#alerts .alert").forEach((e) => e.remove()); document.activeElement?.blur()`);
let shots = 0;
const shot = async (name) => { const file = `${folder}/${String(++shots).padStart(3, "0")}-${name}.png`; try { await hands.shot(file); if (/^(machine-(light|dark)|screen$|own-\w+$)/.test(name)) await painted(name, file); } catch (e) { console.log(`     no picture ${name}: ${e.message.slice(0, 200)}`); } };
/** The canvas is not black on the glass, whatever it holds: the colour of the desk of the made-up machine is looked for in the last picture. */
async function painted(name, file) {
  if (kind !== "ios") return;
  const bmp = `${folder}/one.bmp`;
  try {
    await run("sips", ["-s", "format", "bmp", "-m", "/System/Library/ColorSync/Profiles/sRGB Profile.icc", file, "--out", bmp]);
    const b = readFileSync(bmp), at = b.readUInt32LE(10), step = b.readUInt16LE(28) / 8; let n = 0, all = 0;
    for (let i = at; i + 3 < b.length; i += step * 7) { all++; if (Math.abs(b[i] - 124) < 24 && Math.abs(b[i + 1] - 84) < 24 && Math.abs(b[i + 2] - 38) < 24) n++; }
    say(n > all / 200, `${name}: the screen of the machine is painted`, `${n} of ${all}`);
  } catch (e) { console.log(`     not looked at whether ${name} is painted: ${e.message.slice(0, 200)}`); } finally { rmSync(bmp, { force: true }); }
}
/** Nothing is wrong in what is seen now. */
async function clean(name, but = []) {
  const all = (await page(`const finger = ${hands.finger};\n${look}`)).filter((f) => !but.some((b) => b.test(f)));
  say(!all.length, `${name}: nothing is wrong in it`, all.slice(0, 14).join("\n     ") + (all.length > 14 ? `\n     and ${all.length - 14} more` : ""));
  return !all.length;
}
const part = async (name, does) => {
  if (only && !only.includes(name)) return;
  console.log(`---- ${name}`);
  try { await does(); } catch (e) { say(false, `${name} was not finished`, e.stack.split("\n").slice(0, 4).join("\n     ")); await shot(`${name}-stopped`); }
  await close().catch(() => {});
};
/** What the keyboard of the glass leaves in sight, and what it covers. */
const covered = () => page(`const v = visualViewport, d = [...document.querySelectorAll("dialog[open]")].at(-1), r = (e) => { const b = e?.getBoundingClientRect(); return b && [b.top, b.bottom].map(Math.round); };
  return { seen: [v.offsetTop, v.offsetTop + v.height].map(Math.round), window: innerHeight, scale: v.scale, field: r(document.activeElement), on: document.activeElement?.name || document.activeElement?.tagName, dialog: r(d), actions: r(d?.querySelector(".actions")), scrolled: scrollY };`);
const within = ([a, b], [c, d]) => a >= c - 1 && b <= d + 1;
/** Lying down, the keyboard and what goes over it may leave less than the height of a field: then its middle. */
const inSight = (a, b) => within(a, b) || b[1] - b[0] < 70 && (within([(a[0] + a[1]) / 2, (a[0] + a[1]) / 2], b) || Math.abs(a[1] - b[1]) < 3);

const PAGES = { overview: "/", machine: "/vm/100", networks: "/networks", map: "/networks/map", path: "/networks/map/port/node-1/eth1", draw: "/networks/map/edit", storage: "/storage", backups: "/backups", users: "/users", container: "/containers/200", nodes: "/nodes", alerts: "/alerts" };
const REST = ["/requests", "/scheduled", "/drives", "/isos", "/containers/images", "/imports", "/backups/copy", "/backups/sites", "/backups/b1/files", "/backups/signs/100", "/availability", "/advice", "/placement", "/cluster", "/modules", "/devices", "/setup", "/updates", "/logs", "/certificate", "/users/roles", "/users/company", "/users/directory", "/users/vpn", "/audit", "/activity", "/account", "/local", "/vm/101", "/vm/108"];
const DIALOGS = { machine: ["/", "New machine"], container: ["/", "New container"], hardware: ["/vm/101", "Edit"], disk: ["/vm/101", "Add"], snapshot: ["/vm/100", "Take"], network: ["/networks", "New network"], rule: ["/networks", "New rule"], user: ["/users", "New user"], location: ["/storage", "Add location"], policy: ["/backups", "Change"], pair: ["/nodes", "Pair with"], hour: ["/scheduled", "At an hour"] };

/** The first and the last field of the dialog that is open, touched, and what the keyboard leaves of it. */
async function fields(name, way) {
  const field = await page(`document.querySelectorAll("[data-n]").forEach((e) => { delete e.dataset.n; }); const all = [...document.querySelectorAll("dialog[open] input:not([type=checkbox], [type=radio], [type=file], [readonly]), dialog[open] textarea")].filter((e) => e.checkVisibility({ visibilityProperty: true }) && e.getClientRects().length && !e.disabled && !e.closest(".sr")); all.forEach((e, i) => { e.dataset.n = i; }); return all.length`);
  for (const i of [...new Set([0, field - 1])].filter((x) => x >= 0 && x < field)) {
    await press(`[data-n="${i}"]`);
    await sleep(900);
    const c = await covered();
    say(c.scale === 1 && c.field && inSight(c.field, c.seen), `${name}, ${way}: field ${i + 1} of ${field} is seen above the keyboard`, c);
    // With the dialog at its end, its buttons are those that save.
    const end = await page(`const d = document.querySelector("dialog[open]"); const had = d.scrollTop; d.scrollTop = 1e6; await new Promise((r) => setTimeout(r, 200)); const b = d.querySelector(".actions").getBoundingClientRect(); d.scrollTop = had; return [b.top, b.bottom].map(Math.round)`);
    say(inSight(end, c.seen), `${name}, ${way}: its buttons can be reached with the keyboard open`, { buttons: end, ...c });
    if (i === 0 || !within(end, c.seen)) await shot(`dialog-${name}-${way}-keyboard-${i}`);
  }
  await page("document.activeElement.blur()");
  // A slow computer takes its time to take the keyboard away.
  let left;
  for (let i = 0; i < 10 && (!i || left[0] || left[1]); i++) { await sleep(800); left = await page("return [scrollY, visualViewport.offsetTop, visualViewport.height, innerHeight, document.documentElement.style.cssText]"); }
  say(!left[0] && !left[1], `${name}, ${way}: all is where it was after the keyboard goes`, left);
}

const hands = await (await serve(PORT), { ios: apple, safari: desk, firefox: desk, chrome }[kind])();
const phone = hands.finger, HEARD = [];
try {
  if (kind === "safari") { await hands.open(`${URL_}letters`); await sleep(1500); await hands.shot(`${folder}/000-letters.png`); }
  await hands.open(URL_);
  await part("signing in", async () => {
    await until("the page does not open", `return !!document.querySelector(".login")`, 60);
    console.log(`     ${await page(`return navigator.userAgent + ", " + innerWidth + "x" + innerHeight + " of " + screen.width + "x" + screen.height + ", " + devicePixelRatio + " points, letters of " + getComputedStyle(document.documentElement).fontSize`)}`);
    await shot("login");
    await clean("the way in");
    await press("Password");
    await sleep(900);
    // The first keyboard of a simulator that has just started takes long.
    if (kind === "ios") for (let i = 0; i < 15 && !await hands.keyboard(); i++) { await sleep(2000); if (i % 5 === 4) await press("Password"); }
    if (kind === "ios") { say(await hands.keyboard(), "the keyboard comes when the password is touched"); const c = await covered(); say(c.scale === 1 && within(c.field, c.seen), "the password is seen above the keyboard, and nothing was enlarged", c); }
    await shot("login-keyboard");
    await hands.type("wrong\n");
    await until("a wrong password is not said", `return /not right/.test(document.querySelector(".login .error")?.textContent)`);
    say(true, "a wrong password is said");
    await page(`document.querySelector("[type=password]").value = ""`);
    if (await page(`return document.activeElement?.type !== "password"`)) await press("Password");
    await page(`document.querySelector("[type=password]").value = "let me i"`);
    await hands.type("n\n");
    await until("the page does not open", `return !!document.querySelector("main h1")`, 20);
    await sleep(1000);
    say(true, "signed in");
    if (hands.refuse) console.log(`     ${await hands.refuse("Not Now") ? "it asked whether to save the password" : "it did not ask to save the password"}`);
    await clean("the first page after signing in");
    await shot("first");
  });
  // Whatever happened there, the rest goes on.
  await page(`await fetch("/api/login", { method: "POST", body: '{"password":"let me in"}' }); if (!document.querySelector("main")) location.reload()`).catch(() => {});
  await until("the page does not open", `return !!document.querySelector("main h1")`, 30);

  const ways = phone ? [["upright", false], ["lying", true]] : [["wide", [1280, 860]], ["narrow", [700, 800]]];
  const turned = (w) => (phone ? hands.lying(w) : hands.window(...w));
  await part("pages", async () => {
    for (const dark of [false, true]) {
      await hands.dark(dark);
      await until("the page does not open", `return !!document.querySelector("main h1")`, 30);
      for (const [way, w] of ways) {
        await turned(w);
        for (const [name, path] of Object.entries(PAGES)) {
          await go(path);
          // Some versions ask it in the second page.
          if (hands.refuse && !dark && way === ways[0][0] && name === "machine" && await hands.refuse("Not Now", 6)) console.log("     it asked in the second page whether to save the password");
          await clean(`${name}, ${dark ? "dark" : "light"}, ${way}`);
          await shot(`${name}-${dark ? "dark" : "light"}-${way}`);
          if (!dark && way === ways[0][0] && ["overview", "machine", "networks", "users"].includes(name)) HEARD.push([name, await hands.heard()]);
        }
        if (!dark) for (const path of REST) { try { await go(path); await clean(`${path}, ${way}`); } catch (e) { say(false, `${path}, ${way}`, e.message); } }
      }
    }
    await hands.dark(false);
    await until("the page does not open", `return !!document.querySelector("main h1")`, 30);
    await turned(ways[0][1]);
  });

  await part("menus", async () => {
    await go("/vm/100");
    await press("More actions");
    const m = await until("the menu does not open", `const r = document.querySelector(".menu")?.getBoundingClientRect(); return r && [r.left, r.right, r.top, r.bottom, innerWidth, innerHeight]`);
    say(m[0] >= 0 && m[1] <= m[4] && m[2] >= 0 && m[3] <= m[5], "the menu of a machine fits", m);
    await clean("the menu of a machine");
    await shot("menu");
    HEARD.push(["menu", await hands.heard()]);
    await page(`document.querySelector(".menu button").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
    say(await page(`return !document.querySelector(".menu") && document.activeElement?.getAttribute("aria-label") === "More actions"`), "it closes, and the focus goes back to its button");
    if (await page(`return document.querySelector(".drawer")?.checkVisibility()`)) {
      await press("Menu");
      await sleep(400);
      await clean("the menu of the pages");
      await shot("drawer");
      await press("Storage");
      await until("the menu of the pages does not lead", `return location.hash === "#/storage"`);
      say(await page(`return !document.querySelector(".open")`), "the menu of the pages leads, and closes");
    }
    await press(".search");
    await sleep(700);
    if (kind === "ios") { const c = await covered(); say(c.scale === 1 && within(c.field, c.seen), "what is searched is seen above the keyboard", c); }
    await clean("the search");
    await shot("search");
    await hands.type("back");
    await until("nothing is found", `return /Backups/.test(document.querySelector("#found")?.textContent)`);
    if (kind === "ios") { const c = await page(`const e = document.querySelector("#found [aria-selected=true]").getBoundingClientRect(); return [e.top, e.bottom, visualViewport.offsetTop, visualViewport.offsetTop + visualViewport.height]`); say(c[0] >= c[2] && c[1] <= c[3], "the first that is found is above the keyboard", c); }
    await shot("search-found");
  });

  await part("dialogs", async () => {
    for (const [way, w] of ways) {
      await turned(w);
      for (const [name, [path, button]] of Object.entries(DIALOGS)) {
        try {
          await go(path);
          await press(button);
          await until(`${button} opens nothing`, `return !!document.querySelector("dialog[open]")`);
          await sleep(500);
          await clean(`the dialog ${name}, ${way}`);
          await shot(`dialog-${name}-${way}`);
          if (way === ways[0][0] && ["machine", "user"].includes(name)) HEARD.push([`dialog ${name}`, await hands.heard()]);
          if (kind === "ios") await fields(name, way);
        } catch (e) { say(false, `the dialog ${name}, ${way}, was not finished`, e.message); await shot(`dialog-${name}-${way}-stopped`); }
        await close();
        await sleep(300);
      }
    }
    await turned(ways[0][1]);
  });

  // What Safari 26 does, made up: the keyboard covers half of it, and what is seen stays moved down.
  if (kind === "chrome") await part("a window that stays moved", async () => {
    await hands.lying(true);
    await go("/networks");
    await press("New network");
    await sleep(500);
    const r = await page(`const v = visualViewport, put = (h, t) => { Object.defineProperty(v, "height", { value: h, configurable: true }); Object.defineProperty(v, "offsetTop", { value: t, configurable: true }); v.dispatchEvent(new Event("resize")); };
      put(120, 54); await new Promise((r) => setTimeout(r, 300)); const b = (e) => { const x = e.getBoundingClientRect(); return [x.top, x.bottom].map(Math.round); }, out = { seen: [54, 174], dialog: b(document.querySelector("dialog[open]")), shell: b(document.querySelector(".shell")) };
      delete v.height; delete v.offsetTop; v.dispatchEvent(new Event("resize")); await new Promise((r) => setTimeout(r, 300)); return { ...out, after: document.documentElement.style.cssText + " " + document.documentElement.className }`);
    say(within(r.dialog, r.seen) && within(r.shell, r.seen), "all goes to where the browser looks", r);
    say(!/[1-9]\d*px|\slow$/.test(r.after), "and goes back with the keyboard", r.after);
    // With real keys, all that comes is a strip over the page. Without a field, that is a bar of the browser.
    const strip = await page(`const v = visualViewport, whole = v.height, wait = () => new Promise((r) => setTimeout(r, 300)), below = () => document.documentElement.style.getPropertyValue("--below");
      const put = async (h) => { Object.defineProperty(v, "height", { value: h, configurable: true }); v.dispatchEvent(new Event("resize")); await wait(); };
      document.querySelector("dialog[open] input").focus(); await put(whole - 68); const d = document.querySelector("dialog[open]"); d.scrollTop = 1e6; await wait();
      const b = d.querySelector(".actions").getBoundingClientRect(), writing = below(); document.activeElement.blur(); await put(whole - 68); const not = below();
      delete v.height; v.dispatchEvent(new Event("resize")); await wait(); return { buttons: Math.round(b.bottom), seen: whole - 68, writing, not }`);
    say(strip.writing === "68px" && strip.buttons <= strip.seen + 1 && strip.not === "0px", "a keyboard that is only a strip does not cover the buttons", strip);
    await close();
    await hands.lying(false);
  });

  await part("screen", async () => {
    await go("/vm/100");
    await until("there is no screen", `const c = document.querySelector("canvas"); return c && parseFloat(c.style.width) > 50`, 30);
    await page(`document.querySelector(".console").scrollIntoView({ block: "center" })`);
    await sleep(500);
    await shot("screen");
    const at = (x, y) => page(`const r = document.querySelector("canvas").getBoundingClientRect(); return { x: r.left + r.width * ${x}, y: r.top + r.height * ${y} }`);
    const near = (p, x, y) => p && Math.abs(p[1] - 1024 * x) < 30 && Math.abs(p[2] - 768 * y) < 30;
    got.pointer.length = 0;
    await hands.tap(await at(.3, .3));
    await sleep(800);
    say(got.pointer.some((p) => p[0] === 1 && near(p, .3, .3)) && got.pointer.at(-1)?.[0] === 0, "a touch is a click where it was", got.pointer.slice(-6));
    got.pointer.length = 0;
    await hands.drag(await at(.3, .5), await at(.6, .5));
    await sleep(800);
    say(got.pointer.filter((p) => p[0] === 1).length > 2 && near(got.pointer.at(-1), .6, .5) && got.pointer.at(-1)[0] === 0, "it is dragged with one finger", got.pointer.slice(-4));
    if (hands.hold) {
      got.pointer.length = 0;
      await hands.hold(await at(.4, .4));
      await sleep(800);
      say(got.pointer.some((p) => p[0] === 4 && near(p, .4, .4)), "holding is the other button", got.pointer.slice(-6));
      await clean("the screen after holding");
      const wide = () => page(`return document.querySelector("canvas").getBoundingClientRect().width`);
      const was = await wide();
      await hands.pinch(await at(.5, .5), 30, 90);
      await sleep(800);
      const now = await wide();
      say(now > was * 1.4 && await page("return visualViewport.scale === 1"), "two fingers enlarge the screen, and not the page", [was, now, await page("return visualViewport.scale")]);
      await shot("screen-enlarged");
      await page(`[...document.querySelectorAll(".larger")].find((b) => b.textContent === "Whole")?.click()`);
      await press("Keyboard");
      await sleep(1500);
      if (kind === "ios") say(await hands.keyboard(), "the keyboard of the phone comes");
      const c = await page(`const r = (e) => { const b = e.getBoundingClientRect(); return [b.top, b.bottom].map(Math.round); }, v = visualViewport; return { seen: [v.offsetTop, v.offsetTop + v.height].map(Math.round), scale: v.scale, screen: r(document.querySelector(".screen")), keys: r(document.querySelector(".strip")), scrolled: scrollY }`);
      say(c.scale === 1 && within(c.screen, c.seen) && within(c.keys, c.seen), "with the keyboard open the screen and its keys are seen whole", c);
      await shot("screen-keyboard");
      got.keys.length = 0;
      await hands.type("ls\n");
      await press("Tab");
      await sleep(600);
      say(JSON.stringify(got.keys) === "[[38,1],[38,0],[31,1],[31,0],[28,1],[28,0],[15,1],[15,0]]", "what is typed reaches the machine", got.keys);
      if (kind === "ios") say(await hands.keyboard(), "a key of the strip does not close the keyboard");
      await clean("the screen with the keyboard");
      await press("Keyboard");
      await sleep(900);
    }
    await press("Keys");
    await until("the menu of keys does not open", `return !!document.querySelector(".menu")`);
    await clean("the menu of keys");
    await shot("screen-keys");
    got.keys.length = 0;
    await press("Alt+F4");
    await sleep(500);
    say(got.keys.length === 4, "a combination is sent", got.keys);
    const full = await page(`return { can: document.fullscreenEnabled === true, offered: document.querySelector(".full").checkVisibility() }`);
    say(full.can || !full.offered, "full screen is only offered where the browser has it", full);
    await press("More about the screen");
    await until("the menu of the screen does not open", `return !!document.querySelector(".menu")`);
    await clean("the menu of the screen");
    await shot("screen-more");
    await press("Text console");
    await until("the text console says nothing", `return /Last login/.test(document.querySelector(".term")?.textContent)`);
    await sleep(500);
    await press(".term .typing").catch(() => page(`document.querySelector(".typing").focus()`));
    await sleep(900);
    await clean("the text console");
    await shot("text-console");
    got.serial = "";
    if (!phone || await hands.keyboard?.() !== false) await hands.type("ls\n");
    await sleep(600);
    say(got.serial === "ls\r", "what is typed reaches the text console", got.serial);
    await page("document.activeElement.blur()");
    // In a window of its own.
    for (const [way, w] of ways) {
      await turned(w);
      await go("/screen/100");
      await until("there is no screen of its own", `return parseFloat(document.querySelector("canvas")?.style.width) > 50`, 30);
      await sleep(600);
      const c = await page(`const r = (e) => { const b = e.getBoundingClientRect(); return [b.top, b.bottom].map(Math.round); }; return { window: [0, innerHeight], screen: r(document.querySelector(".screen")), bar: r(document.querySelector(".console footer")) }`);
      say(within(c.screen, c.window) && within(c.bar, c.window) && c.screen[1] - c.screen[0] > 120, `in its own window it is seen whole, ${way}`, c);
      await clean(`its own window, ${way}`, [/NOT ONE TITLE/]);
      await shot(`own-${way}`);
      if (!phone) continue;
      await press("Keyboard");
      await sleep(1500);
      const k = await page(`const r = (e) => { const b = e.getBoundingClientRect(); return [b.top, b.bottom].map(Math.round); }, v = visualViewport; return { seen: [v.offsetTop, v.offsetTop + v.height].map(Math.round), scale: v.scale, screen: r(document.querySelector(".screen")), keys: r(document.querySelector(".strip")), bar: r(document.querySelector(".console footer")) }`);
      say(k.screen[1] - k.screen[0] > Math.min(40, (k.seen[1] - k.seen[0]) / 3), `in its own window, with the keyboard, something of the machine is seen, ${way}`, k);
      if (k.bar[1] === k.bar[0]) k.bar = k.keys;
      say(k.scale === 1 && [k.screen, k.keys, k.bar].every((x) => within(x, k.seen)), `in its own window, with the keyboard, all is above it, ${way}`, k);
      await shot(`own-${way}-keyboard`);
      await page(`[...document.querySelectorAll(".touch")].find((b) => b.textContent.includes("Keyboard")).click()`);
      await sleep(900);
    }
    await turned(ways[0][1]);
  });

  if (hands.larger) await part("larger letters", async () => {
    const letters = () => page(`return parseFloat(getComputedStyle(document.querySelector("main p, main td, main dt")).fontSize) * visualViewport.scale`);
    await go("/");
    const was = await letters();
    const told = async (when) => kind === "ios" && console.log(`     ${when}: ${JSON.stringify(await page(`const e = document.createElement("span"); document.body.append(e); const out = {}; for (const f of ["-apple-system-body"]) { e.style.font = ""; e.style.font = f; out[f] = [e.style.font, getComputedStyle(e).fontSize]; } e.remove(); return { ...out, meta: document.querySelector("meta[name=viewport]").content, wide: innerWidth, scale: visualViewport.scale }`))}`);
    await told("before");
    await hands.larger(true);
    await told("at once");
    await page("location.reload()").catch(() => {});
    await sleep(2500);
    await until("the page does not open", `return !!document.querySelector("main h1")`, 30);
    await told("loaded again");
    if (hands.afresh) { await hands.afresh(URL_); await page(`await fetch("/api/login", { method: "POST", body: '{"password":"let me in"}' }); location.reload()`).catch(() => {}); await sleep(2500); await until("the page does not open", `return !!document.querySelector("main h1")`, 30); await told("in a browser begun again"); }
    const now = await letters();
    say(now > was * 1.3, "larger letters of the system or of the browser are larger in the page", [was, now]);
    for (const [name, path] of Object.entries(PAGES)) { await go(path); await clean(`${name}, with larger letters`); await shot(`${name}-larger`); }
    await go("/");
    await press("New machine");
    await sleep(700);
    await clean("the dialog machine, with larger letters");
    await shot("dialog-machine-larger");
    await close();
    await hands.larger(false);
    await page("location.reload()").catch(() => {});
    await sleep(2500);
  });

  if (hands.tab) await part("only the keyboard", async () => {
    await hands.window(1280, 860);
    await go("/vm/100");
    await page(`document.querySelector(".skip").focus()`);
    const been = [];
    for (let i = 0; i < 45; i++) {
      been.push(await page(`const e = document.activeElement, r = e.getBoundingClientRect(), s = getComputedStyle(e); return { on: (e.getAttribute("aria-label") ?? e.innerText ?? e.name ?? e.tagName).trim().replace(/\\s+/g, " ").slice(0, 40), tag: e.tagName, x: Math.round(r.x), y: Math.round(r.y), ring: s.outlineStyle !== "none" || s.boxShadow !== "none", canvas: e.tagName === "CANVAS" }`));
      if (been.at(-1).canvas) await page(`const all = [...document.querySelectorAll("footer button:not(:disabled)")].filter((b) => b.checkVisibility()); document.querySelector("canvas").blur(); all[0].focus()`); else await hands.tab();
    }
    writeFileSync(`${folder}/focus.txt`, been.map((b) => `${b.tag} "${b.on}" ${b.x},${b.y}${b.ring ? "" : " NO RING"}`).join("\n"));
    const names = new Set(been.map((b) => b.on));
    say(names.size > 25, "the focus goes from one thing to the next", [...names]);
    say(been.every((b) => b.ring || b.tag === "BODY" || b.canvas), "it is always seen where it is", been.filter((b) => !b.ring));
  });

  await part("what is heard", async () => {
    await page(`const { fail } = await import("/lib.js"); fail(new Error("There is no room for it"))`);
    say(await page(`return document.querySelector("#alerts").getAttribute("role") === "alert" && !!document.querySelector("#alerts .alert")`), "a failure is said at once");
    HEARD.push(["failure", await hands.heard()]);
    writeFileSync(`${folder}/heard.txt`, HEARD.map(([n, all]) => `==== ${n}\n${all.map((e) => `${e.type} "${e.name}"${e.value ? ` = ${e.value}` : ""}${e.traits ? ` (${e.traits})` : ""}`).join("\n")}`).join("\n\n"));
    const PRESSED = /^(button|link|textfield|securetextfield|textbox|combobox|checkbox|switch|menuitem|popupbutton)$/i;
    for (const [n, all] of HEARD) { say(all.length > 3, `${n}: the browser gives something to a screen reader`, all.length); const mute = all.filter((e) => PRESSED.test(e.type) && !e.name && !e.value); say(!mute.length, `${n}: all that can be pressed has a name there`, `${mute.length}: ${mute.slice(0, 5).map((e) => e.type).join(", ")}`); }
  });
  say(!unanswered.size, "the made-up node answers all that the page asks", [...unanswered]);
} catch (e) { say(false, "the trial was not finished", e.stack); await shot("stopped"); }
await hands.end().catch(() => {});
console.log(`${good} good, ${bad} bad`);
process.exit(bad ? 1 : 0);
