// As much of a browser as the page needs, for the tests that open it in Node.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { SourceTextModule, createContext } from "node:vm";

class Words {
  constructor(t) { this.textContent = String(t); this.childNodes = []; this.parentNode = null; }
  get nodeType() { return 3; } get nodeName() { return "#text"; } get data() { return this.textContent; } set data(t) { this.textContent = t; }
  remove() { this.parentNode?.drop(this); } replaceWith(...all) { for (const c of all) this.parentNode.insertBefore(c, this); this.remove(); }
  isEqualNode(o) { return o?.nodeType === 3 && o.textContent === this.textContent; }
}
class Style { setProperty() {} removeProperty() {} get cssText() { return Object.entries(this).map(([k, v]) => `${k}: ${v}`).join("; "); } set cssText(t) { for (const k of Object.keys(this)) delete this[k]; for (const one of t.split("; ").filter(Boolean)) { const [k, v] = one.split(": "); this[k] = v; } } }
/** What a browser gives in the place of an array: it can be counted and gone through, and it has no `map`, `filter` nor `flat`. */
class Listed {
  constructor(all, each = true) { Object.assign(this, all); Object.defineProperty(this, "length", { value: all.length }); if (each) Object.defineProperty(this, "forEach", { value: all.forEach.bind(all) }); }
  *[Symbol.iterator]() { for (let i = 0; i < this.length; i++) yield this[i]; }
}

