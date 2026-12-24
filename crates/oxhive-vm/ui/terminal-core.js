// What a terminal does with the bytes that it gets, without a page: a grid, its history and the
// answers. Whoever writes them may be hostile: nothing is ever run, the title, the clipboard and
// the links that they may ask for are ignored, and the history has an end.

export const HISTORY = 5000;
const MAX_ARGS = 32, MAX_TEXT = 4096, MAX_MARKS = 8;

/** The looks of a character: colours (-1 the usual one, up to 255 of the table, from 2^24 as they are) and flags. */
export const PLAIN = Object.freeze({ fg: -1, bg: -1, bold: false, dim: false, italic: false, under: false, back: false, strike: false, hide: false });
const BLANK = Object.freeze({ c: " ", s: PLAIN });

const LINES = Object.fromEntries([..."`abcdefghijklmnopqrstuvwxyz{|}~"].map((c, i) => [c, [..."◆▒␉␌␍␊°±␤␋┘┐┌└┼⎺⎻─⎼⎽├┤┴┬│≤≥π≠£·"][i]]));

/** 0 for marks over the character before, 2 for the wide ones. */
export function width(c) {
  if (c < 0x300) return 1;
  if (/^[\p{Mn}\p{Me}\u200b-\u200f\u2060\ufe00-\ufe0f]$/u.test(String.fromCodePoint(c))) return 0;
  return (c >= 0x1100 && c <= 0x115f) || (c >= 0x2e80 && c <= 0x303e) || (c >= 0x3041 && c <= 0xa4cf) || (c >= 0xa960 && c <= 0xa97f) || (c >= 0xac00 && c <= 0xd7a3) || (c >= 0xf900 && c <= 0xfaff)
    || (c >= 0xfe30 && c <= 0xfe6f) || (c >= 0xff00 && c <= 0xff60) || (c >= 0xffe0 && c <= 0xffe6) || (c >= 0x1f300 && c <= 0x1f64f) || (c >= 0x1f900 && c <= 0x1f9ff) || (c >= 0x20000 && c <= 0x3fffd) ? 2 : 1;
}

/** `answer(text)` gives what the other side asked for, such as where the cursor is. */
export class Terminal {
  constructor(cols = 80, rows = 24, answer = () => {}) {
    this.cols = cols; this.rows = rows; this.answer = answer;
    this.decoder = new TextDecoder();
    this.reset();
  }

  reset() {
    /** Every line has `cells` and `dirty`; the last `rows` are the screen. */
    this.lines = [];
    this.gone = 0;
    this.other = null;
    this.style = PLAIN;
    this.x = this.y = 0;
    this.top = 0; this.bottom = this.rows - 1;
    this.saved = null;
    this.wrapNext = false;
    this.modes = { cursor: true, wrap: true, insert: false, appKeys: false, bracketed: false, origin: false };
    this.sets = [false, false]; this.set = 0;
    this.tabs = null;
    this.state = "text"; this.args = ""; this.left = 0; this.last = "";
    while (this.lines.length < this.rows) this.lines.push(this.line());
    this.all = true;
  }

  line() { return { cells: [], dirty: true, wrapped: false }; }
  blank() { return this.style.bg === -1 ? BLANK : { c: " ", s: { ...PLAIN, bg: this.style.bg } }; }
  get base() { return this.lines.length - this.rows; }
  at(y) { const l = this.lines[this.base + y]; l.dirty = true; return l; }

  /** Accepts a character cut in two between calls. */
  write(bytes) {
    for (const ch of typeof bytes === "string" ? bytes : this.decoder.decode(bytes, { stream: true })) this.put(ch);
  }

  put(ch) {
    const c = ch.codePointAt(0);
    if (this.state === "string") {
      // Until its end, or until it is clear that there is none.
      if (c === 7 || c === 0x9c || c === 0x18 || c === 0x1a || ++this.left > MAX_TEXT) this.state = "text";
      else if (c === 27) this.state = "string-end";
      return;
    }
    if (this.state === "string-end") { this.state = "text"; if (ch === "\\") return; this.state = "esc"; }
    if (c < 32 || c === 127) return this.control(c);
    if (this.state === "text") return c >= 0x80 && c < 0xa0 ? undefined : this.print(ch, c);
    if (this.state === "esc") return this.escape(ch);
    if (this.state === "set") { this.state = "text"; if ("()".includes(this.args)) this.sets[this.args === "(" ? 0 : 1] = ch === "0"; return; }
    if (this.state === "csi") {
      if (c >= 0x40) { this.state = "text"; return this.csi(ch); }
      if (this.args.length < 128) this.args += ch;
    }
  }

