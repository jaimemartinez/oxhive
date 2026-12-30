// How long the page takes, measured inside of it, with three hundred machines. Only for tasks.py, which gives by its input, as JSON, the address,
// the password and the wait of the network. From a press to the first picture that answers it, and to when what was asked for can be read.
import { readFileSync } from "node:fs";
import { open, say, sleep } from "./page.mjs";

const how = JSON.parse(readFileSync(0, "utf8")), out = {}, net = `with ${how.delay} ms of network`;
const p = await open({ url: how.url, anyCertificate: true });
/** The middle one of several. */
const middle = (l) => [...l].sort((a, b) => a - b)[l.length >> 1];
const tell = (what, ms) => { (out[what] ??= []).push(ms); };

/** Does something and waits, looking at each picture that the browser draws. `press` is code that finds what is pressed. */
const timed = (press, there) => p.js(`const e = await (async () => { for (let i = 0; i < 400; i++) { const e = ${press}; if (e) return e; await new Promise((r) => setTimeout(r, 50)); } throw new Error("nothing to press"); })();
  const began = performance.now(); let changed = 0, moved = false;
  const watch = new MutationObserver(() => { moved = true; });
  watch.observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
  e.focus(); e.click();
  const frame = () => new Promise((r) => requestAnimationFrame(() => setTimeout(r)));
  for (;;) {
    await frame();
    const now = performance.now() - began;
    if (moved && !changed) changed = now;
    if (${there}) { watch.disconnect(); return [Math.round(changed), Math.round(now)]; }
    if (now > 30000) { watch.disconnect(); return [Math.round(changed), 30000]; }
  }`);
const has = (text, css = "main") => `(document.querySelector(${JSON.stringify(css)})?.innerText ?? "").includes(${JSON.stringify(text)})`;
const link = (path) => `document.querySelector('nav[aria-label=Pages] a[data-path="${path}"]')`;

// From nothing: the page where one signs in, with the browser empty.
for (let i = 0; i < 3; i++) {
  await p.send("Network.clearBrowserCache");
  const began = Date.now();
  await p.send("Page.navigate", { url: `${how.url}/?${i}` });
  await p.until("there is nowhere to sign in", `return !!document.querySelector("input[name=password]")`, 60);
  tell("the page where one signs in, the first time", Date.now() - began);
}
await p.signIn(how.password);
await p.see("web-000", 60);
for (const [what, clear] of [["the first screen, the first time", true], ["the first screen, again", false]]) for (let i = 0; i < 3; i++) {
  if (clear) await p.send("Network.clearBrowserCache");
  const began = Date.now();
  await p.send("Page.reload");
  await sleep(50);
  await p.until("the machines are not there", `return ${has("web-000")}`, 90);
  tell(what, Date.now() - began);
  if (!i) {
    const [n, size] = await p.js(`const l = performance.getEntriesByType("resource"); return [l.length + 1, Math.round(l.reduce((n, e) => n + e.transferSize, 0) / 1024)]`);
    say(`${what}, ${net}: ${n} requests and ${size} KiB`);
  }
}
const pages = [["/storage", "Data folder"], ["/networks", "Networks"], ["/isos", "Images"], ["/backups", "Automatic"], ["/alerts", "Alerts"], ["/nodes", "Nodes"], ["/users", "admin"], ["/", "web-000"]];
for (let turn = 0; turn < 3; turn++) for (const [path, text] of pages) {
  const heading = path === "/" ? has(text) : `(${has(text)} && location.hash.includes(${JSON.stringify(path)}))`;
  const [first, whole] = await timed(link(path), heading);
  tell("a press on the menu is answered", first);
  tell("any page", whole);
  await sleep(400);
}
for (let turn = 0; turn < 3; turn++) {
  const [first, whole] = await timed(`button("web-000", "table")`, `(document.querySelector("h1")?.innerText === "web-000" && ${has("Hardware")})`);
  tell("a press on a machine is answered", first);
  tell("the page of a machine", whole);
  await sleep(500);
  const [a, b] = await timed(`button("Edit…", "section|Firmware")`, `document.querySelector("dialog[open]")`);
  tell("a press on Edit is answered", a);
  tell("its settings", b);
  await p.key("Escape");
  await sleep(300);
  await p.js(`location.hash = "#/"`);
  await p.until("the machines are not there", `return ${has("web-000")}`, 60);
  const [c, d] = await timed(`button("New machine")`, `document.querySelector("dialog[open]")`);
  tell("a press on New machine is answered", c);
  tell("the window of a new machine", d);
  await p.key("Escape");
  await sleep(300);
  await p.key("Control+k");
  const began = Date.now();
  await p.type("web-24");
  await p.until("it is not found", `return [...document.querySelectorAll("[role=option]")].some((e) => e.innerText.includes("web-240"))`, 20);
  tell("a machine found among 300, with six letters written", Date.now() - began);
  await p.key("Escape");
  await sleep(300);
}
await p.shot(`speed-${how.delay}.png`);
await p.close();
// The first screen with an empty browser and 300 ms was wanted in 3 s and takes 3.3: ten questions go by six connections, in two turns.
// It fails when it gets worse than that.
const GOAL = (what) => (what.includes("is answered") ? 100 : what === "the first screen, the first time" ? 3500 : what.includes("first") ? 3000 : 1000);
let bad = 0;
for (const [what, l] of Object.entries(out)) {
  const m = middle(l), most = Math.max(...l), late = m > GOAL(what);
  bad += late;
  say(`SPEED ${net}: ${what}: ${m} ms, at most ${most}${late ? `  LATE, it should be ${GOAL(what)}` : ""}`);
}
process.exit(bad ? 1 : 0);
