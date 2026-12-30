// The Android of New machine, made and used in the page with a real browser: android_used.py runs it. URL, PASSWORD, SHAPE, VM, APKS, LANGUAGE and SHOTS.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync } from "node:fs";
import { basename, resolve } from "node:path";
import { say, sleep, trial } from "./page.mjs";

const { URL: url, PASSWORD, SHAPE, VM, LANGUAGE } = process.env, [part] = process.argv.slice(2), apks = JSON.parse(process.env.APKS ?? "[]");
// The one with the shape of a phone is used from a phone.
const phone = SHAPE === "phone" && part === "use";

const CANVAS = `document.querySelector(".screen canvas")`;
const whereIs = (p) => p.js(`const r = ${CANVAS}.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]`);

/** What every person sees first: the way from New machine to its screen. */
async function create(p) {
  await p.send("Emulation.setTimezoneOverride", { timezoneId: "Europe/Madrid" });
  await p.send("Emulation.setUserAgentOverride", { userAgent: await p.js("return navigator.userAgent"), acceptLanguage: LANGUAGE });
  await p.signIn(PASSWORD);
  await p.press("New machine");
  await p.write("Install from", "Android (LineageOS)");
  await p.write("Screen", { phone: "Phone", tablet: "Tablet", computer: "Computer" }[SHAPE]);
  await p.see("LineageOS for virtual machines");
  if (process.env.ARM) await p.press("Also run applications for ARM");
  await p.shot(`${SHAPE}-page-new.png`);
  await p.press("Create and start");
  await sleep(4000);
  await p.shot(`${SHAPE}-page-making.png`);
  await p.closed(1500);
  await p.until("its page is not open", `return /\\/vm\\/\\d+/.test(location.hash)`, 60);
  await sleep(3000);
  await p.shot(`${SHAPE}-page-starting.png`);
}

