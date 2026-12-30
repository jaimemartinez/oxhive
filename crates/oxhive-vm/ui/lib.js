// Shared pieces: nodes, icons, API calls, formatting and dialogs.
// All text is inserted as nodes, never as HTML.

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// What `h` was told of each node, for `redraw`: what it does, and the value it began with.
const told = new WeakMap();
const given = (el) => told.get(el) ?? (told.set(el, { does: {} }), told.get(el));
function hear(el, type, does) {
  const all = given(el).does;
  if (!(type in all)) el.addEventListener(type, (e) => all[type]?.call(el, e));
  all[type] = does;
}

export function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith("on")) hear(el, k.slice(2), v);
    else if (k === "class") el.className = v;
    else if (k === "value") { el.value = v; given(el).value = v; }
    else el.setAttribute(k, v === true ? "" : v);
  }
  el.append(...children.flat(Infinity).filter((c) => c !== null && c !== undefined && c !== false));
  return el;
}

/**
 * Puts `next` in `el`, and leaves there what is already the same: a button that is replaced while somebody presses it loses the click,
 * a field what was typed, and a text what was selected. What stays does from then on what the new one would do.
 *
 * The rows of a list say whose they are with `data-key`, so that the button of one does not become that of another under the finger.
 * What a button does is given to `h`, and it does not use other nodes made in the same drawing: they may not be those of the page.
 */
export function redraw(el, next) {
  next = next.flat(Infinity).filter((n) => n !== null && n !== undefined && n !== false && n !== "").map((n) => (n.nodeType ? n : document.createTextNode(n)));
  const old = [...el.childNodes], left = new Set(old.filter((o) => !next.includes(o)));
  const all = next.map((n, i) => {
    if (old.includes(n)) return n;
    // Where one more came, or one went, what is the same as before is known by saying the same.
    const key = keyOf(n), o = key === undefined && old.length === next.length ? old[i] : first(left, (x) => (key === undefined ? x.isEqualNode(n) : keyOf(x) === key));
    if (!left.has(o) || !follow(o, n)) return n;
    left.delete(o);
    return o;
  });
  for (const o of left) o.remove();
  all.forEach((n, i) => { if (el.childNodes[i] !== n) el.insertBefore(n, el.childNodes[i] ?? null); });
}

const keyOf = (n) => n.dataset?.key;
/** The rows of a long list are nearly always in the order of before, so it is found at once. */
function first(all, is) { for (const x of all) if (is(x)) return x; }

/** Whether `o` can stay as what `n` is, and then it is made so. A button that says something else is another, and a link that goes elsewhere. */
function follow(o, n) {
  if (o.nodeName !== n.nodeName || keyOf(o) !== keyOf(n)) return false;
  if (o.nodeType === 3) { if (o.data !== n.data) o.data = n.data; return true; }
  if (o.nodeName === "A" && o.getAttribute("href") !== n.getAttribute("href")) return false;
  if (["BUTTON", "INPUT", "SELECT", "TEXTAREA"].includes(o.nodeName) && !(o.isEqualNode(n) && given(o).value === given(n).value)) return false;
  for (const { name } of [...o.attributes]) if (!n.hasAttribute(name) && !(name === "open" && o.nodeName === "DETAILS")) o.removeAttribute(name);
  for (const { name, value } of [...n.attributes]) if (o.getAttribute(name) !== value) { if (name === "style") o.style.cssText = value; else o.setAttribute(name, value); }
  const does = told.get(n)?.does ?? {}, did = told.get(o)?.does ?? {};
  for (const type of new Set([...Object.keys(did), ...Object.keys(does)])) hear(o, type, does[type]);
  redraw(o, [...n.childNodes]);
  return true;
}

export function svg(tag, attrs, ...children) {
  const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
  el.append(...children);
  return el;
}

