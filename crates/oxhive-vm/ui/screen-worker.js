// The connection of the screen of one machine, and its drawing. In a worker, so that whatever the
// page is doing does not hold up the picture, nor the picture the page.
//
// What arrives comes from the node and, through it, from other nodes: each number is checked before
// it is used. The format is in src/screen/encode.rs.

const MAX_SIDE = 8192, MAX_POINTS = 5120 * 5120, MAX_ORDERS = 160e6;

/** Reads numbers and never past the end. */
class Bytes {
  constructor(b) { this.b = b; this.at = 0; }
  get left() { return this.b.length - this.at; }
  take(n) {
    if (!(n >= 0) || n > this.left) throw new Error("It is cut short");
    this.at += n;
    return this.b.subarray(this.at - n, this.at);
  }
  u8() { return this.take(1)[0]; }
  u16() { const b = this.take(2); return b[0] | b[1] << 8; }
  u32() { const b = this.take(4); return (b[0] | b[1] << 8 | b[2] << 16 | b[3] << 24) >>> 0; }
}

async function inflate(bytes) {
  const out = [], s = new DecompressionStream("deflate-raw");
  const w = s.writable.getWriter();
  w.write(bytes).catch(() => {});
  w.close().catch(() => {});
  let n = 0;
  for (const r = s.readable.getReader(); ;) {
    const { value, done } = await r.read();
    if (done) break;
    n += value.length;
    if (n > MAX_ORDERS) { r.cancel().catch(() => {}); throw new Error("It is too long"); }
    out.push(value);
  }
  if (out.length === 1) return out[0];
  const all = new Uint8Array(n);
  let at = 0;
  for (const p of out) { all.set(p, at); at += p.length; }
  return all;
}

const little = new Uint8Array(new Uint32Array([1]).buffer)[0] === 1;
const colour = little ? (r, g, b) => (0xff000000 | b << 16 | g << 8 | r) >>> 0 : (r, g, b) => (r << 24 | g << 16 | b << 8 | 0xff) >>> 0;

/** Points of one order, except copies and images. */
export function points(kind, o, w, h) {
  const px = new Uint32Array(w * h);
  if (kind === 80) { // P
    const n = o.u8() + 1, c = o.take(3 * n), table = new Uint32Array(256);
    for (let i = 0; i < n; i++) table[i] = colour(c[3 * i], c[3 * i + 1], c[3 * i + 2]);
    const bits = n <= 2 ? 1 : n <= 4 ? 2 : n <= 16 ? 4 : 8, line = Math.ceil(w * bits / 8), all = o.take(line * h), mask = (1 << bits) - 1;
    if (bits === 8) for (let i = 0; i < px.length; i++) px[i] = table[all[i]];
    else {
      for (let y = 0, i = 0; y < h; y++) {
        let at = y * line, left = 0, b = 0;
        for (let x = 0; x < w; x++) {
          if (!left) { b = all[at++]; left = 8; }
          left -= bits;
          px[i++] = table[b >> left & mask];
        }
      }
    }
  } else if (kind === 82) { // R
    const all = o.take(3 * w * h);
    for (let y = 0, i = 0, k = 0; y < h; y++) {
      let r = 0, g = 0, b = 0;
      for (let x = 0; x < w; x++, k += 3) {
        r = r + all[k] & 255; g = g + all[k + 1] & 255; b = b + all[k + 2] & 255;
        px[i++] = colour(r, g, b);
      }
    }
  } else throw new Error("It is not understood");
  return px;
}