async function use(p) {
  await p.clipboard();
  await p.signIn(PASSWORD);
  await p.go(`/#/vm/${VM}`);
  await p.until("there is no screen", `return !!${CANVAS}?.width`, 60);
  await p.until("the buttons of a phone are not there", `return !!button("Recent applications")`, 90);
  await sleep(1500);
  await p.js(`${CANVAS}.scrollIntoView({ block: "center" })`);
  await p.shot(`${SHAPE}-page-screen.png`);
  const r = await whereIs(p), at = (x, y) => [r[0] + x * r[2], r[1] + y * r[3]];
  p.check("it has the shape that was asked", SHAPE === "phone" ? r[3] > r[2] : r[2] > r[3], r.join());
  const swipe = async (a, b, ms = 200) => {
    const n = Math.max(3, Math.round(ms / 16)), way = (i) => at(a[0] + ((b[0] - a[0]) * i) / n, a[1] + ((b[1] - a[1]) * i) / n), mouse = (type, [x, y]) => p.send("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1 });
    if (phone) await p.touch("touchStart", [way(0)]); else await mouse("mousePressed", way(0));
    for (let i = 1; i <= n; i++) { if (phone) await p.touch("touchMove", [way(i)]); else await mouse("mouseMoved", way(i)); await sleep(12); }
    if (phone) await p.touch("touchEnd", []); else await mouse("mouseReleased", way(n));
  };
  await p.press("Home");
  await sleep(1500);
  await swipe([0.5, 0.78], [0.5, 0.2]);
  await sleep(2000);
  await p.shot(`${SHAPE}-page-applications.png`);
  await p.press("Recent applications");
  await sleep(2000);
  await p.shot(`${SHAPE}-page-recent.png`);
  await p.press("Home");
  await sleep(1500);

  for (const f of apks) {
    await p.send("Runtime.evaluate", { expression: "0" });
    const { result } = await p.send("Runtime.evaluate", { expression: `[...document.querySelectorAll(".view input[type=file], .console input[type=file], input[type=file]")].at(-1)` });
    if (!result.objectId) throw new Error("Nothing takes a file for the machine");
    const began = Date.now();
    await p.send("DOM.setFileInputFiles", { objectId: result.objectId, files: [f] });
    await p.see("is installed", 120);
    say(`${basename(f)} installed ${((Date.now() - began) / 1000).toFixed(1)} s after it was dropped`);
    await p.shot(`${SHAPE}-page-installed.png`);
  }

  // Its search takes what is written.
  await swipe([0.5, 0.78], [0.5, 0.2]);
  await sleep(1500);
  await p.tap(...at(0.5, SHAPE === "phone" ? 0.09 : 0.12));
  await sleep(1500);
  if (phone) {
    await p.js(`document.querySelector("textarea.hide, .screen textarea, textarea")?.focus()`);
    await p.send("Input.insertText", { text: "ñandú €" });
  } else {
    await p.send("Input.dispatchKeyEvent", { type: "keyDown", key: "ñ", code: "Semicolon", text: "ñ" });
    await p.send("Input.dispatchKeyEvent", { type: "keyUp", key: "ñ", code: "Semicolon" });
    await p.type("andu");
    await p.send("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "Dead", code: "Quote" });
    await p.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Dead", code: "Quote" });
    await p.type("a");
  }
  await sleep(2000);
  await p.shot(`${SHAPE}-page-written.png`);
  await p.press("Home");
  await sleep(1000);

  await p.press("Turn the screen");
  await sleep(5000);
  await p.js(`${CANVAS}.scrollIntoView({ block: "center" })`);
  const t = await whereIs(p);
  p.check("it is seen turned", SHAPE === "phone" ? t[2] > t[3] : t[3] > t[2], t.join());
  await p.shot(`${SHAPE}-page-turned.png`);
  // A finger lands where it is put also like this: down from the top edge, its settings come.
  const from = [t[0] + t[2] * 0.8, t[1] + 3], to = [from[0], t[1] + t[3] * 0.6];
  if (phone) { await p.touch("touchStart", [from]); for (let i = 1; i <= 12; i++) { await p.touch("touchMove", [[from[0], from[1] + ((to[1] - from[1]) * i) / 12]]); await sleep(16); } await p.touch("touchEnd", []); } else {
    await p.send("Input.dispatchMouseEvent", { type: "mousePressed", x: from[0], y: from[1], button: "left", buttons: 1, clickCount: 1 });
    for (let i = 1; i <= 12; i++) { await p.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: from[0], y: from[1] + ((to[1] - from[1]) * i) / 12, button: "left", buttons: 1 }); await sleep(16); }
    await p.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: to[0], y: to[1], button: "left", clickCount: 1 });
  }
  await sleep(2000);
  await p.shot(`${SHAPE}-page-turned-shade.png`);
  await p.press("Home");
  for (let i = 0; i < 3; i++) { await p.press("Turn the screen"); await sleep(2500); }
  const back = await whereIs(p);
  p.check("and upright again", SHAPE === "phone" ? back[3] > back[2] : back[2] > back[3], back.join());
  await p.shot(`${SHAPE}-page-upright.png`);
  // Before signing in it asks who it is, and that is refused.
  const wrong = p.errors.filter((e) => !(/401/.test(e) && /\/api\/me/.test(e)));
  p.check("the page has no errors", !wrong.length, wrong.join(" "));
}

// ---- From a computer ----

// Each picture once it is drawn whole: one has many parts, and each of them is drawn by itself.
const DRAWN = `self.said ??= (() => { const was = self.postMessage; self.postMessage = function (m, ...a) { if (m?.t === "drawn") self.drawn.push(performance.now()); return was.call(self, m, ...a); }; return true; })(); self.drawn = [];`;