  control(c) {
    switch (c) {
      case 27: this.state = "esc"; break;
      case 24: case 26: this.state = "text"; break;
      case 8: this.x = Math.max(0, this.x - 1); this.wrapNext = false; break;
      case 9: { this.wrapNext = false; do this.x++; while (this.x < this.cols - 1 && !(this.tabs ? this.tabs.has(this.x) : this.x % 8 === 0)); this.x = Math.min(this.x, this.cols - 1); break; }
      case 10: case 11: case 12: this.down(); break;
      case 13: this.x = 0; this.wrapNext = false; break;
      case 14: this.set = 1; break;
      case 15: this.set = 0; break;
    }
  }

  print(ch, c) {
    if (this.sets[this.set] && LINES[ch]) ch = LINES[ch];
    const w = Math.min(width(c), this.cols);
    if (!w) {
      const cells = this.at(this.y).cells;
      let i = this.wrapNext ? this.x : this.x - 1;
      if (cells[i]?.c === "") i--;
      const k = cells[i];
      if (k && k !== BLANK && k.c.length < MAX_MARKS) cells[i] = { ...k, c: k.c + ch };
      return;
    }
    if (this.wrapNext || this.x + w > this.cols) {
      if (this.modes.wrap) { this.at(this.y).wrapped = true; this.x = 0; this.down(); } else this.x = this.cols - w;
    }
    this.wrapNext = false;
    const cells = this.at(this.y).cells;
    while (cells.length < this.x) cells.push(BLANK);
    if (this.modes.insert) cells.splice(this.x, 0, ...Array(w).fill(BLANK));
    // Half of a wide one is nothing.
    if (cells[this.x]?.c === "" && this.x) cells[this.x - 1] = BLANK;
    if (cells[this.x + w]?.c === "") cells[this.x + w] = BLANK;
    cells[this.x] = { c: ch, s: this.style };
    if (w === 2) cells[this.x + 1] = { c: "", s: this.style };
    if (cells.length > this.cols) cells.length = this.cols;
    this.last = ch;
    if (this.x + w >= this.cols) { this.x = this.cols - 1; this.wrapNext = true; } else this.x += w;
  }

  down() {
    this.wrapNext = false;
    if (this.y === this.bottom) this.scroll(1); else if (this.y < this.rows - 1) this.y++;
  }

  /** Moves what is between the margins; what leaves at the top of the usual screen is history. */
  scroll(n) {
    const size = this.bottom - this.top + 1;
    for (let i = Math.min(Math.abs(n), size); i--;) {
      const b = this.base;
      if (n > 0 && this.top === 0 && this.bottom === this.rows - 1 && !this.other) {
        this.lines.push(this.line());
        if (this.lines.length > HISTORY + this.rows) { this.lines.shift(); this.gone++; }
        continue;
      }
      const [from, to] = n > 0 ? [this.top, this.bottom] : [this.bottom, this.top];
      this.lines.splice(b + from, 1);
      this.lines.splice(b + to, 0, this.line());
    }
    this.all = true;
  }

  escape(ch) {
    this.state = "text";
    switch (ch) {
      case "[": this.state = "csi"; this.args = ""; break;
      case "]": case "P": case "X": case "^": case "_": this.state = "string"; this.left = 0; break;
      case "(": case ")": case "*": case "+": case "#": case "%": case " ": this.state = "set"; this.args = ch; break;
      case "7": this.save(); break;
      case "8": this.restore(); break;
      case "D": this.down(); break;
      case "E": this.x = 0; this.down(); break;
      case "M": this.wrapNext = false; if (this.y === this.top) this.scroll(-1); else if (this.y) this.y--; break;
      case "H": this.tabs ??= new Set(Array.from({ length: 128 }, (_, i) => i * 8)); this.tabs.add(this.x); break;
      case "c": this.reset(); break;
    }
  }

  save() { this.saved = { x: this.x, y: this.y, style: this.style, sets: [...this.sets], set: this.set }; }
  restore() {
    const s = this.saved;
    this.wrapNext = false;
    if (!s) { this.x = this.y = 0; return; }
    this.x = Math.min(s.x, this.cols - 1); this.y = Math.min(s.y, this.rows - 1);
    this.style = s.style; this.sets = [...s.sets]; this.set = s.set;
  }