/** A picture as a list of steps, with the images already decoded, to draw them all at once. */
export async function parse(data) {
  const m = new Bytes(data);
  m.u8();
  const number = m.u32(), w = m.u16(), h = m.u16(), length = m.u32();
  if (!w || !h || w > MAX_SIDE || h > MAX_SIDE || w * h > MAX_POINTS) throw new Error("Strange size");
  const o = new Bytes(await inflate(m.take(length))), steps = [], images = [];
  let drawn = 0;
  while (o.left) {
    const kind = o.u8(), x = o.u16(), y = o.u16(), rw = o.u16(), rh = o.u16();
    if (!rw || !rh || x + rw > w || y + rh > h) throw new Error("It falls outside");
    // Each point once, plus once for what moved: more is somebody trying to keep it busy.
    drawn += rw * rh;
    if (drawn > 4 * w * h) throw new Error("It is too much");
    const s = { kind, x, y, w: rw, h: rh };
    if (kind === 67) { // C
      s.sx = o.u16(); s.sy = o.u16();
      if (s.sx + rw > w || s.sy + rh > h) throw new Error("It falls outside");
    } else if (kind === 70) { // F
      const c = o.take(3);
      s.fill = `rgb(${c[0]} ${c[1]} ${c[2]})`;
    } else if (kind === 74) { // J
      const bytes = m.take(o.u32());
      images.push(createImageBitmap(new Blob([bytes], { type: "image/jpeg" })).then((i) => {
        // One that says to be larger than its place would only waste memory.
        if (i.width !== rw || i.height !== rh) { i.close(); throw new Error("Strange size"); }
        s.image = i;
      }));
    } else s.data = new ImageData(new Uint8ClampedArray(points(kind, o, rw, rh).buffer), rw, rh);
    steps.push(s);
  }
  await Promise.all(images);
  return { number, w, h, steps };
}

export function draw(canvas, ctx, { w, h, steps }) {
  if (canvas.width !== w || canvas.height !== h) {
    canvas.width = w;
    canvas.height = h;
    ctx.fillStyle = "#000";
    ctx.fillRect(0, 0, w, h);
  }
  for (const s of steps) {
    // To draw a canvas on itself copies all of it first.
    if (s.kind === 67) ctx.putImageData(ctx.getImageData(s.sx, s.sy, s.w, s.h), s.x, s.y);
    else if (s.fill) { ctx.fillStyle = s.fill; ctx.fillRect(s.x, s.y, s.w, s.h); }
    else if (s.image) { ctx.drawImage(s.image, s.x, s.y); s.image.close(); }
    else ctx.putImageData(s.data, s.x, s.y);
  }
}

export function shape(data) {
  const m = new Bytes(data);
  m.u8();
  const x = m.u16(), y = m.u16(), w = m.u16(), h = m.u16();
  if (!w || !h) return { hidden: true };
  if (w > 256 || h > 256) throw new Error("Strange size");
  return { x, y, w, h, rgba: new Uint8ClampedArray(m.take(4 * w * h)) };
}

const STEPS = [7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066,
  2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767];
const NEXT = [-1, -1, -1, -1, 2, 4, 6, 8];
/** Both sides of 20 ms, from -1 to 1. See src/screen/sound.rs. */
export function sound(b) {
  const PIECE = 960, half = 3 + PIECE / 2;
  if (b.length !== 1 + 2 * half) throw new Error("Strange sound");
  return [0, 1].map((side) => {
    const o = 1 + side * half, out = new Float32Array(PIECE);
    let level = (b[o] | b[o + 1] << 8) << 16 >> 16, i = Math.min(88, b[o + 2]);
    for (let n = 0; n < PIECE; n++) {
      const code = b[o + 3 + (n >> 1)] >> (n % 2 * 4) & 15, step = STEPS[i];
      const moved = (step >> 3) + (code & 4 ? step : 0) + (code & 2 ? step >> 1 : 0) + (code & 1 ? step >> 2 : 0);
      level = Math.max(-32768, Math.min(32767, code & 8 ? level - moved : level + moved));
      i = Math.max(0, Math.min(88, i + NEXT[code & 7]));
      out[n] = level / 32768;
    }
    return out;
  });
}

// ---- The connection ----