async function sit(p) {
  await p.clipboard();
  await p.signIn(PASSWORD);
  await p.js(`const get = Storage.prototype.getItem; Storage.prototype.getItem = function (k) { return k.startsWith("screen.layout") ? "es" : get.call(this, k); };`);
  await p.go(`/#/vm/${VM}`);
  await p.until("there is no screen", `return !!${CANVAS}?.width`, 60);
  await p.until("the buttons of a phone are not there", `return !!button("Recent applications") && !button("Recent applications").disabled`, 90);
  await sleep(1500);
  await p.js(`${CANVAS}.scrollIntoView({ block: "center" })`);
  await sleep(500);
}
const hands = (p, r) => {
  const at = ([x, y]) => [r[0] + x * r[2], r[1] + y * r[3]], mouse = (type, a, more = {}) => { const [x, y] = at(a); return p.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1, ...more }); };
  return {
    at, mouse,
    async drag(a, b, ms) {
      const began = Date.now();
      await mouse("mouseMoved", a, { button: "none" });
      await mouse("mousePressed", a, { buttons: 1 });
      for (let t; (t = (Date.now() - began) / ms) < 1; await sleep(8)) await mouse("mouseMoved", [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], { buttons: 1 });
      await mouse("mouseReleased", b);
    },
    wheel: (a, x, y) => mouse("mouseWheel", a, { deltaX: x, deltaY: y, button: "none", clickCount: 0 }),
    async key(key, code = key, { ctrl, alt, shift, text } = {}) {
      const modifiers = (alt ? 1 : 0) | (ctrl ? 2 : 0) | (shift ? 8 : 0), windowsVirtualKeyCode = { Enter: 13, Tab: 9, Escape: 27, ArrowLeft: 37, ArrowRight: 39, ArrowUp: 38, ArrowDown: 40, Backspace: 8, Dead: 222, Home: 36, End: 35 }[key] ?? (/^[a-z]$/i.test(key) ? key.toUpperCase().charCodeAt(0) : 0);
      const held = [[ctrl, "Control", "ControlLeft", 17, 2], [alt, "Alt", "AltLeft", 18, 1]].filter((h) => h[0]);
      for (const [, k, c, v, m] of held) await p.send("Input.dispatchKeyEvent", { type: "rawKeyDown", key: k, code: c, windowsVirtualKeyCode: v, modifiers: m });
      await p.send("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", key, code, text, modifiers, windowsVirtualKeyCode, ...(ctrl && key === "v" ? { commands: ["paste"] } : {}) });
      await p.send("Input.dispatchKeyEvent", { type: "keyUp", key, code, modifiers, windowsVirtualKeyCode });
      for (const [, k, c, v] of held) await p.send("Input.dispatchKeyEvent", { type: "keyUp", key: k, code: c, windowsVirtualKeyCode: v });
      await sleep(60);
    },
  };
};

const cpu = (what) => readdirSync("/proc").filter((d) => /^\d+$/.test(d)).reduce((n, d) => {
  try { if (!readFileSync(`/proc/${d}/cmdline`, "utf8").includes(what)) return n; const f = readFileSync(`/proc/${d}/stat`, "utf8").split(") ").at(-1).split(" "); return n + (Number(f[11]) + Number(f[12])) / 100; } catch { return n; }
}, 0);

/** Pictures that the browser draws while something moves: WHAT says its name and WAY how it is moved. */
async function measure(p) {
  await sit(p);
  for (const full of [false, true]) {
    if (full) {
      await p.send("Emulation.setDeviceMetricsOverride", { width: 1920, height: 1080, deviceScaleFactor: 1, mobile: false });
      await sleep(500);
      await p.press("Full screen");
      await sleep(2500);
      if (!(await p.js("return !!document.fullscreenElement"))) say("It is not in full screen");
    }
    const r = await whereIs(p), my = hands(p, r), wide = SHAPE !== "phone", x = process.env.WAY === "applications" || !wide ? 0.5 : 0.15, seconds = 8;
    await p.worker(DRAWN);
    const began = Date.now(), before = [cpu("chrom"), cpu("qemu-system")];
    for (let i = 0; Date.now() - began < seconds * 1000; i++) {
      if (process.env.WAY === "still") await sleep(200);
      else if (process.env.WAY === "wheel") { await my.wheel([x, 0.5], 0, Math.floor(i / (SHAPE === "computer" ? 4 : 8)) % 2 ? -100 : 100); await sleep(50); }
      else await my.drag([x, i % 2 ? 0.35 : 0.8], [x, i % 2 ? 0.8 : 0.35], 600);
    }
    const took = (Date.now() - began) / 1000, used = [cpu("chrom") - before[0], cpu("qemu-system") - before[1]].map((v) => (v / took).toFixed(2));
    const [n, worst] = await p.worker(`(() => { const t = self.drawn, g = t.slice(1).map((x, i) => x - t[i]).sort((a, b) => a - b); return [t.length, g[Math.floor(g.length * 0.95)] ?? 0]; })()`);
    say(`FPS in the browser, ${SHAPE}, ${process.env.WHAT}, ${full ? "full screen" : `${Math.round(r[2])}x${Math.round(r[3])}`}: ${(n / took).toFixed(1)} pictures per second, the worst wait of 95 in 100 ${Math.round(worst)} ms, processors: browser ${used[0]}, machine ${used[1]}`);
    await p.shot(`${SHAPE}-pc-${process.env.WHAT.replaceAll(" ", "-")}${full ? "-full" : ""}.png`);
  }
}

