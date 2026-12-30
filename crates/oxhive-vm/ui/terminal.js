// A terminal in the page: text that can be selected, searched and copied, over terminal-core.js.
//
//   const t = createTerminal({ send: (text) => …, resize: (cols, rows) => … });
//   place.append(t.el); t.write(bytes); t.focus(); t.reset(); t.stop();

import { btn, h, icon } from "./lib.js";
import { leaves } from "./screen-keys.js";
import { Terminal } from "./terminal-core.js";

const KEYS = { ArrowUp: "A", ArrowDown: "B", ArrowRight: "C", ArrowLeft: "D", Home: "H", End: "F" };
const TILDE = { Insert: 2, Delete: 3, PageUp: 5, PageDown: 6, F5: 15, F6: 17, F7: 18, F8: 19, F9: 20, F10: 21, F11: 23, F12: 24 };

/** What a key sends, or nothing if it only writes a character. */
export function sequence(e, app) {
  const mod = 1 + e.shiftKey + 2 * e.altKey + 4 * e.ctrlKey, k = e.key;
  if (KEYS[k]) return mod > 1 ? `\x1b[1;${mod}${KEYS[k]}` : `\x1b${app ? "O" : "["}${KEYS[k]}`;
  if (TILDE[k]) return `\x1b[${TILDE[k]}${mod > 1 ? `;${mod}` : ""}~`;
  if (/^F[1-4]$/.test(k)) return mod > 1 ? `\x1b[1;${mod}${"PQRS"[k[1] - 1]}` : `\x1bO${"PQRS"[k[1] - 1]}`;
  const alt = e.altKey ? "\x1b" : "";
  if (k === "Enter") return `${alt}\r`;
  if (k === "Backspace") return alt + (e.ctrlKey ? "\b" : "\x7f");
  if (k === "Tab") return e.shiftKey ? "\x1b[Z" : "\t";
  if (k === "Escape") return `${alt}\x1b`;
  // AltGr arrives as both: it writes.
  if (e.ctrlKey && !e.altKey && k.length === 1) {
    const c = k.toUpperCase().charCodeAt(0);
    if (c >= 64 && c < 96) return String.fromCharCode(c - 64);
    return { " ": "\0", "2": "\0", "3": "\x1b", "4": "\x1c", "5": "\x1d", "6": "\x1e", "7": "\x1f", "8": "\x7f", "/": "\x1f", "?": "\x7f" }[k] ?? null;
  }
  if (e.altKey && !e.ctrlKey && k.length === 1 && !/^mac/i.test(navigator.platform)) return `\x1b${k}`;
  return null;
}

const level = (i) => (i ? 55 + 40 * i : 0);
/** Of the table of 256; the first 16 are of the style sheet. */
export function rgb(v) {
  if (v >= 0x1000000) return `#${(v - 0x1000000).toString(16).padStart(6, "0")}`;
  if (v < 16) return `var(--t${v})`;
  if (v >= 232) { const g = 8 + 10 * (v - 232); return `rgb(${g} ${g} ${g})`; }
  const i = v - 16;
  return `rgb(${level(Math.floor(i / 36))} ${level(Math.floor(i / 6) % 6)} ${level(i % 6)})`;
}