if (typeof WorkerGlobalScope !== "undefined" && self instanceof WorkerGlobalScope) {
  let canvas, ctx, ws, url, tries = 0, wanted = false, timer, size = "", mine = 0;
  const say = (t, more = {}, move = []) => postMessage({ t, ...more }, move);
  const open = () => ws?.readyState === WebSocket.OPEN;
  const send = (m) => { if (open()) ws.send(m); };
  // One after the other: a picture is made over the one before.
  let line = Promise.resolve();

  function connect() {
    clearTimeout(timer);
    if (!wanted || ws) return;
    const s = ws = new WebSocket(url), turn = ++mine;
    s.binaryType = "arraybuffer";
    let first = true;
    const wrong = () => { s.close(); };
    const watch = setTimeout(() => { if (s.readyState === WebSocket.CONNECTING) s.close(); }, 10000);
    s.onopen = () => { clearTimeout(watch); say("open"); };
    s.onmessage = (e) => {
      if (typeof e.data === "string") {
        let m;
        try { m = JSON.parse(e.data); } catch { return wrong(); }
        if (m && typeof m === "object" && typeof m.t === "string") say("said", { m });
        return;
      }
      const b = new Uint8Array(e.data);
      line = line.then(async () => {
        if (turn !== mine) return;
        if (b[0] === 1) {
          const p = await parse(b);
          if (turn !== mine) return;
          draw(canvas, ctx, p);
          const n = p.number;
          s.readyState === WebSocket.OPEN && s.send(new Uint8Array([4, n, n >> 8, n >> 16, n >> 24]));
          tries = 0;
          const now = `${p.w} ${p.h}`;
          // Safari 18 may leave black a canvas whose first picture came too soon: the same picture is given again.
          if (first || now !== size) for (const ms of [200, 1500]) setTimeout(() => ctx.drawImage(canvas, 0, 0), ms);
          if (first || now !== size) { first = false; size = now; say("size", { w: p.w, h: p.h }); }
          say("drawn", { bytes: b.length, number: n });
        } else if (b[0] === 2) {
          const p = shape(b);
          if (p.hidden) return say("pointer", { hidden: true });
          const c = new OffscreenCanvas(p.w, p.h);
          c.getContext("2d").putImageData(new ImageData(p.rgba, p.w, p.h), 0, 0);
          say("pointer", { x: p.x, y: p.y, blob: await c.convertToBlob() });
        } else if (b[0] === 3) say("pointer", {});
        else if (b[0] === 8) say("piece", { b }, [b.buffer]);
        else if (b[0] === 7) { const p = sound(b); say("sound", { sides: p }, p.map((x) => x.buffer)); }
      }).catch((err) => { say("wrong", { why: err.message }); wrong(); });
    };
    s.onclose = () => {
      clearTimeout(watch);
      if (ws !== s) return;
      ws = undefined;
      mine++;
      say("closed", { next: wanted });
      // At once the first time, and then with more patience.
      if (wanted) timer = setTimeout(connect, Math.min(2000, 250 * 2 ** tries++) * (0.8 + Math.random() * 0.4));
    };
  }

  onmessage = ({ data: d }) => {
    if (d instanceof ArrayBuffer) return send(d);
    if (d.t === "canvas") {
      canvas = d.canvas;
      // It is read to move parts of it, and written point by point: better without the graphics card.
      ctx = canvas.getContext("2d", { alpha: false, desynchronized: true, willReadFrequently: true });
      url = d.url;
    } else if (d.t === "on") { wanted = true; tries = 0; connect(); }
    else if (d.t === "off") { wanted = false; clearTimeout(timer); const s = ws; ws = undefined; mine++; s?.close(); }
    else if (d.t === "retry") { tries = 0; connect(); }
    else if (d.t === "say") send(JSON.stringify(d.m));
    else if (d.t === "photo") canvas.convertToBlob().then((blob) => say("photo", { blob }), () => say("photo", {}));
  };
}
