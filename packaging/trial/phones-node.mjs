// A made-up node for looking at the page in browsers that no node runs beside: the page of the repository over the data of
// crates/oxhive-vm/tests/tools/steady.mjs, a machine whose screen is drawn here, and a thread through which the trial asks the page things.
// Everything it is told to change is refused, as a node without room would do.
// node packaging/trial/phones-node.mjs [PORT]   to look at it by hand
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import http from "node:http";
import { extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateRawSync } from "node:zlib";

const repo = resolve(fileURLToPath(new URL("../../crates/oxhive-vm", import.meta.url))), GIB = 2 ** 30;
const steady = readFileSync(join(repo, "tests/tools/steady.mjs"), "utf8"), from = steady.indexOf("const NOW"), to = steady.indexOf("/** What the page asks for.");
if (from < 0 || to < from) throw new Error("the made-up data are no longer where they were in steady.mjs");
const { at, ANSWERS, VMS, HISTORY, ME, container, machine, NOW } = new Function("SYSTEMS", `${steady.slice(from, to)}; return { at, ANSWERS, VMS, HISTORY, ME, container, machine, NOW };`)(JSON.parse(readFileSync(join(repo, "src/systems.json"), "utf8")));
VMS.push(machine(108, "trouble", { problem: "Its disk 0 was not written in time" }), machine(109, "windows-server-for-accounting", { status: "paused", agent: null }));
// One in NAT, whose ports are opened in its page.
VMS.at(-1).settings = { ...VMS.at(-1).settings, networks: [{ mode: "user", slot: 0, forwards: [] }] };
ANSWERS["/networks"].data.addresses ??= ["192.0.2.1"];
const wave = (base, amp) => { const a = Array.from({ length: 720 }, (_, i) => base + amp * Math.sin(i / 9)); return { average: a, highest: a.map((v) => v + amp) }; };
const metrics = () => ({ from: NOW - 3600, step: 5, count: 720, at: NOW, range: "hour", series: { cpu: wave(30, 12), memory: wave(1.4 * GIB, GIB / 5), disk_read: wave(4e6, 2e6), disk_write: wave(6e6, 3e6), net_in: wave(3e6, 1.5e6), net_out: wave(2e6, 1e6) } });
const check = { reasons: [], live: true, stay: null, used: 9 * GIB, pause_ms: 300, reopen_ms: 40, note: null, loses: null, rules: [], changes: [] };

// ---- The screen of a machine (the format is in src/screen/encode.rs) ----