/** With a mouse and a keyboard. What is written is read back by copying it. */
async function computer(p) {
  await sit(p);
  const my = hands(p, await whereIs(p)), wide = SHAPE !== "phone";
  await p.js(`window.small = () => { const c = new OffscreenCanvas(320, 180), x = c.getContext("2d"); x.drawImage(${CANVAS}, 0, 0, 320, 180); return x.getImageData(0, 12, 320, 150).data; };
    window.far = (a, b) => { let n = 0; for (let i = 0; i < a.length; i++) n += Math.abs(a[i] - b[i]); return n / a.length; };`);
  const keep = (as) => p.js(`window.${as} = small()`), far = (from) => p.js(`return far(small(), window.${from})`);
  const n = async (name) => p.shot(`${SHAPE}-pc-${name}.png`);
  const changes = async (what, act, from, { back = false, least = 1.5, ms = 1800 } = {}) => { if (!back) await keep("before"); await act(); await sleep(ms); const d = await far(back ? from : "before"); p.check(what, back ? d < 1.5 : d > least, `changed ${d.toFixed(2)}`); };
  const drawer = async () => { await my.drag([0.5, 0.78], [0.5, 0.2], 200); await sleep(1800); };
  const drawn = `document.querySelector(".screen")`;
  p.check("the pointer is seen", (await p.js(`return getComputedStyle(${CANVAS}).cursor`)) === "default");

  await my.key("h", "KeyH", { alt: true });
  await sleep(2000);
  await keep("home");
  await changes("its applications come with the mouse", drawer);
  await n("applications");
  await changes("Escape goes back", () => my.key("Escape"), "home", { back: true });
  await drawer();
  await changes("the right button goes back", async () => { await my.mouse("mousePressed", [0.5, 0.6], { button: "right", buttons: 2 }); await my.mouse("mouseReleased", [0.5, 0.6], { button: "right" }); }, "home", { back: true });
  await keep("before");
  let asked = 0;
  while (asked++ < 3) { await my.key("s", "KeyS", { alt: true }); await sleep(1800); say(`Alt+S, ${asked}: changed ${(await far("before")).toFixed(2)}`); if (await far("before") > 1.5) break; }
  p.check("Alt+S has the recent ones", asked === 1, `after ${asked}`);
  await n("recent");
  await changes("the wheel goes sideways", async () => { for (let i = 0; i < 3; i++) { await my.wheel([0.5, 0.45], -200, 0); await sleep(80); } }, "", { least: 0.5 });
  await n("recent-sideways");
  await changes("Alt+H goes home", () => my.key("h", "KeyH", { alt: true }), "home", { back: true });

  // Held, an application shows what can be done with it.
  await drawer();
  const icon = wide ? [0.338, SHAPE === "computer" ? 0.215 : 0.28] : [0.2, 0.25];
  await changes("held, there is more", async () => { await my.mouse("mousePressed", icon, { buttons: 1 }); await sleep(900); await my.mouse("mouseReleased", icon); }, "", { least: 0.5 });
  await n("held");
  await my.key("h", "KeyH", { alt: true });
  await sleep(1500);

  // Text: written, moved in, chosen, copied and pasted.
  const mine = () => p.js("return navigator.clipboard.readText()"), theirs = (t) => p.js(`await navigator.clipboard.writeText(${JSON.stringify(t)})`);
  const copy = async () => { await theirs("nothing"); await my.key("a", "KeyA", { ctrl: true }); await my.key("c", "KeyC", { ctrl: true }); await sleep(1500); return mine(); };
  await drawer();
  const search = [0.5, SHAPE === "computer" ? 0.078 : wide ? 0.115 : 0.09];
  await my.mouse("mousePressed", search, { buttons: 1 }); await my.mouse("mouseReleased", search);
  await sleep(1500);
  const write = async (text) => { for (const c of text) await my.key(c, /^[a-z]$/i.test(c) ? `Key${c.toUpperCase()}` : c === " " ? "Space" : "Semicolon", { text: c }); };
  await write("ñandu");
  await my.key("Dead", "Quote");
  await write("a €");
  await sleep(800);
  await n("written");
  let got = await copy();
  p.check("ñ, a dead key and €, and Ctrl+C to here", got === "ñanduá €", JSON.stringify(got));
  say("what was written came back as", JSON.stringify(got));
  await my.key("a", "KeyA", { ctrl: true });
  await write("abc");
  await my.key("ArrowLeft"); await my.key("ArrowLeft");
  await write("x");
  await my.key("Backspace"); await write("y");
  got = await copy();
  p.check("arrows and Backspace", got === "aybc", JSON.stringify(got));
  const text = "Güell çà 日本 (del PC)";
  await theirs(text);
  await p.js(`dispatchEvent(new Event("blur"))`);
  await my.key("a", "KeyA", { ctrl: true });
  await my.key("v", "KeyV", { ctrl: true });
  await sleep(1500);
  await n("pasted");
  got = await copy();
  p.check("Ctrl+V from here", got === text, JSON.stringify(got));
  // A word chosen with the mouse held.
  await my.key("a", "KeyA", { ctrl: true });
  await write("alfa");
  await sleep(500);
  const word = [wide ? 0.222 : 0.2, search[1]];
  const chosen = async (what, act) => {
    await theirs("nothing");
    await my.key("End");
    await sleep(700);
    await act();
    await sleep(700);
    await n(`chosen-${what}`);
    await my.key("c", "KeyC", { ctrl: true });
    await sleep(1500);
    got = await mine();
    p.check(`a word chosen with the mouse, ${what}`, got === "alfa", JSON.stringify(got));
  };
  await chosen("pressed-twice", async () => { for (let i = 0; i < 2; i++) { await my.mouse("mousePressed", word, { buttons: 1 }); await sleep(30); await my.mouse("mouseReleased", word); await sleep(60); } });
  await chosen("held", async () => { await my.mouse("mousePressed", word, { buttons: 1 }); await sleep(1300); await my.mouse("mouseReleased", word); });

  const waits = await waiting(p);
  await my.key("a", "KeyA", { ctrl: true });
  await waits("a key", (i) => write(i % 2 ? "x" : "a"));
  await my.key("h", "KeyH", { alt: true });
  await sleep(1500);

  // Enter opens the first that is found, and Tab goes from one thing to the next.
  await drawer();
  await my.mouse("mousePressed", search, { buttons: 1 }); await my.mouse("mouseReleased", search);
  await sleep(1200);
  await write("calc");
  await sleep(1500);
  await keep("before");
  let times = 0;
  // Its launcher may take the first one to go down to what it found.
  while (times++ < 2) { await my.key("Enter"); await sleep(3500); if (await far("before") > 3) break; }
  p.check("Enter opens what was found", await far("before") > 3, `changed ${(await far("before")).toFixed(2)}`);
  say(`Enter was pressed ${times} times`);
  await n("entered");
  await changes("Tab goes to the next", async () => { await my.key("Tab"); await my.key("Tab"); }, "", { least: 0.02 });
  await n("tab");
  await my.key("h", "KeyH", { alt: true });
  await sleep(1000);

  // A file that falls on it, as from the desktop, and the same one back.
  for (const f of apks) {
    await p.js(`window.told = []; window.telling ??= new MutationObserver(() => { for (const e of document.querySelectorAll(".view span.grow, #alerts [data-text]")) { const t = clean(e.innerText); if (t && t !== told.at(-1)) told.push(t); } }); telling.observe(document.body, { subtree: true, childList: true, characterData: true });
      window.falls = []; if (!window.fallen) { window.fallen = true; for (const t of ["dragenter", "dragover", "dragleave", "drop"]) addEventListener(t, (e) => falls.push([t, e.dataTransfer.types.join(), e.dataTransfer.files.length, e.target.tagName].join(" ")), true); }`);
    const [x, y] = my.at([0.5, 0.5]), data = { items: [], files: [resolve(f)], dragOperationsMask: 1 }, began = Date.now(), app = f.endsWith(".apk");
    // A hand that comes with a file does not stop at once.
    for (const type of ["dragEnter", "dragOver", "dragOver", "dragOver", "drop"]) { await p.send("Input.dispatchDragEvent", { type, x, y, data }); await sleep(100); }
    await sleep(700);
    const falls = await p.js("return falls");
    if (!p.check(`${basename(f)} falls on it from outside`, falls.some((x) => x.startsWith("drop")), falls.join(" | "))) {
      // The browser of this trial does not let it go: the same events with the same file, made by the page.
      await p.js(`const i = document.createElement("input"); i.type = "file"; i.id = "falls"; i.hidden = true; document.body.append(i);`);
      const { result } = await p.send("Runtime.evaluate", { expression: `document.getElementById("falls")` });
      await p.send("DOM.setFileInputFiles", { objectId: result.objectId, files: [resolve(f)] });
      await p.js(`const i = document.getElementById("falls"), d = new DataTransfer(); d.items.add(i.files[0]); for (const t of ["dragenter", "dragover", "drop"]) ${CANVAS}.dispatchEvent(new DragEvent(t, { bubbles: true, cancelable: true, dataTransfer: d })); i.remove();`);
    }
    // All that the page says of it, because it does not say it for long.
    const told = async () => (await p.js("return window.told ?? []")).join(" | ");
    try { await p.until("nothing says that the file is there", `return (window.told ?? []).some((t) => t.includes(${JSON.stringify(app ? "is installed" : "is in its downloads")}))`, 120); } catch (e) { throw new Error(`${e.message}. It said: ${await told()}`); }
    say(`${basename(f)} ${app ? "installed" : "inside"} ${((Date.now() - began) / 1000).toFixed(1)} s after it was dropped`);
    if (app) continue;
    const to = resolve("taken");
    mkdirSync(to, { recursive: true });
    await p.send("Browser.setDownloadBehavior", { behavior: "allow", downloadPath: to });
    await sleep(4500);
    await p.press("More about the screen");
    await p.press("Take a file out");
    await p.see("These are in the downloads of the machine");
    await p.write("File", basename(f));
    await n("take-out");
    const left = Date.now(), sum = (at) => createHash("sha256").update(readFileSync(at)).digest("hex");
    await p.press("Take it out");
    try { await p.until("the file did not come", () => existsSync(`${to}/${basename(f)}`) && sum(`${to}/${basename(f)}`) === sum(f), 90); } catch (e) {
      const said = await Promise.race([p.js(`return [document.querySelector(".view")?.innerText.slice(0, 600), ...(window.told ?? []).slice(-6)].join(" | ")`), sleep(5000).then(() => "the page does not answer")]);
      throw new Error(`${e.message}. It said: ${said.replace(/\s+/g, " ")}. There is: ${readdirSync(to).join()}`);
    }
    p.check("the file that comes back is the same", true);
    say(`${basename(f)} out ${((Date.now() - left) / 1000).toFixed(1)} s after it was asked for`);
    await p.closed(10);
  }
  const wrong = p.errors.filter((e) => !(/401/.test(e) && /\/api\/me/.test(e)));
  p.check("the page has no errors", !wrong.length, wrong.join(" "));
}