  csi(end) {
    const mark = /^[?>=!]/.test(this.args) ? this.args[0] : "", rest = this.args.slice(mark.length);
    // With something in between it is another order, which is not known here.
    if (/[ -/<-?]/.test(rest)) return;
    if (mark && !"hlJKnc".includes(end)) return;
    const all = rest.split(/[;:]/).slice(0, MAX_ARGS).map((v) => Math.min(9999, parseInt(v, 10) || 0)), n = Math.max(1, all[0]);
    const col = (x) => { this.x = Math.min(this.cols - 1, Math.max(0, x)); this.wrapNext = false; };
    const row = (y) => { const t = this.modes.origin ? this.top : 0, b = this.modes.origin ? this.bottom : this.rows - 1; this.y = Math.min(b, Math.max(t, y + t)); this.wrapNext = false; };
    const wipe = (y, from, to) => {
      const { cells } = this.at(y), b = this.blank();
      if (b === BLANK && to >= this.cols) { cells.length = Math.min(cells.length, from); return; }
      while (cells.length < from) cells.push(BLANK);
      for (let x = from; x < Math.min(to, this.cols); x++) cells[x] = b;
    };
    const cells = () => { const c = this.at(this.y).cells; while (c.length < this.x) c.push(BLANK); return c; };
    switch (end) {
      case "A": this.y = Math.max(this.y >= this.top ? this.top : 0, this.y - n); this.wrapNext = false; break;
      case "B": case "e": this.y = Math.min(this.y <= this.bottom ? this.bottom : this.rows - 1, this.y + n); this.wrapNext = false; break;
      case "C": case "a": col(this.x + n); break;
      case "D": col(this.x - n); break;
      case "E": this.y = Math.min(this.rows - 1, this.y + n); col(0); break;
      case "F": this.y = Math.max(0, this.y - n); col(0); break;
      case "G": case "`": col(n - 1); break;
      case "d": row(n - 1); break;
      case "H": case "f": row(n - 1); col(Math.max(1, all[1] ?? 1) - 1); break;
      case "I": for (let i = 0; i < Math.min(n, 64); i++) this.control(9); break;
      case "J":
        if (all[0] === 3) { this.gone += this.base; this.lines.splice(0, this.base); this.all = true; break; }
        if (all[0] === 0) wipe(this.y, this.x, this.cols); else if (all[0] === 1) wipe(this.y, 0, this.x + 1);
        for (let y = 0; y < this.rows; y++) if (all[0] === 2 || (all[0] === 0 && y > this.y) || (all[0] === 1 && y < this.y)) wipe(y, 0, this.cols);
        break;
      case "K": wipe(this.y, all[0] === 0 ? this.x : 0, all[0] === 1 ? this.x + 1 : this.cols); break;
      case "X": wipe(this.y, this.x, this.x + n); break;
      case "P": cells().splice(this.x, n); break;
      case "@": { const c = cells(); c.splice(this.x, 0, ...Array(Math.min(n, this.cols)).fill(this.blank())); if (c.length > this.cols) c.length = this.cols; break; }
      case "L": case "M": {
        if (this.y < this.top || this.y > this.bottom) break;
        const { top, other } = this;
        // Lines that are deleted are not history.
        this.top = this.y; this.other ??= [];
        this.scroll(end === "L" ? -n : n);
        this.top = top; this.other = other;
        col(0);
        break;
      }
      case "S": this.scroll(n); break;
      case "T": this.scroll(-n); break;
      case "b": if (this.last) for (let i = 0; i < Math.min(n, this.cols * this.rows); i++) this.print(this.last, this.last.codePointAt(0)); break;
      case "g": if (all[0] === 3) this.tabs = new Set(); else this.tabs?.delete(this.x); break;
      case "r": { const t = n - 1, b = Math.min(this.rows, all[1] || this.rows) - 1; if (t < b) { this.top = t; this.bottom = b; row(0); col(0); } break; }
      case "s": this.save(); break;
      case "u": this.restore(); break;
      case "m": this.paint(rest); break;
      case "n": if (!mark && all[0] === 5) this.answer("\x1b[0n"); else if (!mark && all[0] === 6) this.answer(`\x1b[${this.y + 1};${this.x + 1}R`); break;
      case "c": if (!mark && all[0] === 0) this.answer("\x1b[?1;2c"); break;
      case "h": case "l": all.forEach((m) => this.mode(mark, m, end === "h")); break;
    }
  }