// Our own icons on a 16 x 16 grid.
const ICONS = {
  hive: "M8 1.6l5.5 3.2v6.4L8 14.4l-5.5-3.2V4.8zM8 5.4l2.3 1.3v2.6L8 10.6 5.7 9.3V6.7z",
  node: "M2.5 3h11v4h-11zM2.5 9h11v4h-11zM4.6 5a.4.4 0 10.8 0 .4.4 0 10-.8 0zM4.6 11a.4.4 0 10.8 0 .4.4 0 10-.8 0z",
  vm: "M2 3h12v8H2zM5.5 13.5h5",
  box: "M8 2l5.5 2.6v6.8L8 14l-5.5-2.6V4.6zM2.5 4.6L8 7.2l5.5-2.6M8 7.2V14",
  iso: "M8 2a6 6 0 100 12A6 6 0 008 2zM8 6.5a1.5 1.5 0 100 3 1.5 1.5 0 000-3z",
  cluster: "M8 2v4M8 6L3.5 10M8 6l4.5 4M6.5 2h3v2.5h-3zM2 10h3v3H2zM11 10h3v3h-3z",
  module: "M2.5 2.5h4.5v4.5H2.5zM9 2.5h4.5v4.5H9zM2.5 9h4.5v4.5H2.5zM9 9h4.5v4.5H9z",
  alert: "M8 2.2L14.2 13H1.8zM8 6.5v3M8 11.2v.1",
  network: "M2 8h12M4.5 8V4.5M11.5 8V4.5M8 8v3.5M3 2.5h3v2H3zM10 2.5h3v2h-3zM6.5 11.5h3v2h-3z",
  port: "M2.5 2.5h11v11h-11zM5 10.5v-4h1.5v-1.5h3v1.5H11v4z",
  map: "M2 4.5h3.5v3H2zM10.5 2.5H14v3h-3.5zM10.5 10.5H14v3h-3.5zM5.5 6H8v6h2.5M8 6V4h2.5",
  log: "M3 4h10M3 8h10M3 12h6",
  exit: "M6.5 2.5h-4v11h4M10 5l3 3-3 3M13 8H6",
  play: "M4.5 2.8v10.4L13 8z",
  pause: "M5 3v10M11 3v10",
  suspend: "M13 9.6A5.6 5.6 0 116.4 3a4.4 4.4 0 006.6 6.6z",
  power: "M8 2v5.5M4.7 4.2a5 5 0 106.6 0",
  reset: "M13 8a5 5 0 11-1.5-3.5M13 2v3h-3",
  stop: "M4 4h8v8H4z",
  edit: "M3 13l.6-2.6L10.8 3.2l2 2-7.2 7.2z",
  save: "M2.5 9.5v4h11v-4M8 2v7.5M5 6.5l3 3 3-3",
  trash: "M3 4.5h10M6 4.5v-2h4v2M4.5 4.5l.5 9h6l.5-9",
  check: "M3 8.5l3.2 3.2L13 5",
  keys: "M1.5 4h13v8h-13zM4 6.6v.1M6.6 6.6v.1M9.3 6.6v.1M12 6.6v.1M5 9.6h6",
  copy: "M5.5 5.5h7v8h-7zM10.5 5.5v-3h-7v8h2",
  full: "M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10",
  shield: "M8 1.8l5 1.9v3.9c0 3-2.1 5.4-5 6.6-2.9-1.2-5-3.6-5-6.6V3.7z",
  disk: "M2.5 4.2c0-1.2 2.5-1.9 5.5-1.9s5.5.7 5.5 1.9v7.6c0 1.2-2.5 1.9-5.5 1.9s-5.5-.7-5.5-1.9zM2.5 4.2c0 1.2 2.5 1.9 5.5 1.9s5.5-.7 5.5-1.9M2.5 8c0 1.2 2.5 1.9 5.5 1.9s5.5-.7 5.5-1.9",
  past: "M3 8a5 5 0 105-5 5.6 5.6 0 00-4 1.7M3.5 2.2v2.7h2.7M8 5.3V8l2 1.3",
  list: "M2.5 4h.1M2.5 8h.1M2.5 12h.1M5.5 4h8M5.5 8h8M5.5 12h8",
  tasks: "M2.5 4.5l1.2 1.2 2-2.4M2.5 11l1.2 1.2 2-2.4M8.5 4.5h5M8.5 11h5",
  user: "M8 2.5a2.7 2.7 0 100 5.4 2.7 2.7 0 000-5.4zM2.8 13.5c.4-2.6 2.5-4 5.2-4s4.8 1.4 5.2 4",
  more: "M3.1 8a.4.4 0 10.8 0 .4.4 0 10-.8 0zM7.6 8a.4.4 0 10.8 0 .4.4 0 10-.8 0zM12.1 8a.4.4 0 10.8 0 .4.4 0 10-.8 0z",
  plus: "M8 3v10M3 8h10",
  search: "M7 2.5a4.5 4.5 0 100 9 4.5 4.5 0 000-9zM10.3 10.3L14 14",
  down: "M4 6l4 4 4-4",
  up: "M4 10l4-4 4 4",
  menu: "M2.5 4h11M2.5 8h11M2.5 12h11",
  open: "M6 3l5 5-5 5",
  copy: "M5.5 5.5h8v8h-8zM10.5 5.5v-3h-8v8h3",
  camera: "M2 5h3l1-1.5h4L11 5h3v8H2zM8 7a2 2 0 100 4 2 2 0 000-4z",
};
export const icon = (name) => svg("svg", { viewBox: "0 0 16 16", class: "icon", "aria-hidden": "true" }, svg("path", { d: ICONS[name] }));
/** With `why` it cannot be used now, and it says the reason instead: with a finger and a keyboard too. */
export const btn = (label, onclick, kind = "", { why, ...props } = {}) => h("button", { type: "button", class: `btn ${kind}`, ...props,
  ...(why ? { "aria-disabled": "true", title: why, "aria-description": why, onclick: (e) => say(e.currentTarget, why) } : { onclick }) }, label);

