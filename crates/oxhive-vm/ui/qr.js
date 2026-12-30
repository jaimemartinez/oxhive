// Draws a QR code (ISO/IEC 18004) with bytes inside: only what a WireGuard file and the key of a second factor need, so that their
// secret does not go through a library or a service of somebody else.

import { svg } from "./lib.js";

/** By version, for the correction level M: check bytes of each block, and how many blocks. */
const CHECK = [0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28];
const BLOCKS = [0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49];

/** Modules for data, without the patterns. */
function room(v) {
  let n = (16 * v + 128) * v + 64;
  if (v > 1) { const a = Math.floor(v / 7) + 2; n -= (25 * a - 10) * a - 55; if (v > 6) n -= 36; }
  return n;
}
const space = (v) => (room(v) >> 3) - CHECK[v] * BLOCKS[v];

function times(a, b) {
  let r = 0;
  for (let i = 7; i >= 0; i--) r = ((r << 1) ^ ((r >> 7) * 0x11d)) ^ (((b >> i) & 1) * a);
  return r;
}
function divisor(n) {
  const d = [...Array(n - 1).fill(0), 1];
  for (let i = 0, root = 1; i < n; i++, root = times(root, 2)) for (let j = 0; j < n; j++) d[j] = times(d[j], root) ^ (d[j + 1] ?? 0);
  return d;
}
function rest(data, div) {
  const r = div.map(() => 0);
  for (const b of data) { const f = b ^ r.shift(); r.push(0); div.forEach((c, i) => { r[i] ^= times(c, f); }); }
  return r;
}

function words(bytes, v) {
  const bits = [], put = (n, len) => { for (let i = len - 1; i >= 0; i--) bits.push((n >> i) & 1); };
  put(4, 4); put(bytes.length, v < 10 ? 8 : 16); bytes.forEach((b) => put(b, 8));
  const total = space(v) * 8;
  put(0, Math.min(4, total - bits.length)); put(0, (8 - (bits.length % 8)) % 8);
  const data = [];
  for (let i = 0; i < bits.length; i += 8) data.push(parseInt(bits.slice(i, i + 8).join(""), 2));
  for (let p = 0xec; data.length < total / 8; p ^= 0xec ^ 0x11) data.push(p);
  // The last blocks have one byte more when they are not all the same.
  const all = room(v) >> 3, n = BLOCKS[v], short = n - (all % n), size = Math.floor(all / n) - CHECK[v], div = divisor(CHECK[v]);
  const parts = [];
  for (let i = 0, at = 0; i < n; i++) { const len = size + (i >= short); parts.push(data.slice(at, at + len)); at += len; }
  const checks = parts.map((p) => rest(p, div)), out = [];
  for (let i = 0; i <= size; i++) for (const p of parts) if (i < p.length) out.push(p[i]);
  for (let i = 0; i < CHECK[v]; i++) for (const c of checks) out.push(c[i]);
  return out;
}

const MASKS = [(x, y) => (x + y) % 2, (x, y) => y % 2, (x) => x % 3, (x, y) => (x + y) % 3, (x, y) => (Math.floor(x / 3) + Math.floor(y / 2)) % 2,
  (x, y) => ((x * y) % 2) + ((x * y) % 3), (x, y) => (((x * y) % 2) + ((x * y) % 3)) % 2, (x, y) => (((x + y) % 2) + ((x * y) % 3)) % 2];

/** How hard it is to read, as the standard counts it. */
function cost(m) {
  const n = m.length;
  let c = 0, dark = 0;
  for (const at of [(i, j) => m[i][j], (i, j) => m[j][i]]) for (let i = 0; i < n; i++) {
    const line = Array.from({ length: n }, (_, j) => +at(i, j)).join("");
    for (const run of line.match(/0+|1+/g)) if (run.length >= 5) c += run.length - 2;
    for (const p of ["10111010000", "00001011101"]) for (let k = line.indexOf(p); k >= 0; k = line.indexOf(p, k + 1)) c += 40;
  }
  for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) {
    dark += +m[y][x];
    if (x && y && m[y][x] === m[y - 1][x] && m[y][x] === m[y][x - 1] && m[y][x] === m[y - 1][x - 1]) c += 3;
  }
  return c + Math.floor(Math.abs((dark * 20) / (n * n) - 10)) * 10;
}

