// Where each piece of the map goes, and its drawing. The same pieces give always the same places: nothing is moved about to find
// a better one. Each network has one lane, as the wires of a cabinet: whoever is on it comes to its lane, and lines never go aslant.
// It knows nothing of the page either: `measure` says how wide a text is, and `svg` makes the nodes.

/** All in letters of the page (rem). */
const PAD = 0.5, TITLE = 1.25, LINE = 1.0625, GAP = 0.5, HEAD = 1.75, INDENT = 0.875, MARK = 1.125, LEAST = 11, MOST = 21, LANE = 0.4375, SIDE = 1;

/** The text in lines that fit, `most` at the most. A word that is longer than a line is cut. */
export function wrap(text, width, measure, most = 3) {
  const out = [];
  let line = "";
  for (const word of text.split(" ")) {
    if (line && measure(`${line} ${word}`) > width) { out.push(line); line = word; } else line = line ? `${line} ${word}` : word;
  }
  out.push(line);
  if (out.length > most) out.splice(most - 1, out.length, out.slice(most - 1).join(" "));
  return out.map((l) => cut(l, width, measure));
}
export function cut(text, width, measure) {
  if (measure(text) <= width) return text;
  let [from, to] = [0, text.length];
  while (from < to) { const mid = (from + to + 1) >> 1; if (measure(`${text.slice(0, mid)}…`) <= width) from = mid; else to = mid - 1; }
  return `${text.slice(0, from).trimEnd()}…`;
}

/**
 * `scene` is what `summary` or `path` give. Null if it does not fit in `width`: then it is read as a list.
 * `em` is a letter of the page in pixels, and `tall` the least that a piece measures, and `spot` a fault that can be pressed.
 */