export const SCREEN = { w: 1024, h: 768 };
function picture(n) {
  const fill = (x, y, w, h, r, g, b) => { const o = Buffer.alloc(12); o[0] = 70; [x, y, w, h].forEach((v, i) => o.writeUInt16LE(v, 1 + 2 * i)); o.set([r, g, b], 9); return o; };
  const text = Array.from({ length: 14 }, (_, i) => fill(150, 170 + i * 26, 120 + (i * 97) % 430, 9, 60, 60, 70));
  const orders = deflateRawSync(Buffer.concat([fill(0, 0, 1024, 768, 38, 84, 124), fill(0, 728, 1024, 40, 24, 26, 32), fill(8, 734, 90, 28, 70, 140, 220), fill(120, 100, 640, 480, 240, 240, 242), fill(120, 100, 640, 34, 90, 96, 110), fill(728, 108, 20, 18, 220, 80, 70), ...text]));
  const top = Buffer.alloc(13);
  top[0] = 1; top.writeUInt32LE(n, 1); top.writeUInt16LE(SCREEN.w, 5); top.writeUInt16LE(SCREEN.h, 7); top.writeUInt32LE(orders.length, 9);
  return Buffer.concat([top, orders]);
}
/** What reached the machine: keys as [code, down], the pointer as [buttons, x, y] in its points, and what was written in its port. */
export const got = { keys: [], pointer: [], serial: "" };
function frame(kind, data) {
  const top = data.length < 126 ? Buffer.from([0x80 | kind, data.length]) : Buffer.from([0x80 | kind, 126, data.length >> 8, data.length & 255]);
  return Buffer.concat([top, data]);
}
function talk(q, socket) {
  const serial = q.url.endsWith("/serial"), said = (m) => socket.write(frame(1, Buffer.from(JSON.stringify(m))));
  socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${createHash("sha1").update(`${q.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest("base64")}\r\n\r\n`);
  if (serial) socket.write(frame(2, Buffer.from("\x1b[32mdebian\x1b[0m login: ana\r\nLast login: today\r\n\x1b[1mana@web\x1b[0m:~$ ")));
  else { said({ t: "state", you: 1, control: 1, asking: null, relative: false, leds: 0, resizes: true, tools: true, files: true, copied: 0, people: [{ id: 1, user: "ana" }] }); socket.write(frame(2, picture(1))); }
  let left = Buffer.alloc(0);
  socket.on("error", () => {});
  socket.on("data", (d) => {
    left = Buffer.concat([left, d]);
    for (;;) {
      if (left.length < 2) return;
      let n = left[1] & 127, i = 2;
      if (n === 126) { if (left.length < 4) return; n = left.readUInt16BE(2); i = 4; } else if (n === 127) { if (left.length < 10) return; n = Number(left.readBigUInt64BE(2)); i = 10; }
      if (left.length < i + 4 + n) return;
      const kind = left[0] & 15, mask = left.subarray(i, i + 4), b = Buffer.from(left.subarray(i + 4, i + 4 + n)).map((v, k) => v ^ mask[k % 4]);
      left = left.subarray(i + 4 + n);
      if (kind === 8) return socket.end(frame(8, b.subarray(0, 2)));
      if (serial) { got.serial += b.toString(); socket.write(frame(2, b)); } else if (kind === 2 && b[0] === 1) got.keys.push([b[1], b[2]]);
      else if (kind === 2 && b[0] === 2) got.pointer.push([b[1], Math.round(b.readUInt16LE(2) / 65535 * SCREEN.w), Math.round(b.readUInt16LE(4) / 65535 * SCREEN.h)]);
    }
  });
}

// ---- The thread to the page: it asks for what to do next, and says how it went. Nothing else is needed from the browser ----

const WATCH = `window.wrong = []; window.pressed = null;
const told = (x) => (x instanceof Error || x instanceof DOMException ? x + " " + (x.stack ?? "") : String(x));
addEventListener("error", (e) => wrong.push(told(e.error ?? e.message))); addEventListener("unhandledrejection", (e) => wrong.push("nobody waited for: " + told(e.reason)));
{ const say = console.error; console.error = (...m) => { wrong.push(m.map(told).join(" ")); say(...m); }; }
addEventListener("pointerdown", (e) => { pressed = { x: e.clientX, y: e.clientY, kind: e.pointerType, on: (e.target.getAttribute?.("aria-label") ?? e.target.textContent ?? "").trim().slice(0, 60) }; }, true);
(async () => { for (;;) try {
  const r = await fetch("/thread/next"); if (r.status !== 200) continue;
  const n = await r.text(); let out;
  try { out = { ok: await (await import("/thread/" + n + ".js")).default() }; } catch (e) { out = { error: String(e?.stack ?? e) }; }
  await fetch("/thread/" + n, { method: "POST", body: JSON.stringify(out) });
} catch { await new Promise((r) => setTimeout(r, 300)); } })();`;
let waiting = null, count = 0;
const todo = [], asked = new Map();
const give = () => { while (waiting && todo.length) { const r = waiting; waiting = null; r.writeHead(200, { "cache-control": "no-store" }); r.end(String(todo.shift())); } };
/** Runs in the page what `code` says, as the body of a function that may wait, and gives what it returns. */
export function page(code, seconds = 30) {
  const n = ++count;
  return new Promise((ok, no) => {
    const late = setTimeout(() => { asked.delete(n); const i = todo.indexOf(n); if (i >= 0) todo.splice(i, 1); no(new Error(`the page did not answer in ${seconds} s: ${code.slice(0, 80)}`)); }, seconds * 1000);
    asked.set(n, { code, end: (x) => { clearTimeout(late); asked.delete(n); x.error ? no(new Error(x.error)) : ok(x.ok); } });
    todo.push(n);
    give();
  });
}
async function thread(q, r, path) {
  if (path === "/thread/next") {
    waiting?.writeHead(204).end();
    waiting = r;
    r.on("close", () => { if (waiting === r) waiting = null; });
    return give();
  }
  const n = parseInt(path.slice(8)), one = asked.get(n);
  if (q.method !== "POST") { r.writeHead(one ? 200 : 404, { "content-type": "text/javascript", "cache-control": "no-store" }); return r.end(`export default async () => { ${one?.code} };`); }
  let text = "";
  for await (const d of q) text += d;
  r.writeHead(204).end();
  one?.end(JSON.parse(text));
}

// ---- The node ----

const types = { ".js": "text/javascript", ".css": "text/css", ".html": "text/html" };
/** What nobody answered, which is a fault of these data and not of the page. */
export const unanswered = new Set();
let turn = 0;
async function answer(q, r) {
  const path = decodeURIComponent(new URL(q.url, "http://x").pathname), signed = /set=in/.test(q.headers.cookie ?? "");
  const csp = { "content-security-policy": "default-src 'self'; img-src 'self' blob: data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'", "cache-control": "no-store" };
  if (path.startsWith("/thread/")) return thread(q, r, path);
  if (path === "/watch.js") { r.writeHead(200, { ...csp, "content-type": "text/javascript" }); return r.end(WATCH); }
  // Only letters: whether the browser draws them at all where it runs.
  if (path === "/letters") { r.writeHead(200, { "content-type": "text/html" }); return r.end("<!doctype html><title>Letters</title><h1>These are letters</h1><p style='border: 1px solid'>In a frame</p>"); }
  if (!path.startsWith("/api/")) {
    const f = join(process.env.UI ?? join(repo, "ui"), path === "/" ? "index.html" : path);
    if (!existsSync(f)) { r.writeHead(404, csp); return r.end(); }
    r.writeHead(200, { ...csp, "content-type": types[extname(f)] ?? "application/octet-stream" });
    return r.end(path === "/" ? readFileSync(f, "utf8").replace("<script", "<script src=\"/watch.js\"></script>\n  <script") : readFileSync(f));
  }
  const say = (status, body, more = {}) => { r.writeHead(status, { "content-type": "application/json", ...more }); r.end(body === undefined ? undefined : JSON.stringify(body)); };
  const what = path.slice(4), vm = /^\/vms\/(\d+)$/.exec(what);
  if (what === "/login" && q.method === "POST") {
    let text = "";
    for await (const d of q) text += d;
    return JSON.parse(text).password === "let me in" ? say(204, undefined, { "set-cookie": "set=in; path=/" }) : say(401, { error: "The user or the password is not right" });
  }
  if (what === "/logout") return say(204, undefined, { "set-cookie": "set=out; path=/" });
  if (/migrate\/check$/.test(what)) return say(200, check);
  if (q.method !== "GET") return say(409, { error: "The node answered that there is no room for it in that place" });
  if (what.startsWith("/login/")) return say(200, null);
  if (!signed) return say(401, {});
  const one = what === "/me" ? ME : what === "/history" ? { ...HISTORY, vms: Object.fromEntries(VMS.map((v) => [v.id, HISTORY.vms[100]])) } : what === "/containers/200" ? container : what === "/vms" ? VMS : vm ? VMS.find((v) => v.id === Number(vm[1]))
    : /\/metrics$/.test(what) ? metrics() : what in ANSWERS ? ANSWERS[what] : ANSWERS[what.replace(/^\/vms\/\d+\//, "/vms/*/")];
  if (one === undefined) { unanswered.add(what); return say(404, { error: "Nobody answers this" }); }
  say(200, at(one, turn++ % 9));
}
export const serve = (port) => new Promise((ok) => {
  const s = http.createServer((q, r) => { answer(q, r).catch((e) => { console.error(e); r.destroy(); }); });
  s.on("upgrade", talk);
  s.listen(port, "127.0.0.1", () => ok(s));
});
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) { const port = Number(process.argv[2] ?? 8231); await serve(port); console.log(`http://127.0.0.1:${port}/ (the password is "let me in")`); }