/** Rows of true for the dark modules. */
export function matrix(text) {
  const bytes = [...new TextEncoder().encode(text)];
  const v = CHECK.findIndex((_, i) => i && bytes.length + (i < 10 ? 2 : 3) <= space(i));
  if (v < 0) throw new Error("It is too long for a QR code");
  const n = 17 + 4 * v, m = Array.from({ length: n }, () => Array(n).fill(false)), fixed = m.map((r) => r.slice());
  const set = (x, y, on) => { if (x >= 0 && y >= 0 && x < n && y < n) { m[y][x] = Boolean(on); fixed[y][x] = true; } };
  for (let i = 0; i < n; i++) { set(6, i, i % 2 === 0); set(i, 6, i % 2 === 0); }
  for (const [cx, cy] of [[3, 3], [n - 4, 3], [3, n - 4]]) for (let dy = -4; dy <= 4; dy++) for (let dx = -4; dx <= 4; dx++) {
    const d = Math.max(Math.abs(dx), Math.abs(dy));
    set(cx + dx, cy + dy, d !== 2 && d !== 4);
  }
  if (v > 1) {
    const k = Math.floor(v / 7) + 2, step = v === 32 ? 26 : Math.ceil((n - 13) / (k * 2 - 2)) * 2;
    const at = [6, ...Array.from({ length: k - 1 }, (_, i) => n - 7 - (k - 2 - i) * step)];
    at.forEach((x, i) => at.forEach((y, j) => {
      if ((!i && !j) || (!i && j === k - 1) || (i === k - 1 && !j)) return;
      for (let dy = -2; dy <= 2; dy++) for (let dx = -2; dx <= 2; dx++) set(x + dx, y + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
    }));
  }
  if (v > 6) {
    let r = v;
    for (let i = 0; i < 12; i++) r = (r << 1) ^ ((r >> 11) * 0x1f25);
    const bits = (v << 12) | r;
    for (let i = 0; i < 18; i++) { const a = n - 11 + (i % 3), b = Math.floor(i / 3), on = (bits >> i) & 1; set(a, b, on); set(b, a, on); }
  }
  const format = (mask) => {
    // Level M is 0.
    let r = mask;
    for (let i = 0; i < 10; i++) r = (r << 1) ^ ((r >> 9) * 0x537);
    const bits = ((mask << 10) | r) ^ 0x5412, bit = (i) => (bits >> i) & 1;
    for (let i = 0; i < 6; i++) set(8, i, bit(i));
    set(8, 7, bit(6)); set(8, 8, bit(7)); set(7, 8, bit(8));
    for (let i = 9; i < 15; i++) set(14 - i, 8, bit(i));
    for (let i = 0; i < 8; i++) set(n - 1 - i, 8, bit(i));
    for (let i = 8; i < 15; i++) set(8, n - 15 + i, bit(i));
    set(8, n - 8, true);
  };
  format(0);
  const data = words(bytes, v);
  let i = 0;
  for (let right = n - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let k = 0; k < n; k++) for (const x of [right, right - 1]) {
      const y = ((right + 1) & 2) === 0 ? n - 1 - k : k;
      if (!fixed[y][x] && i < data.length * 8) { m[y][x] = ((data[i >> 3] >> (7 - (i & 7))) & 1) === 1; i++; }
    }
  }
  const flip = (mask) => { for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) if (!fixed[y][x] && MASKS[mask](x, y) === 0) m[y][x] = !m[y][x]; };
  let best = 0, least = Infinity;
  for (let k = 0; k < 8; k++) { flip(k); format(k); const c = cost(m); if (c < least) [best, least] = [k, c]; flip(k); }
  flip(best); format(best);
  return m;
}

/** Always dark on white, with its margin: many cameras do not read it the other way round. */
export function qr(text, label) {
  const m = matrix(text), n = m.length + 8;
  const d = m.flatMap((row, y) => row.map((on, x) => (on ? `M${x + 4} ${y + 4}h1v1h-1z` : ""))).join("");
  const el = svg("svg", { viewBox: `0 0 ${n} ${n}`, role: "img", "aria-label": label, "shape-rendering": "crispEdges" },
    svg("rect", { width: n, height: n, fill: "#fff" }), svg("path", { d, fill: "#000" }));
  // Not as an attribute, which the page does not accept.
  Object.assign(el.style, { display: "block", width: "100%", maxWidth: "340px", margin: "0 auto" });
  return el;
}