export function arrange(scene, { width, em, measure, tall = 0, spot = tall, talks = [] }) {
  const cols = scene.columns, at = new Map();
  cols.forEach((c, i) => c.items.forEach((item) => at.set(item.key, i)));
  const links = scene.links.filter((l) => at.get(l.to) - at.get(l.from) === 1), hub = Math.max(0, cols.findIndex((c) => c.title === "Networks"));
  const hubOf = (l) => (at.get(l.to) === hub ? l.to : l.from);
  const lanes = cols.slice(1).map((_, i) => { const used = new Set(links.filter((l) => at.get(l.from) === i).map(hubOf)); return cols[hub].items.map((x) => x.key).filter((k) => used.has(k)); });
  const talking = talks.filter((t) => at.has(t.a) && at.has(t.b)), side = talking.length ? 4 * em : 0;
  const pitch = lanes.map((l) => (l.length > 1 ? Math.min(LANE * em, (7 * em) / l.length) : 0)), need = lanes.map((l, i) => 2 * SIDE * em + pitch[i] * Math.max(0, l.length - 1));
  const free = width - side - need.reduce((a, b) => a + b, 0) - 2, wide = Math.min(MOST * em, Math.floor(free / cols.length));
  if (wide < LEAST * em) return null;
  const gutter = need.map((n) => n + Math.min(5 * em, Math.max(0, (free - wide * cols.length) / Math.max(1, need.length)))), boxes = new Map(), heads = [];
  let x = 1, high = 0;
  cols.forEach((c, i) => {
    let y = HEAD * em;
    heads.push({ text: c.title, x, y: 1.0625 * em });
    const deep = new Map();
    for (const item of c.items) {
      const depth = deep.has(item.parent) ? deep.get(item.parent) + 1 : 0, left = x + depth * INDENT * em, w = wide - depth * INDENT * em, room = w - (2 * PAD + MARK) * em;
      deep.set(item.key, depth);
      const words = [], word = item.word ? measure(item.word, "line") + 0.5 * em : 0;
      let h = PAD * em;
      words.push({ kind: "title", text: cut(item.title, room - MARK * em - word, (t) => measure(t, "title")), x: left + (PAD + 2 * MARK) * em, y: y + h + 0.9375 * em });
      if (item.word) words.push({ kind: "word", text: item.word, x: left + w - PAD * em, y: y + h + 0.9375 * em });
      h += TITLE * em;
      for (const line of item.lines) { words.push({ kind: item.left && line === item.lines.at(-1) ? `line ${item.left}` : "line", text: cut(line, room, (t) => measure(t, "line")), x: left + (PAD + MARK) * em, y: y + h + 0.75 * em }); h += LINE * em; }
      const faults = (item.faults ?? []).map((f) => {
        const from = y + h, lines = wrap(f.text, room, (t) => measure(t, "line"));
        // What can be pressed by itself has the height that a finger needs, with its text in the middle.
        const tallest = Math.max(lines.length * LINE * em, f.key && f.key !== item.key ? spot : 0), first = from + (tallest - lines.length * LINE * em) / 2;
        const rows = lines.map((text, n) => ({ text, x: left + (PAD + MARK) * em, y: first + (0.75 + n * LINE) * em }));
        h += tallest + 0.125 * em;
        return { key: f.key !== item.key ? f.key : undefined, text: f.text, rows, x: left, y: from, w, h: tallest };
      });
      if (item.more > 0) { words.push({ kind: "line", text: `${item.more.toLocaleString("en")} more with a fault`, x: left + (PAD + MARK) * em, y: y + h + 0.75 * em }); h += LINE * em; }
      h = Math.max(h + PAD * em, tall);
      boxes.set(item.key, { item, col: i, depth, x: left, y, w, h, words, faults, anchor: y + (PAD + TITLE / 2) * em, up: depth ? boxes.get(item.parent) : null });
      y += h + GAP * em;
    }
    high = Math.max(high, y);
    x += wide + (gutter[i] ?? 0);
  });
  const wires = links.map((l) => {
    const a = boxes.get(l.from), b = boxes.get(l.to), i = a.col, all = lanes[i], from = a.x + a.w, to = b.x, n = all.indexOf(hubOf(l));
    const mid = Math.round(from + (to - from - pitch[i] * (all.length - 1)) / 2 + pitch[i] * (all.length - 1 - n)), [p, q] = [Math.round(a.anchor), Math.round(b.anchor)];
    return { ...l, d: p === q ? `M${from} ${p}H${to}` : `M${from} ${p}H${mid}V${q}H${to}`, lane: mid, from: l.from, to: l.to };
  });
  const arcs = talking.map((t, i) => {
    const a = boxes.get(t.a), b = boxes.get(t.b), out = Math.max(a.x + a.w, b.x + b.w), far = out + (0.75 + (3 * ((i % 8) + 1)) / 8) * em, [p, q] = [a.anchor + 0.25 * em, b.anchor + 0.25 * em].map(Math.round);
    return { ...t, d: `M${a.x + a.w} ${p}H${far.toFixed(1)}V${q}H${b.x + b.w}` };
  });
  return { width, height: Math.ceil(high), em, heads, boxes: [...boxes.values()], wires, arcs };
}

// ---- The nodes ----

/** The same shapes as the rest of the page: the form says it, and the colour only helps. */
const SIGN = {
  ok: "M-3.5 0a3.5 3.5 0 107 0 3.5 3.5 0 10-7 0z", off: "M-3 0a3 3 0 106 0 3 3 0 10-6 0z", paused: "M-3 -3.5h2v7h-2zM1 -3.5h2v7h-2z",
  bad: "M0 -4.5L4.5 0 0 4.5-4.5 0z", warn: "M0 -4.2L4.6 3.8H-4.6z", unknown: "M-3 0a3 3 0 106 0 3 3 0 10-6 0z",
};
const STATES = { ok: "", off: "off", paused: "paused", bad: "with a fault", warn: "look at it", unknown: "not known" };

/** All that a piece says, for whoever does not see it. */
export const spoken = (item, joined = []) => [item.title, item.word || STATES[item.state], ...item.lines, ...(item.faults ?? []).map((f) => f.text), item.more > 0 && `${item.more} more with a fault`, joined.length && `Joined to ${joined.join(", ")}`].filter(Boolean).join(". ");

/** What each piece is joined to, by its name. */
export function neighbours(scene) {
  const name = new Map(scene.columns.flatMap((c) => c.items.map((i) => [i.key, i.title]))), all = new Map();
  for (const l of scene.links) for (const [a, b] of [[l.from, l.to], [l.to, l.from]]) if (name.has(a) && name.has(b)) { if (!all.has(a)) all.set(a, []); all.get(a).push(name.get(b)); }
  return all;
}