/** From a key or a click until the first picture that comes after it is drawn. */
async function waiting(p) {
  await p.js(`window.late = []; let since = 0;
    for (const t of ["keydown", "pointerdown"]) addEventListener(t, () => { since = performance.now(); }, true);
    addEventListener("drawn", () => { if (since) { late.push(performance.now() - since); since = 0; } }, true);`);
  return async (what, act, times = 12) => {
    await p.js("late.length = 0");
    for (let i = 0; i < times; i++) { await act(i); await sleep(1100); }
    const l = (await p.js("return late")).sort((a, b) => a - b);
    say(`LATE in the browser, ${SHAPE}, from ${what} until it is drawn: ${l.length} of ${times} times, half in ${Math.round(l[l.length >> 1])} ms, the worst ${Math.round(l.at(-1))} ms`);
  };
}

/** Of a list that is open: it goes with the wheel, up and down. */
async function wheel(p) {
  await sit(p);
  const my = hands(p, await whereIs(p)), at = [SHAPE === "phone" ? 0.5 : 0.15, 0.6];
  const look = () => p.js(`const c = new OffscreenCanvas(64, 36), x = c.getContext("2d"); x.drawImage(${CANVAS}, 0, 0, 64, 36); return [...x.getImageData(0, 6, 14, 28).data]`);
  const far = (a, b) => a.reduce((s, v, i) => s + Math.abs(v - b[i]), 0) / a.length;
  const roll = async (y) => { for (let i = 0; i < 6; i++) { await my.wheel(at, 0, y); await sleep(60); } await sleep(1500); return look(); };
  await roll(-300);
  const top = await look(), down = await roll(100), up = await roll(-300);
  p.check("the wheel goes down", far(top, down) > 1, far(top, down).toFixed(2));
  p.check("and up again", far(top, up) < 1, far(top, up).toFixed(2));
  if (SHAPE === "phone") return;
  // Each one opens beside the list what it has.
  const waits = await waiting(p);
  await waits("a click", async (i) => { const at = [0.15, i % 2 ? 0.45 : 0.65]; await my.mouse("mousePressed", at, { buttons: 1 }); await sleep(50); await my.mouse("mouseReleased", at); });
}