  mode(mark, m, on) {
    const s = this.modes;
    if (!mark) { if (m === 4) s.insert = on; return; }
    if (mark !== "?") return;
    if (m === 1) s.appKeys = on;
    else if (m === 6) { s.origin = on; this.x = 0; this.y = on ? this.top : 0; this.wrapNext = false; }
    else if (m === 7) s.wrap = on;
    else if (m === 25) { s.cursor = on; this.at(this.y); }
    else if (m === 2004) s.bracketed = on;
    else if (m === 47 || m === 1047 || m === 1049) this.swap(on, m === 1049);
  }

  /** The screen of the programs that take all of it, which leaves no history. */
  swap(on, keep) {
    if (on === Boolean(this.other)) return;
    if (on) {
      if (keep) this.save();
      this.other = this.lines.splice(this.base, this.rows);
      for (let i = 0; i < this.rows; i++) this.lines.push(this.line());
    } else {
      const back = this.other;
      while (back.length < this.rows) back.push(this.line());
      this.lines.splice(this.base, this.rows, ...back.slice(-this.rows));
      this.other = null;
      if (keep) this.restore();
    }
    [this.top, this.bottom, this.wrapNext] = [0, this.rows - 1, false];
    this.all = true;
  }

  paint(text) {
    const s = { ...this.style }, groups = text.split(";").slice(0, MAX_ARGS), byte = (x) => Math.min(255, Math.max(0, parseInt(x, 10) || 0));
    for (let i = 0; i < groups.length; i++) {
      const sub = groups[i].split(":"), v = parseInt(sub[0], 10) || 0;
      if (v === 0) Object.assign(s, PLAIN);
      else if (v === 1) s.bold = true;
      else if (v === 2) s.dim = true;
      else if (v === 22) s.bold = s.dim = false;
      else if (v === 3 || v === 23) s.italic = v === 3;
      else if (v === 4) s.under = sub[1] !== "0";
      else if (v === 21 || v === 24) s.under = v === 21;
      else if (v === 7 || v === 27) s.back = v === 7;
      else if (v === 8 || v === 28) s.hide = v === 8;
      else if (v === 9 || v === 29) s.strike = v === 9;
      else if (v >= 30 && v <= 37) s.fg = v - 30;
      else if (v >= 90 && v <= 97) s.fg = v - 82;
      else if (v === 39) s.fg = -1;
      else if (v >= 40 && v <= 47) s.bg = v - 40;
      else if (v >= 100 && v <= 107) s.bg = v - 92;
      else if (v === 49) s.bg = -1;
      else if (v === 38 || v === 48) {
        const apart = sub.length === 1, from = apart ? groups.slice(i + 1, i + 5) : sub.slice(1), k = v === 38 ? "fg" : "bg";
        if (from[0] === "5") { s[k] = byte(from[1]); if (apart) i += 2; } else if (from[0] === "2") {
          const c = apart ? from.slice(1, 4) : from.slice(-3);
          s[k] = 0x1000000 + (byte(c[0]) << 16 | byte(c[1]) << 8 | byte(c[2]));
          if (apart) i += 4;
        }
      }
    }
    this.style = Object.freeze(s);
  }

  /** Lines are not cut again: on a serial port nobody inside knows that the size changed. */
  resize(cols, rows) {
    if (cols === this.cols && rows === this.rows) return;
    let less = this.rows - rows;
    // The empty ones below the cursor go first; then those above become history.
    for (; less > 0 && this.y < this.rows - 1 && !this.lines.at(-1).cells.length; less--) { this.lines.pop(); this.rows--; }
    if (less > 0) this.y = Math.max(0, this.y - less);
    if (less < 0) {
      const back = this.other ? 0 : Math.min(-less, this.base);
      this.y += back;
      for (let i = back; i < -less; i++) this.lines.push(this.line());
    }
    this.cols = cols; this.rows = rows;
    this.x = Math.min(this.x, cols - 1); this.y = Math.min(this.y, rows - 1);
    [this.top, this.bottom, this.wrapNext] = [0, rows - 1, false];
    this.all = true;
  }

  text(i) { return this.lines[i].cells.map((k) => k.c).join("").trimEnd(); }
}