/** `href` gives the address of a piece, and `act` does what a group of the drawing itself does. */
export function picture(scene, plan, { svg, glyph, href, act }) {
  const { em } = plan, joined = neighbours(scene), size = em / 16;
  const text = (w, cls) => svg("text", { x: w.x.toFixed(1), y: w.y.toFixed(1), class: cls, ...(w.kind === "word" ? { "text-anchor": "end" } : {}) }, w.text);
  const wire = (w) => svg("path", { d: w.d, class: `wire${w.bad ? " bad" : ""}`, "data-key": `${w.from} ${w.to}`, "data-from": w.from, "data-to": w.to });
  const one = (b) => {
    const { item } = b, cy = b.y + (PAD + TITLE / 2) * em, x = b.x + (PAD + 0.25) * em;
    const inner = [
      svg("rect", { x: b.x, y: b.y, width: b.w, height: b.h, rx: 6 }),
      ...(item.group ? [svg("path", { class: "stack", d: `M${b.x + 6} ${b.y + b.h + 2.5}H${b.x + b.w - 6}` })] : []),
      svg("path", { d: SIGN[item.state] ?? SIGN.unknown, class: `sign ${item.state}`, transform: `translate(${x.toFixed(1)} ${cy.toFixed(1)}) scale(${size.toFixed(3)})` }),
      svg("path", { d: glyph(item.kind), class: "glyph", transform: `translate(${(b.x + (PAD + MARK - 0.125) * em).toFixed(1)} ${(cy - 7 * size).toFixed(1)}) scale(${(size * 0.875).toFixed(3)})` }),
      ...b.words.map((w) => text(w, w.kind)),
    ];
    const label = spoken(item, joined.get(item.key)), focus = item.key === scene.focus;
    const main = item.act ? svg("g", { role: "button", tabindex: "0", "aria-label": label, "aria-expanded": String(Boolean(item.open)), class: "piece", "data-act": item.act, "data-of": item.key }, ...inner)
      : svg("a", { href: href(item.key), "aria-label": label, class: "piece", "data-of": item.key, ...(focus ? { "aria-current": "true" } : {}) }, ...inner);
    if (item.act) { main.addEventListener("click", () => act(item)); main.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); act(item); } }); }
    const said = b.faults.map((f) => {
      const parts = [svg("rect", { x: f.x + 2, y: f.y, width: f.w - 4, height: f.h, class: "spot" }), svg("path", { d: SIGN.bad, class: "sign bad", transform: `translate(${x.toFixed(1)} ${(f.rows[0].y - 0.3125 * em).toFixed(1)}) scale(${(size * 0.75).toFixed(3)})` }), ...f.rows.map((r) => text(r, "line bad"))];
      return f.key ? svg("a", { href: href(f.key), class: "fault", "aria-label": f.text }, ...parts) : svg("g", { class: "fault", "aria-hidden": "true" }, ...parts);
    });
    const up = b.up && svg("path", { class: "within", d: `M${(b.up.x + 0.4375 * em).toFixed(1)} ${b.up.y + b.up.h}V${cy.toFixed(1)}H${b.x}` });
    return svg("g", { "data-key": item.key, class: `at ${item.state}${item.left ? ` left-${item.left}` : ""}` }, ...(up ? [up] : []), main, ...said);
  };
  // What fails is over the rest.
  const wires = [...plan.wires].sort((a, b) => Boolean(a.bad) - Boolean(b.bad)).map(wire);
  return [svg("g", { "data-key": "heads", "aria-hidden": "true" }, ...plan.heads.map((t) => svg("text", { x: t.x, y: t.y, class: "head" }, t.text))),
    svg("g", { "data-key": "wires", "aria-hidden": "true" }, ...wires),
    svg("g", { "data-key": "arcs", "aria-hidden": "true" }, ...plan.arcs.map((a) => svg("path", { d: a.d, class: "talk", "data-key": `${a.a} ${a.b}`, "data-from": a.a, "data-to": a.b }))),
    ...plan.boxes.map(one)];
}