/** Of a list that is open and at its top: thrown down it stays there, and thrown up it goes, also when the page is busy meanwhile. */
async function throws(p) {
  await sit(p);
  const my = hands(p, await whereIs(p)), high = [0.15, 0.3], low = [0.15, 0.85];
  const look = () => p.js(`const c = new OffscreenCanvas(64, 72), x = c.getContext("2d"); x.drawImage(${CANVAS}, 0, 0, 64, 72); return [...x.getImageData(1, 13, 20, 50).data]`);
  const far = (a, b) => a.reduce((s, v, i) => s + Math.abs(v - b[i]), 0) / a.length;
  const raise = async () => { for (let i = 0; i < 12; i++) { await my.wheel([0.15, 0.6], 0, -300); await sleep(60); } await sleep(1500); };
  await raise();
  const top = await look();
  // The browser goes on hearing the mouse while the page does something else: it is told all of it at once later.
  const thrown = async (a, b, busy) => {
    if (busy) p.js(`setTimeout(() => { const t = performance.now(); while (performance.now() - t < ${busy}); }, 5)`);
    await sleep(busy ? 30 : 0);
    const began = Date.now(), all = [my.mouse("mousePressed", a, { buttons: 1 })];
    let last = began, stuck = 0, moves = 0;
    for (let t; (t = (Date.now() - began) / 200) < 1; await sleep(8), moves++, stuck = Math.max(stuck, Date.now() - last), last = Date.now()) all.push(my.mouse("mouseMoved", [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], { buttons: 1 }));
    all.push(my.mouse("mouseReleased", b));
    await Promise.all(all);
    await sleep(1500);
    const off = far(top, await look());
    // A hand that stopped by itself in the middle does not throw: that says nothing of the page.
    return { stays: off < 1, off, stuck, moves, good: stuck < 45 };
  };
  for (const busy of [0, 60, 120, 300]) {
    let wrong = 0, bad = 0;
    const times = 15, told = (way, i, r) => say(`thrown ${way}, ${i}, busy for ${busy} ms: the list is ${r.off.toFixed(1)} from its top, with ${r.moves} moves and ${r.stuck} ms at most between two`);
    for (let i = 0; i < times;) {
      const down = await thrown(high, low, busy);
      if (!down.stays) await raise();
      const up = await thrown(low, high, busy);
      await raise();
      if (!down.good || !up.good) { p.check("the hand of the trial can throw", ++bad < 15, `it stopped by itself ${bad} times`); if (bad < 15) continue; break; }
      if (!down.stays) { wrong++; told("down", i, down); }
      if (up.stays) { wrong++; told("up", i, up); }
      i++;
    }
    p.check(`thrown with the page busy for ${busy} ms`, !wrong, `${wrong} of ${2 * times} went the wrong way`);
    say(`RESULT in the page, busy for ${busy} ms: ${wrong} of ${2 * times} the wrong way`);
  }
}

await trial(`${part}, ${SHAPE}`, {
  url, phone, size: [1280, 1000],
  // Without a graphics card, the browser would draw as one that it imitates, and that takes more than all the rest.
  more: ["--disable-gpu"],
}, { create, use, measure, computer, wheel, throws }[part]);