export function createTerminal({ send, resize = () => {} }) {
  const list = h("div", { class: "lines" }), probe = h("span", { class: "probe", "aria-hidden": "true" }, "M".repeat(50));
  const input = h("textarea", { class: "typing", "aria-label": "Terminal. What is typed goes to the machine. Ctrl+Alt leaves it", autocapitalize: "off", autocomplete: "off", autocorrect: "off", spellcheck: "false" });
  const view = h("div", { class: "term", role: "log", "aria-live": "off" }, probe, list, input);
  const term = new Terminal(80, 24, send);
  const nodes = new Map();
  let frame = 0, stick = true, composing = false, cursorAt = null;

  // ---- Drawing: only the lines that changed ----

  function span(text, s, cursor) {
    const el = h("span", {}, text);
    let { fg, bg } = s;
    if (s.bold && fg >= 0 && fg < 8) fg += 8;
    if (s.back !== cursor) [fg, bg] = [bg === -1 ? -2 : bg, fg === -1 ? -2 : fg];
    if (fg !== -1) el.style.color = fg === -2 ? "var(--tb)" : rgb(fg);
    if (bg !== -1) el.style.background = bg === -2 ? "var(--tf)" : rgb(bg);
    const c = [s.bold && "b", s.dim && "d", s.italic && "i", s.under && "u", s.strike && "s", s.hide && "x"].filter(Boolean).join(" ");
    if (c) el.className = c;
    return el;
  }
  function fill(el, line, cursor) {
    const out = [], { cells } = line;
    let text = "", style = null;
    const push = () => { if (text) out.push(span(text, style, false)); text = ""; };
    const until = Math.max(cells.length, cursor + 1);
    for (let i = 0; i < until; i++) {
      const k = cells[i] ?? { c: " ", s: { fg: -1, bg: -1 } };
      if (i === cursor) { push(); out.push(span(k.c || " ", k.s, true)); style = null; continue; }
      if (k.s !== style) { push(); style = k.s; }
      text += k.c;
    }
    push();
    // An empty line also takes its place, and is copied as such.
    el.replaceChildren(...out, "\n");
  }
  function draw() {
    frame = 0;
    const cursor = term.modes.cursor ? term.lines[term.base + term.y] : null;
    if (cursorAt && cursorAt !== cursor) cursorAt.dirty = true;
    if (cursor) cursor.dirty = true;
    cursorAt = cursor;
    if (term.all) {
      const now = new Set(term.lines);
      for (const [l, el] of nodes) if (!now.has(l)) { el.remove(); nodes.delete(l); }
      let before = null;
      for (const l of term.lines) {
        let el = nodes.get(l);
        if (!el) { el = h("div"); nodes.set(l, el); l.dirty = true; }
        if (before ? before.nextSibling !== el : list.firstChild !== el) before ? before.after(el) : list.prepend(el);
        before = el;
      }
      term.all = false;
    }
    for (const l of term.lines) if (l.dirty) { fill(nodes.get(l), l, l === cursor ? term.x : -1); l.dirty = false; }
    if (stick) view.scrollTop = view.scrollHeight;
  }
  const soon = () => { frame ||= requestAnimationFrame(draw); };
  view.addEventListener("scroll", () => { stick = view.scrollHeight - view.scrollTop - view.clientHeight < 8; });

  let size = "";
  function measure() {
    const r = probe.getBoundingClientRect();
    if (!r.width || !view.clientWidth) return;
    const cols = Math.min(500, Math.max(20, Math.floor((view.clientWidth - 12) / (r.width / 50)))), rows = Math.min(200, Math.max(4, Math.floor((view.clientHeight - 8) / r.height)));
    if (size === `${cols} ${rows}`) return;
    size = `${cols} ${rows}`;
    term.resize(cols, rows);
    resize(cols, rows);
    soon();
  }
  const seen = new ResizeObserver(measure);
  seen.observe(view);

  // ---- Writing ----

  const say = (text) => { if (!text) return; stick = true; send(text); };
  const chosen = () => { const s = getSelection(); return s && !s.isCollapsed && view.contains(s.anchorNode) ? s.toString() : ""; };
  function paste(text) {
    text = text.replace(/\r\n?|\n/g, "\r");
    // Without what would end it before its time, or do something by itself.
    say(term.modes.bracketed ? `\x1b[200~${text.replace(/\x1b/g, "")}\x1b[201~` : text);
  }
  input.addEventListener("keydown", (e) => {
    if (composing || e.isComposing) return;
    const both = e.ctrlKey && e.shiftKey, k = e.key.toLowerCase();
    if ((e.ctrlKey || e.metaKey) && k === "c" && (both || chosen())) { e.preventDefault(); const t = chosen(); if (t) { navigator.clipboard?.writeText(t).catch(() => document.execCommand("copy")) ?? document.execCommand("copy"); getSelection().removeAllRanges(); } return; }
    // The browser pastes: it asks for no permission that way.
    if ((e.ctrlKey || e.metaKey) && k === "v") return;
    if (e.metaKey) return;
    if (both && k === "f") { e.preventDefault(); return find(); }
    if (e.shiftKey && (e.key === "PageUp" || e.key === "PageDown")) { e.preventDefault(); view.scrollBy(0, (e.key === "PageUp" ? -1 : 1) * view.clientHeight * 0.9); return; }
    const s = sequence(e, term.modes.appKeys);
    if (s !== null) { e.preventDefault(); e.stopPropagation(); say(s); }
  });
  leaves(input);
  input.addEventListener("compositionstart", () => { composing = true; });
  input.addEventListener("compositionend", () => { composing = false; say(input.value); input.value = ""; });
  input.addEventListener("input", () => { if (composing) return; say(input.value.replace(/\n/g, "\r")); input.value = ""; });
  // Phones delete without saying which key it was.
  input.addEventListener("beforeinput", (e) => { if (e.inputType === "deleteContentBackward" && !input.value) { e.preventDefault(); say("\x7f"); } });
  input.addEventListener("paste", (e) => { e.preventDefault(); paste(e.clipboardData.getData("text/plain")); });
  view.addEventListener("mouseup", (e) => { if (e.button === 0 && !chosen()) input.focus({ preventScroll: true }); });

  // ---- Searching ----

  const what = h("input", { type: "search", placeholder: "Search in the text", "aria-label": "Search in the text" }), told = h("span", { class: "muted", role: "status" });
  const box = h("div", { class: "seek", hidden: true }, what, told, btn(icon("up"), () => next(-1), "square", { "aria-label": "The one before" }), btn(icon("down"), () => next(1), "square", { "aria-label": "The next one" }), btn("Close", () => find(false)));
  let at = null;
  function find(open = true) {
    box.hidden = !open;
    if (open) { what.focus(); what.select(); at = null; } else input.focus({ preventScroll: true });
  }
  function next(way) {
    const w = what.value.toLowerCase();
    if (!w) return;
    const hits = term.lines.flatMap((l, i) => { const t = term.text(i).toLowerCase(), all = []; for (let k = t.indexOf(w); k >= 0; k = t.indexOf(w, k + w.length)) all.push([l, k]); return all; });
    if (!hits.length) { told.textContent = "Not found"; return; }
    // From the end, where one is looking.
    const now = at ? hits.findIndex(([l, k]) => l === at[0] && k === at[1]) : -1;
    const i = now < 0 ? hits.length - 1 : (now + way + hits.length) % hits.length;
    at = hits[i];
    told.textContent = `${i + 1} of ${hits.length}`;
    if (frame) { cancelAnimationFrame(frame); draw(); }
    const range = document.createRange(), el = nodes.get(at[0]), spot = (n) => { for (const s of el.childNodes) { const l = s.textContent.length; if (n <= l) return [s.firstChild ?? s, n]; n -= l; } return [el, el.childNodes.length]; };
    range.setStart(...spot(at[1]));
    range.setEnd(...spot(at[1] + w.length));
    const s = getSelection();
    s.removeAllRanges();
    s.addRange(range);
    stick = false;
    el.scrollIntoView({ block: "center" });
  }
  what.addEventListener("input", () => { at = null; next(-1); });
  what.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); next(e.shiftKey ? 1 : -1); } if (e.key === "Escape") { e.stopPropagation(); find(false); } });

  soon();
  return {
    el: h("div", { class: "terminal" }, box, view), find, paste,
    get size() { return [term.cols, term.rows]; },
    /** All that is remembered, as text. */
    text: () => term.lines.map((l, i) => term.text(i) + (l.wrapped ? "" : "\n")).join("").trimEnd(),
    write(bytes) { term.write(bytes); soon(); },
    reset() { term.reset(); soon(); },
    focus: () => input.focus({ preventScroll: true }),
    stop() { cancelAnimationFrame(frame); seen.disconnect(); },
  };
}