/** A word beside what was pressed. It goes by itself. */
let said = null;
export function say(at, text) {
  said?.remove();
  const el = said = h("div", { class: "said", role: "status" }, text), r = at.getBoundingClientRect();
  // Inside the open dialog, or it would be under it.
  (at.closest("dialog") ?? document.body).append(el);
  const w = el.getBoundingClientRect();
  el.style.left = `${Math.max(8, Math.min(r.right - w.width, innerWidth - w.width - 8))}px`;
  el.style.top = `${r.bottom + 6 + w.height > innerHeight ? r.top - w.height - 6 : r.bottom + 6}px`;
  setTimeout(() => el.remove(), 5000);
}
addEventListener("pointerdown", () => said?.remove(), true);

export const head = (title, detail, ...tools) => h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, title), detail), h("div", { class: "tools" }, tools));
/** A long path or key: shortened in the middle, because its end says as much as its beginning. */
export const middle = (text, end = 14) => (text.length <= end * 2 ? h("span", {}, text) : h("span", { class: "middle", title: text }, h("span", {}, text.slice(0, -end)), h("span", {}, text.slice(-end))));
/** For a page that has nothing to show: why, what still works and what to do. */
export const missing = (title, text, command) => h("div", { class: "missing" }, h("h2", {}, title), h("p", {}, text), command && h("pre", {}, command));
export const capital = (t) => t.charAt(0).toUpperCase() + t.slice(1);
/** Names and values, one beside the other. An explanation that is long goes below them, from side to side: in the narrow column of
 * the values, and ending at the right, it is hard to read. */
export const facts = (pairs) => h("dl", {}, pairs.map(([k, v]) => {
  for (const x of [v].flat(Infinity)) if (x?.nodeName?.toLowerCase() === "small" && x.textContent.length > 36) x.classList.add("below");
  return h("div", {}, h("dt", {}, k), h("dd", {}, v));
}));
/** What this browser remembers. */
export const saved = (key, initial = null) => { try { return localStorage.getItem(key) ?? initial; } catch { return initial; } };
export const save = (key, v) => { try { localStorage.setItem(key, v); } catch { /* private mode */ } };

// ---- API ----

let onExpired = () => {};
export const whenExpired = (fn) => { onExpired = fn; };
let onChange = () => {};
export const whenChanged = (fn) => { onChange = fn; };
/** For what was done without a task. */
export const changed = () => onChange();

/** What a node answers ends up in addresses: a strange id must not lead to another place. */
function checked(path) {
  if (new URL(`/api${path}`, location.origin).pathname !== `/api${path}`.split("?")[0]) throw new Error("That address is not valid");
  return `/api${path}`;
}