export class El extends EventTarget {
  constructor(tag) { super(); Object.assign(this, { tagName: tag.toUpperCase(), nodes: [], attrs: {}, dataset: {}, style: new Style(), parentNode: null, value: "", scrollTop: 0, checked: false }); }
  get classList() {
    const all = () => new Set(this.className.split(/\s+/).filter(Boolean)), put = (s) => { this.className = [...s].join(" "); };
    return { add: (...c) => put([...all(), ...c.filter((x) => !all().has(x))]), remove: (...c) => put([...all()].filter((x) => !c.includes(x))), contains: (c) => all().has(c), toggle: (c, on = !all().has(c)) => { const s = all(); if (on) s.add(c); else s.delete(c); put(s); return on; } };
  }
  get className() { return this.attrs.class ?? ""; } set className(v) { this.attrs.class = v; }
  get hidden() { return "hidden" in this.attrs; } set hidden(v) { if (v) this.attrs.hidden = ""; else delete this.attrs.hidden; }
  get disabled() { return "disabled" in this.attrs; } set disabled(v) { if (v) this.attrs.disabled = ""; else delete this.attrs.disabled; }
  get selectedOptions() { return [[...this.options].find((o) => o.value === this.value) ?? this.options[0]].filter(Boolean); }
  get kids() { return this.nodes.filter((c) => c instanceof El); }
  get childNodes() { return new Listed(this.nodes); } get children() { return new Listed(this.kids, false); }
  get firstChild() { return this.nodes[0] ?? null; } get lastChild() { return this.nodes.at(-1) ?? null; }
  get firstElementChild() { return this.kids[0] ?? null; } get lastElementChild() { return this.kids.at(-1) ?? null; }
  get isConnected() { return true; } get options() { return new Listed(this.every("option"), false); }
  get textContent() { return this.nodes.map((c) => c.textContent).join(""); }
  set textContent(t) { this.replaceChildren(...(String(t ?? "") ? [String(t)] : [])); }
  setAttribute(k, v) { this.attrs[k] = String(v); if (k.startsWith("data-")) this.dataset[k.slice(5)] = String(v); }
  getAttribute(k) { return this.attrs[k] ?? null; } hasAttribute(k) { return k in this.attrs; } removeAttribute(k) { delete this.attrs[k]; }
  toggleAttribute(k, on = !(k in this.attrs)) { if (on) this.attrs[k] = ""; else delete this.attrs[k]; }
  append(...all) { for (const c of all) { if (c === null || c === undefined || c === false) throw new Error(`it writes "${c}" in the page, in ${this.tagName}`); const n = c.childNodes ? c : new Words(c); n.parentNode?.drop(n); n.parentNode = this; this.nodes.push(n); } }
  prepend(...all) { const had = this.nodes; this.nodes = []; this.append(...all); this.nodes.push(...had); }
  appendChild(c) { this.append(c); return c; }
  insertBefore(c, at) { if (!c?.childNodes) c = new Words(c); c.parentNode?.drop(c); c.parentNode = this; const i = this.nodes.indexOf(at); this.nodes.splice(i < 0 ? this.nodes.length : i, 0, c); return c; }
  after(...all) { const p = this.parentNode, next = p.nodes[p.nodes.indexOf(this) + 1]; for (const c of all) p.insertBefore(c, next); }
  before(...all) { for (const c of all) this.parentNode.insertBefore(c, this); }
  get nodeName() { return this.tagName; } get nodeType() { return 1; } get attributes() { return [...Object.entries(this.attrs), ...(this.style.cssText ? [["style", this.style.cssText]] : [])].map(([name, value]) => ({ name, value })); }
  isEqualNode(o) { return o?.nodeType === 1 && o.tagName === this.tagName && Object.keys(this.attrs).length === Object.keys(o.attrs).length && Object.entries(this.attrs).every(([k, v]) => o.attrs[k] === v) && this.style.cssText === o.style.cssText && this.nodes.length === o.childNodes.length && this.nodes.every((c, i) => c.isEqualNode(o.childNodes[i])); }
  /** Those of a form, by their name. */
  get elements() { return new Proxy({}, { get: (_, k) => this.every("input, select, textarea").find((e) => e.attrs.name === k) }); }
  drop(c) { this.nodes = this.nodes.filter((x) => x !== c); c.parentNode = null; }
  remove() { this.parentNode?.drop(this); }
  replaceChildren(...all) { for (const c of [...this.nodes]) this.drop(c); this.append(...all); }
  replaceWith(...all) { this.before(...all); this.remove(); }
  contains(x) { return x === this || this.kids.some((c) => c.contains(x)); } hasChildNodes() { return this.nodes.length > 0; }
  matches(q) { if (q === "*") return true; return q.split(",").some((one) => { const last = one.trim().split(/[\s>]+/).at(-1), tag = /^[a-z][\w-]*/i.exec(last)?.[0];
    return (!tag || tag.toUpperCase() === this.tagName) && [...last.matchAll(/\.([\w-]+)/g)].every((m) => this.classList.contains(m[1])) && [...last.matchAll(/\[([\w-]+)(?:="?([^"\]]*)"?)?\]/g)].every((m) => m[1] in this.attrs && (m[2] === undefined || this.attrs[m[1]] === m[2])); }); }
  every(q) { return this.kids.flatMap((c) => [...(c.matches(q) ? [c] : []), ...c.every(q)]); }
  querySelectorAll(q) { return new Listed(this.every(q)); }
  querySelector(q) { return this.every(q)[0] ?? null; }
  closest(q) { return this.matches(q) ? this : this.parentNode?.closest?.(q) ?? null; }
  getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 }; }
  /** A node of a browser says nothing of itself there. */
  toJSON() { return {}; }
  focus() {} scrollIntoView() {} click() { this.dispatchEvent(new Event("click")); } close() {} showModal() {}
}

/** Opens the page of `root` against `fetch`. `wrong` gets what goes to the console; `clock` is the time of the page, in milliseconds. */
export async function openPage(root, { fetch, hash = "", wrong, clock = () => Date.now() }) {
  const timers = [], later = new Map(), Form = class { constructor(f) { this.f = f; } *[Symbol.iterator]() { for (const e of this.f?.querySelectorAll("input, select, textarea") ?? []) if (e.attrs.name && !e.disabled && (e.attrs.type !== "checkbox" || e.checked || "checked" in e.attrs)) yield [e.attrs.name, String(e.value || (e.tagName === "SELECT" && e.options[0]?.value) || "")]; } has(k) { return [...this].some((x) => x[0] === k); } getAll(k) { return [...this].filter((x) => x[0] === k).map((x) => x[1]); } get(k) { return [...this].find((x) => x[0] === k)?.[1] ?? null; } }, app = new El("div"), page = new EventTarget(), at = { hash, origin: "http://localhost", hostname: "localhost", protocol: "http:", reload() {}, replace() {} };
  const document = Object.assign(new El("html"), { body: new El("body"), documentElement: new El("html"), hidden: false, title: "", activeElement: null, getElementById: (id) => (id === "app" ? app : new El("div")), createElement: (t) => new El(t), createTextNode: (t) => new Words(t), createElementNS: (_, t) => new El(t), createTextNode: (t) => new Words(t) });
  const say = (...m) => wrong.push(m.map((x) => x?.stack?.split("\n").slice(0, 3).join(" ") ?? String(x)).join(" "));
  class Clock extends Date { constructor(...a) { if (a.length) super(...a); else super(clock()); } static now() { return clock(); } }
  const world = createContext({
    document, fetch, FormData: Form, Date: Clock, Headers, URL, URLSearchParams, AbortSignal, AbortController, TextEncoder, TextDecoder, Event, EventTarget, Element: El, HTMLElement: El, Node: El, crypto, structuredClone, queueMicrotask,
    console: { ...console, error: say, warn: say }, location: at, history: { replaceState() {} }, navigator: { language: "en", platform: "" }, localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} }, matchMedia: () => ({ matches: false, addEventListener() {} }), ResizeObserver: class { observe() {} disconnect() {} }, IntersectionObserver: class { observe() {} disconnect() {} }, devicePixelRatio: 1, innerWidth: 1280, innerHeight: 800,
    getComputedStyle: () => ({ getPropertyValue: () => "" }), requestAnimationFrame: (f) => timers.push(setTimeout(f, 0)), cancelAnimationFrame() {}, CSS: { escape: (s) => s },
    addEventListener: page.addEventListener.bind(page), removeEventListener: page.removeEventListener.bind(page), dispatchEvent: page.dispatchEvent.bind(page),
    setTimeout: (f, ms) => { const t = setTimeout(() => { later.delete(t); f(); }, ms); timers.push(t); if (ms >= 2000) later.set(t, f); return t; }, clearTimeout: (t) => { later.delete(t); clearTimeout(t); }, setInterval: (f, ms) => { const t = setInterval(f, ms); timers.push(t); return t; }, clearInterval,
  });
  world.window = world.self = world;
  const all = new Map(), load = (file) => {
    if (!all.has(file)) all.set(file, new SourceTextModule(readFileSync(file, "utf8"), { identifier: file, context: world, importModuleDynamically: (name, from) => load(resolve(from.identifier, "..", name)) }));
    return all.get(file);
  };
  const main = load(resolve(root, "app.js"));
  await main.link((name, from) => load(resolve(from.identifier, "..", name)));
  await main.evaluate();
  /** Asks for everything again, as when somebody comes back to the tab, and does now what waited for some seconds to pass. */
  const again = async (ms = 150) => { for (const [t, f] of [...later]) { clearTimeout(t); later.delete(t); f(); } document.dispatchEvent(new Event("visibilitychange")); await new Promise((r) => setTimeout(r, ms)); };
  /** As when somebody follows a link. */
  const go = (hash) => { at.hash = hash; page.dispatchEvent(new Event("hashchange")); };
  return { app, body: document.body, go, load: (name) => load(resolve(root, name)).namespace, again, stop: () => timers.forEach((t) => { clearTimeout(t); clearInterval(t); }) };
}