/** When a person last did something here: a page that refreshes itself is not being used, and it says so. */
let touched = Date.now();
for (const what of ["pointerdown", "pointermove", "keydown", "wheel", "touchstart"]) addEventListener(what, () => { touched = Date.now(); }, { capture: true, passive: true });
export const idleSecs = () => Math.max(0, Math.floor((Date.now() - touched) / 1000));

/** The last answers, as text: one that did not change is not sent again. In memory only. */
const last = new Map(), LAST = 60;

/** What was pressed, until the server answers what it asked. `then` is it for a moment after an answer, because what follows may ask again. */
let pressed = null, then = null;
const asking = new WeakMap();
addEventListener("click", (e) => {
  const b = e.target.closest?.("button, a");
  // Twice, it would open two windows.
  if (b && asking.get(b)) { e.preventDefault(); e.stopImmediatePropagation(); return; }
  // An entry of a menu goes with it: the button that opened it stays.
  if (b && !b.closest(".menu")) pressed = b;
}, true);
/** The button says that it is waiting. What refreshes the page by itself does not come from any button. */
async function answered(work) {
  const at = ["click", "submit"].includes(globalThis.event?.type) ? pressed : then;
  if (!at?.classList.contains("btn")) return work();
  asking.set(at, (asking.get(at) ?? 0) + 1);
  at.setAttribute("aria-busy", "true");
  try { return await work(); } finally {
    then = at;
    setTimeout(() => {
      then = null;
      asking.set(at, asking.get(at) - 1);
      if (!asking.get(at)) at.removeAttribute("aria-busy");
    });
  }
}

export const api = (path, options = {}) => (options.signal ? request(path, options) : answered(() => request(path, options)));
async function request(path, { method = "GET", body, signal }) {
  const headers = { "x-oxhive": "1", "x-oxhive-idle": String(idleSecs()) };
  if (body !== undefined) headers["content-type"] = "application/json";
  // Whoever comes next begins from nothing.
  if (/^\/log(in|out)/.test(path)) last.clear();
  const had = method === "GET" && last.get(path);
  if (had) headers["if-none-match"] = had.tag;
  let res;
  try { res = await fetch(checked(path), { method, headers, body: JSON.stringify(body), signal }); } catch (e) {
    if (e.name === "AbortError") throw e;
    throw Object.assign(new Error(e.name === "TimeoutError" ? "The server did not answer in time" : "There is no connection to the server"), { offline: true });
  }
  if (res.status === 401 && !path.startsWith("/login")) {
    last.clear();
    onExpired();
    throw new Error("Session expired");
  }
  if (res.status === 304 && had) return JSON.parse(had.text);
  if (!res.ok) {
    const text = await res.text();
    let data = {};
    try { data = JSON.parse(text); } catch { /* not JSON */ }
    throw Object.assign(new Error(data.error || text || `Error ${res.status}`), { data, status: res.status });
  }
  if (res.status === 204 || res.status === 201) return null;
  if (!res.headers.get("content-type")?.includes("json")) return res.blob();
  const text = await res.text(), tag = method === "GET" && res.headers.get("etag");
  last.delete(path);
  if (tag) last.set(path, { tag, text });
  if (last.size > LAST) last.delete(last.keys().next().value);
  return JSON.parse(text);
}

/** Starts an operation and waits for its task to finish, if it is not one that is done at once. Throws if it fails. */
export async function run(path, options) {
  // The task is on the node that does it.
  const at = /^\/at\/[^/]+/.exec(path)?.[0] ?? "";
  try {
    const answer = await api(path, options);
    onChange();
    if (answer?.task !== undefined) await ended(at, answer.task);
    return answer;
  } finally { onChange(); }
}
/** The windows that wait for what they asked for. */
const waiting = new Set();
/** Waits for the end of a task of that node. Throws if it failed. */
export async function ended(at, id) {
  for (const begun of waiting) begun();
  for (;;) {
    const t = await api(`${at}/tasks/${id}`);
    if (t.state === "ok") return;
    if (t.state === "error") throw new Error(t.message);
    await sleep(300);
  }
}

// ---- Messages ----

/** Only failures interrupt: what goes well is already visible in the task list. They stay until somebody closes them, because whoever
 * reads slowly, or looked elsewhere, would not know that it failed. The same one again takes the place of the first. */
const MOST = 4;
export function fail(e) {
  const box = document.getElementById("alerts"), text = e.message ?? String(e);
  const el = h("div", { class: "alert", "data-text": text }, h("span", { class: "grow" }, text), btn("Dismiss", () => el.remove(), "plain"));
  const all = [...box.querySelectorAll("[data-text]")], same = all.filter((x) => x.dataset.text === text);
  for (const old of same.length ? same : all.slice(0, Math.max(0, all.length + 1 - MOST))) old.remove();
  box.append(el);
}
/** Of something that went well and has to be known. It stays until it is read. */
export const tell = (text) => {
  const el = h("div", { class: "alert told", role: "status" }, h("span", { class: "grow" }, text), btn("Close", () => el.remove(), "plain"));
  document.getElementById("alerts").append(el);
};
export const attempt = (promise) => promise.catch(fail);

// ---- Formatting ----

// Made once: to make one costs more than a hundred uses of it, and a long list has many figures.
const DIGITS = [0, 1].map((n) => new Intl.NumberFormat("en", { maximumFractionDigits: n })), DATE = new Intl.DateTimeFormat("en", { dateStyle: "medium", timeStyle: "short", hourCycle: "h23" });
export const bytes = (n) => {
  const u = ["B", "KiB", "MiB", "GiB", "TiB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return `${DIGITS[Number(i > 2 && n < 100)].format(n)} ${u[i]}`;
};
/** What is used of something, in the unit of the whole. */
export function usedOf(used, total) {
  const u = ["B", "KiB", "MiB", "GiB", "TiB"], i = Math.min(4, Math.floor(Math.log2(Math.max(1, total)) / 10)), n = (v) => DIGITS[Number(v / 1024 ** i < 100)].format(v / 1024 ** i);
  return `${n(used)} of ${n(total)} ${u[i]}`;
}
export const mib = (n) => bytes(n * 2 ** 20);
export const pct = (n) => `${Math.round(n)}%`;
export const plural = (n, one, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
/** With the same clock of 24 hours as the charts and the tasks. */
export const date = (s) => { const d = new Date(s * 1000); return Number.isNaN(d.getTime()) ? "Invalid Date" : DATE.format(d); };
export const clock = (s) => new Date(s * 1000).toLocaleTimeString("en", { hour12: false });
export function duration(s) {
  s = Math.max(0, Math.floor(s));
  const d = Math.floor(s / 86400), hh = Math.floor(s / 3600) % 24, m = Math.floor(s / 60) % 60;
  // Two units at most, and none that is zero.
  const [a, b] = d ? [`${d}d`, hh && `${hh}h`] : hh ? [`${hh}h`, m && `${m}m`] : m ? [`${m}m`, s % 60 && `${s % 60}s`] : [`${s}s`];
  return b ? `${a} ${b}` : a;
}

const STATUS = { running: "Running", stopped: "Stopped", paused: "Paused", starting: "Starting", "finish-migrate": "Writing its memory", postmigrate: "Writing its memory", inmigrate: "Reading its memory" };
export const statusName = (s) => STATUS[s] ?? "Not responding";
export const statusClass = (s) => (s === "running" || s === "stopped" || s === "paused" ? s : "busy");
/** Shape and text carry the state; colour only reinforces it. */
export const state = (kind, text) => h("span", { class: `state ${kind}` }, text);
export const vmState = (s) => state(statusClass(s), statusName(s));

// ---- The keyboard of a phone ----

/** It covers the page and does not make it smaller, so what is below it, as the buttons of a dialog, could not be reached: `--below` is how
 * much it covers. The browser pushes the page up to show the field, and it is put back, because now all of it fits. */
const glass = globalThis.visualViewport;
function room() {
  const root = document.documentElement, close = glass.width / root.clientWidth, below = Math.round(root.clientHeight - glass.height / close);
  // The bars of the browser are not a keyboard. While somebody writes, one that is only a strip counts too: that is all there is of it
  // when the keys are real ones.
  const on = document.activeElement, writes = on?.matches("input, textarea, select");
  const now = below > (writes ? 30 : 100) ? `${below}px` : "0px", was = root.style.getPropertyValue("--below") || "0px";
  if (now !== was) root.style.setProperty("--below", now);
  // Lying down, the keyboard may leave less than a field and the buttons of a dialog take: then they go one after the other (style.css).
  root.classList.toggle("low", now !== "0px" && glass.height / close < 180);
  // Safari moves the whole window to show a field, also under a dialog that is already in sight, and sometimes leaves it there.
  // Whoever enlarged the page with two fingers moves it as they want.
  if (close > 0.98 && (scrollY || glass.offsetTop) && (now !== "0px" || document.querySelector(".shell"))) scrollTo(0, 0);
  // Safari 26 does not always give back what it moved: then all goes to where it looks.
  const above = now !== "0px" && close > 0.98 ? `${Math.max(0, Math.round(glass.offsetTop))}px` : "0px";
  if (above !== (root.style.getPropertyValue("--above") || "0px")) root.style.setProperty("--above", above);
  if (now === "0px" && was === now) return;
  if (now !== was && writes && !on.closest(".view")) on.scrollIntoView({ block: "nearest" });
}
for (const what of ["resize", "scroll"]) glass?.addEventListener(what, room);
if (glass) addEventListener("scroll", room);

// ---- Dialogs ----

/** `onsubmit` gets the FormData; the dialog closes unless it throws. */
export function openDialog(title, content, submit, onsubmit, { danger = false, wide = false, only = false, onclose } = {}) {
  const error = h("p", { class: "error", role: "alert" }), name = h("h2", {}, title);
  const ok = h("button", { class: `btn ${danger ? "destructive" : "primary"}` }, submit);
  const cancel = !only && btn("Cancel", () => dlg.close()), going = h("p", { class: "muted going", role: "status" });
  const form = h("form", {
    onsubmit: async (e) => {
      e.preventDefault();
      const from = document.activeElement;
      ok.disabled = true;
      error.textContent = "";
      // Something long is not a reason to stand here: the node has it, and does it with this window or without it.
      let late;
      const begun = () => { late ??= cancel && setTimeout(() => { error.hidden = true; going.textContent = "It is being done. If you close this window it goes on, and Tasks says how it ends."; cancel.textContent = "Close"; }, 3000); };
      waiting.add(begun);
      try {
        await onsubmit(new FormData(form));
        dlg.close();
      } catch (err) { if (dlg.open || !going.textContent) error.textContent = err.message; else fail(err); }
      waiting.delete(begun);
      clearTimeout(late);
      going.textContent = "";
      error.hidden = false;
      if (cancel) cancel.textContent = "Cancel";
      ok.disabled = false;
      // A button that is turned off loses the keyboard, and it may have to be pressed again.
      if (from === ok && dlg.open && !dlg.contains(document.activeElement)) ok.focus();
    },
  }, name, h("div", { class: "fields" }, content),
  h("div", { class: "actions" }, error, going, cancel, ok));
  const dlg = h("dialog", { class: wide && "wide", "aria-label": title, onclose: () => { dlg.remove(); onclose?.(); } }, form);
  document.body.append(dlg);
  dlg.showModal();
  // The browser goes to the first thing that can be pressed. If that is far below, what the window says is read first.
  if (dlg.scrollTop) { name.tabIndex = -1; name.focus(); dlg.scrollTop = 0; }
  return { dlg, form, ok, error };
}
export const ask = (title, text, label, action) => openDialog(title, h("p", {}, text), label, action, { danger: true });

/** `unit` is a word or two beside the box. What has to be explained of it is `help`, below. */
export const field = (label, name, props = {}, unit, help) => h("label", {}, h("span", {}, label),
  h("span", { class: "control" }, h("input", { name, required: true, ...props }), unit && h("span", { class: "unit" }, unit)), help && h("small", { class: "help" }, help));
export const select = (label, name, options, value) => {
  const s = h("select", { name }, options.map(([v, t]) => h("option", { value: v }, t)));
  s.value = value;
  return h("label", {}, h("span", {}, label), h("span", { class: "control" }, s));
};
