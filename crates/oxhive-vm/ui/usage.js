// What a machine or a node used over an hour, a day, a week, a month or a year. Four charts with
// one cursor. The line is the average of each stretch of time and the band reaches its highest.

import { api, btn, bytes, h, pct, redraw, save, saved, svg, usedOf } from "./lib.js";

const RANGES = [["hour", "Hour"], ["day", "Day"], ["week", "Week"], ["month", "Month"], ["year", "Year"]];
/** How many points make a row of the table: 5 minutes, an hour, 6 hours, a day and a week. */
const ROW = { hour: 30, day: 60, week: 36, month: 48, year: 7 };
const W = 1000, H = 100;


// ---- Words ----

const speed = (n) => `${bytes(n)}/s`;
const ms = (n) => `${n.toLocaleString("en", { maximumFractionDigits: n < 10 ? 1 : 0 })} ms`;
const finer = (n) => (n < 10 && n > 0 ? `${n.toFixed(1)}%` : pct(n));
const time = (s, o) => new Date(s * 1000).toLocaleString("en", { hour12: false, ...o });
const stretch = (s) => (s < 60 ? `${s} seconds` : s === 60 ? "minute" : s < 3600 ? `${s / 60} minutes` : s === 3600 ? "hour" : s < 86400 ? `${s / 3600} hours` : s === 86400 ? "day" : `${s / 86400} days`);

/** When a point was, as exactly as it is known. */
function when(data, i) {
  const at = data.from + i * data.step;
  if (data.step < 60) return time(at, { hour: "2-digit", minute: "2-digit", second: "2-digit" });
  const day = time(at, { weekday: "short", day: "numeric", month: "short", ...(data.range === "year" && { year: "numeric" }) }), clock = (s) => time(s, { hour: "2-digit", minute: "2-digit" });
  if (data.step === 86400) return `${day}, ${clock(at)}, and the 24 hours after it`;
  return data.step === 60 ? `${day}, ${clock(at)}` : `${day}, ${clock(at)} to ${clock(at + data.step)}`;
}

/** Marks at round times of the clock of whoever looks. */
function marks(data) {
  const end = data.from + data.count * data.step, d = new Date(data.from * 1000), out = [];
  const next = {
    hour: () => d.setMinutes(d.getMinutes() + 15 - (d.getMinutes() % 15), 0, 0),
    day: () => d.setHours(d.getHours() + 6 - (d.getHours() % 6), 0, 0, 0),
    week: () => d.setHours(24, 0, 0, 0),
    month: () => { d.setHours(24, 0, 0, 0); while (d.getDay() !== 1) d.setDate(d.getDate() + 1); },
    year: () => { d.setHours(0, 0, 0, 0); d.setMonth(d.getMonth() + 3 - (d.getMonth() % 3), 1); },
  }[data.range];
  const text = { hour: { hour: "2-digit", minute: "2-digit" }, day: { hour: "2-digit", minute: "2-digit" }, week: { weekday: "short" }, month: { day: "numeric", month: "short" }, year: { month: "short" } }[data.range];
  for (next(); d / 1000 < end; next()) out.push([(d / 1000 - data.from) / (end - data.from), time(d / 1000, text)]);
  return out;
}

/** The next round number, in the units that `bytes` uses. */
function ceiling(n, unit) {
  let scale = 1;
  while (unit === 1024 && n > 1000 * scale) scale *= 1024;
  while (n > 1000 * scale) scale *= 1000;
  while (unit !== 1024 && n <= scale / 10) scale /= 10;
  return [1, 2, 3, 4, 6, 8, 10, 15, 20, 30, 40, 60, 80, 100, 150, 200, 300, 400, 600, 800, 1000].find((x) => x * scale >= n) * scale;
}

// ---- One chart ----

/** `runs` are the stretches without gaps: what was not measured is left empty, never at zero. */
function runs(values) {
  const out = [];
  values.forEach((v, i) => { if (v !== null) (i && values[i - 1] !== null ? out.at(-1) : out[out.push([]) - 1]).push(i); });
  return out;
}

/** `views`: { name, label, series: [[key, label]], text, unit, top(data) }. With two series the second one goes downwards. */
function plot(title, views, share) {
  let view = views[0], data = null, top = 1, drawn = "";
  const value = h("span", { class: "read" });
  const lines = svg("g", {}), grid = svg("g", {});
  const cross = h("i", { class: "cross", hidden: true }), tip = h("div", { class: "tip", hidden: true }), empty = h("p", { class: "muted", hidden: true });
  // With two series each half says in its corner what it is and how much, so there is no legend to match.
  const keys = h("div");
  function tell(parts) {
    const corner = two() || views.length > 1;
    keys.replaceChildren(...(corner ? shown().map(({ label }, i) => h("span", { class: `key s${i}` }, `${label} `, parts[i] ?? "")) : []));
    value.replaceChildren(...(corner ? [] : [parts[0]].flat().filter(Boolean)));
  }
  const dots = [0, 1].map((i) => h("i", { class: `dot s${i}`, hidden: true }));
  const area = h("div", { class: "plot", tabindex: 0, role: "slider", "aria-orientation": "horizontal" },
    svg("svg", { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none", "aria-hidden": "true" }, grid, lines), keys, cross, ...dots, tip, empty);
  const axis = h("div", { class: "axis", "aria-hidden": "true" }), times = h("div", { class: "ticks", "aria-hidden": "true" });
  const tabs = views.length > 1 && h("span", { class: "tabs", role: "group", "aria-label": `${title}: what to show` }, views.map((v) => btn(v.label, () => { view = v; mark(); draw(true); share.show(); }, "plain", { "data-view": v.name })));
  const mark = () => tabs && [...tabs.children].forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.view === view.name)));
  mark();

  const shown = () => view.series.map(([key, label]) => ({ label, s: data?.series[key] ?? null }));
  const two = () => view.series.length > 1;
  /** From the top, in the hundredths of the drawing. */
  const y = (v, i) => { const part = Math.min(1, v / top); return two() ? (i ? 50 + part * 50 : 50 - part * 50) : 100 - part * 100; };
  const x = (i) => ((i + .5) / data.count) * W;

  function draw(force) {
    const key = data && `${data.range} ${data.from} ${data.at} ${view.name} ${view.top?.(data)}`;
    if (!data || (key === drawn && !force)) return;
    drawn = key;
    const all = shown(), highest = Math.max(0, ...all.flatMap(({ s }) => s?.highest ?? []));
    top = view.top?.(data) || ceiling(highest || view.least, view.unit);
    if (highest > top) top = ceiling(highest, view.unit);
    const ticks = marks(data);
    grid.replaceChildren(...[0, 50, 100].map((g) => svg("path", { class: two() && g === 50 ? "grid zero" : "grid", d: `M0 ${g}H${W}` })), ...ticks.map(([at]) => svg("path", { class: "grid", d: `M${(at * W).toFixed(1)} 0V${H}` })));
    times.replaceChildren(...ticks.filter(([at]) => at > .06 && at < .94).map(([at, text]) => { const el = h("span", {}, text); el.style.left = `${at * 100}%`; return el; }));
    axis.replaceChildren(...(two() ? [top, 0, top] : [top, top / 2, 0]).map((v) => h("span", {}, view.text(v))));
    lines.replaceChildren(...all.flatMap(({ s }, i) => {
      if (!s) return [];
      const p = (list, n) => `${x(n).toFixed(1)} ${y(list[n], i).toFixed(2)}`, base = two() ? 50 : 100;
      const line = [], band = [], under = [];
      for (const run of runs(s.average)) {
        const path = run.map((n) => p(s.average, n)).join("L");
        // One alone is a dot: the end of the line is round.
        line.push(`M${path}${run.length === 1 ? "h.01" : ""}`);
        if (run.length === 1) { band.push(`M${p(s.average, run[0])}L${p(s.highest, run[0])}`); continue; }
        band.push(`M${path}L${run.toReversed().map((n) => p(s.highest, n)).join("L")}Z`);
        under.push(`M${x(run[0]).toFixed(1)} ${base}L${path}L${x(run.at(-1)).toFixed(1)} ${base}Z`);
      }
      return [["under", under], ["band", band], ["stroke", line]].map(([name, d]) => svg("path", { class: `${name} s${i}`, d: d.join("") }));
    }));
    empty.hidden = all.some(({ s }) => s);
    empty.replaceChildren(h("span", {}, view.missing?.() ?? "Nothing measured in this time"));
    describe();
  }

  function describe() {
    const parts = shown().map(({ label, s }) => {
      if (!s) return `${label} not measured`;
      const v = s.average.filter((n) => n !== null);
      return `${label} average ${view.text(v.reduce((a, b) => a + b, 0) / v.length)}, highest ${view.text(Math.max(...s.highest.filter((n) => n !== null)))}`;
    });
    area.setAttribute("aria-label", `${title}, last ${data.range}. ${view.average === false ? parts.map((p) => p.replace(/average .*?, /, "")).join(". ") : parts.join(". ")}`);
    area.setAttribute("aria-valuemin", 0);
    area.setAttribute("aria-valuemax", data.count - 1);
  }

  /** `i` is the point under the cursor of all the charts, or null to show how it is now. */
  function show(i, mine) {
    cross.hidden = i === null || !data;
    tip.hidden = cross.hidden || !mine();
    dots.forEach((d) => { d.hidden = true; });
    if (!data) return;
    const words = shown().map(({ s, label }, n) => {
      const a = i === null ? null : s?.average[i] ?? null;
      if (a !== null) {
        dots[n].hidden = false;
        dots[n].style.left = `${x(i) / W * 100}%`;
        dots[n].style.top = `${y(a, n)}%`;
      }
      return [label, a, s?.highest[i] ?? null];
    });
    area.setAttribute("aria-valuenow", i ?? data.count - 1);
    if (i === null) {
      tell(view.now());
      area.setAttribute("aria-valuetext", "Now. Use the left and right arrows to read earlier values");
      return;
    }
    cross.style.left = `${x(i) / W * 100}%`;
    tip.style.left = `${Math.max(16, Math.min(84, x(i) / W * 100))}%`;
    tip.textContent = when(data, i);
    const known = words.filter(([, a]) => a !== null);
    tell(words.map(([, a, high]) => (a === null ? h("span", { class: "muted" }, two() || views.length > 1 ? "not measured" : "Not measured") : [h("b", {}, view.text(a)), h("span", { class: "muted" }, ` to ${view.text(high)}`)])));
    area.setAttribute("aria-valuetext", `${when(data, i)}. ${known.length ? known.map(([label, a, high]) => `${label} ${view.text(a)}, highest ${view.text(high)}`).join(". ") : "Not measured"}`);
  }

  const mine = () => share.from === area;
  area.addEventListener("pointermove", (e) => {
    if (!data) return;
    const r = area.getBoundingClientRect();
    share.move(Math.floor(((e.clientX - r.left) / r.width) * data.count), area);
  });
  area.addEventListener("pointerleave", (e) => { if (e.pointerType === "mouse") share.move(null, area); });
  area.addEventListener("blur", () => share.move(null, area));
  area.addEventListener("keydown", (e) => {
    if (!data) return;
    const last = data.count - 1, at = share.at ?? last + 1, far = Math.round(data.count / 12);
    const to = { ArrowLeft: at - 1, ArrowDown: at - 1, ArrowRight: at + 1, ArrowUp: at + 1, PageDown: at - far, PageUp: at + far, Home: 0, End: last, Escape: null }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    share.move(to, area);
  });
  return {
    el: h("figure", { class: "chart" }, h("figcaption", {}, h("span", { class: "name" }, title), value, tabs),
      h("div", { class: "frame" }, area, axis), times),
    set(d) { data = d; draw(); },
    clear() { data = null; drawn = ""; lines.replaceChildren(); times.replaceChildren(); },
    show: (i) => show(i, mine),
  };
}

// ---- The four of them ----

/** The last time something was measured, other than the space, which is also known of what is off. */
function lastOf(d) {
  let at = -1;
  for (const [key, s] of Object.entries(d.series)) if (key !== "space") at = Math.max(at, s?.average?.findLastIndex((v) => v !== null) ?? -1);
  return at < 0 ? null : d.from + at * d.step;
}

/** `about()` tells how it is now: { cpu, cores, memory, total, machine, cards, agent, linux } with null for what is not known. */
export function usagePanel(url, about) {
  let range = RANGES.some(([r]) => r === saved("range")) ? saved("range") : "hour", data = null, asked = 0, turn = 0, tabular = false;
  const now = (n, text, detail) => () => { const v = n(about()); return [[h("b", {}, v === null || v === undefined ? "–" : text(v)), h("span", { class: "muted" }, ` ${detail(about())}`)]]; };
  /** The last thing measured, if it is recent. */
  const latest = (keys, text) => () => {
    const last = keys.map((k) => data?.series[k]?.average.slice(-2).findLast((v) => v !== null) ?? null);
    if (data?.range !== "hour" || !about().on || last.every((v) => v === null)) return [];
    return last.map((v) => (v === null ? null : h("b", {}, text(v))));
  };
  const share = { at: null, from: null, show() { charts.forEach((c) => c.show(share.at)); }, move(i, from) {
    share.at = i === null ? null : Math.max(0, Math.min(data.count - 1, i));
    share.from = from;
    share.show();
  } };
  const noNetwork = () => (about().cards === 0 ? "It has no network card" : about().machine && !data?.series.net_in ? "Only the guest could tell" : undefined);
  let charts = [];
  /** Only once it is known what is measured there: what never is has no place on the page. */
  const build = () => (charts = [
    plot("Processor", [{ name: "cpu", series: [["cpu", "Processor"]], text: finer, top: () => 100, now: now((a) => a.cpu, pct, (a) => a.coresText) }], share),
    plot("Memory", [{ name: "memory", series: [["memory", "Memory"]], text: bytes, unit: 1024, least: 1024, top: () => about().total, now: now((a) => a.memory, (v) => usedOf(v, about().total).split(" of ")[0], (a) => `of ${bytes(a.total)}`) }], share),
    plot("Disk", [
      ...(about().machine || about().linux ? [{ name: "speed", label: "Speed", series: [["disk_read", "Read"], ["disk_write", "Write"]], text: speed, unit: 1024, least: 1024, now: latest(["disk_read", "disk_write"], speed) },
      { name: "wait", label: "Latency", average: false, series: [["read_ms", "Read"], ["write_ms", "Write"]], text: ms, least: 1, now: latest(["read_ms", "write_ms"], ms) }] : []),
      { name: "space", label: "Space", series: [["space", "Space"]], text: bytes, unit: 1024, least: 1024, top: (d) => d.drive, now: latest(["space"], bytes) },
    ], share),
    (about().machine || about().linux) && plot("Network", [{ name: "net", series: [["in", "In"], ["out", "Out"]], text: speed, unit: 1024, least: 1024, now: latest(["in", "out"], speed), missing: noNetwork }], share),
  ].filter(Boolean));
  const choice = h("div", { class: "ranges", role: "group", "aria-label": "Time shown" }, RANGES.map(([r, label]) => btn(label, () => { save("range", r); choose(r); }, "plain", { "data-range": r })));
  const pick = () => [...choice.children].forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.range === range)));
  const swap = btn("Table", () => { tabular = !tabular; swap.setAttribute("aria-pressed", String(tabular)); draw(); }, "plain", { "aria-pressed": "false" });
  const wrong = h("p", { class: "muted", role: "status", hidden: true });
  // Empty charts say nothing: one line does, with the shortest time that has something.
  const nothing = h("p", { class: "muted", role: "status", hidden: true });
  let older = null;
  const choose = (r) => { range = r; share.at = null; pick(); load(); };
  async function look() {
    const of = older = { range, at: Date.now(), found: null, done: false };
    for (const [r] of RANGES.slice(RANGES.findIndex(([r]) => r === range) + 1)) {
      const d = await api(`${url}?range=${r}`, { signal: AbortSignal.timeout(15000) }), last = d?.series ? lastOf(d) : null;
      if (last !== null) { of.found = { range: r, last, rough: d.step > 3600 }; break; }
    }
    of.done = true;
    if (older === of) draw();
  }
  function tell() {
    const f = older?.found, now = JSON.stringify([range, older?.done, f]);
    if (nothing.dataset.is === now) return;
    nothing.dataset.is = now;
    const day = { day: "numeric", month: "short", year: "numeric" }, words = `Nothing was measured in the last ${range}.`;
    redraw(nothing, [words, ...(f ? [` The last time was ${f.rough ? `around ${time(f.last, day)}` : time(f.last, { ...day, hour: "2-digit", minute: "2-digit" })}. `, btn(`Show the last ${f.range}`, () => { choose(f.range); choice.querySelector("[aria-pressed=true]").focus(); }, "plain offer")]
      : older?.done && range !== "year" ? [" Nor before, in the year that is kept."] : [])]);
  }
  const grid = h("div", { class: "charts" }, []), sheet = h("div", { class: "scroll sheet", tabindex: 0, role: "region", "aria-label": "Use as a table", hidden: true }), note = h("p", { class: "muted" }), source = h("details", { class: "source" }, h("summary", {}, "About these numbers"), note);
  pick();

  /** Where each number comes from, because they do not all deserve the same trust. */
  function sources() {
    const a = about(), s = data?.series ?? {};
    const point = data ? `Each point is ${[60, 3600, 86400].includes(data.step) ? "one" : "of"} ${stretch(data.step)}: the line is its average, and the band reaches the highest. Without a line, it was not measured. ` : "";
    if (!a.machine) return `${point}All of it is measured by the node itself: ${a.linux ? "its physical drives and network cards, and as space, " : "as space, "}what is used on the drive of the data folder.`;
    const net = s.net_in && s.guest_in ? "The network is counted by the host or, while it was behind NAT, by the guest itself, which could say anything."
      : s.net_in ? "The network is counted by the host too."
        : s.guest_in ? "Only the network comes from the guest, because the host does not see it behind NAT: its agent says it, and it could say anything."
          : a.cards ? "Behind NAT the host does not see the network, and the guest has no agent that tells." : "";
    return `${point}Measured by the host, from outside: the memory is what the machine takes from the host, not what its programs use, and the space is what the files of its disks take, not how full they are inside. ${net}`;
  }

  function table() {
    const size = ROW[data.range], s = data.series, rows = [];
    const over = (key, high) => (from, to) => {
      const v = (s[key]?.[high ? "highest" : "average"] ?? []).slice(from, to).filter((n) => n !== null);
      return v.length ? (high ? Math.max(...v) : v.reduce((a, b) => a + b, 0) / v.length) : null;
    };
    const columns = [["Processor", finer, over("cpu"), over("cpu", true)], ["Memory", bytes, over("memory"), over("memory", true)], ["Read", speed, over("disk_read"), over("disk_read", true)], ["Written", speed, over("disk_write"), over("disk_write", true)],
      ["Read latency", ms, null, over("read_ms", true)], ["Write latency", ms, null, over("write_ms", true)], ["Space", bytes, null, over("space", true)], ["Network in", speed, over("in"), over("in", true)], ["Network out", speed, over("out"), over("out", true)]];
    for (let from = Math.floor((data.count - 1) / size) * size; from >= 0; from -= size) {
      const at = data.from + from * data.step;
      rows.push(h("tr", {}, h("th", { scope: "row" }, time(at, data.range === "hour" ? { hour: "2-digit", minute: "2-digit" } : { day: "numeric", month: "short", ...(data.range !== "month" && data.range !== "year" && { hour: "2-digit", minute: "2-digit" }) })),
        columns.flatMap(([, text, average, high]) => [average, high].filter(Boolean).map((f) => { const v = f(from, from + size); return h("td", { class: "num" }, v === null ? h("span", { class: "muted", title: "Not measured" }, "–") : text(v)); }))));
    }
    return h("table", {}, h("caption", {}, `Rows of ${stretch(size * data.step).replace(/^(minute|hour|day)$/, "one $1")}, the last one first. Times are when each one begins.`),
      h("thead", {}, h("tr", {}, h("th", { rowspan: 2, scope: "col" }, "From"), columns.map(([name, , average]) => h("th", { colspan: average ? 2 : 1, scope: "colgroup" }, name))),
        h("tr", {}, columns.flatMap(([, , average]) => [average && h("th", { scope: "col", class: "num" }, "Average"), h("th", { scope: "col", class: "num" }, "Highest")]))), h("tbody", {}, rows));
  }

  function draw() {
    const bare = Boolean(data) && lastOf(data) === null;
    nothing.hidden = !bare;
    swap.hidden = source.hidden = bare;
    grid.hidden = tabular || bare || (!data && !wrong.hidden);
    sheet.hidden = !tabular || !data || bare;
    if (bare) {
      if (older?.range !== range || Date.now() - older.at > 300000) look().catch(() => {});
      tell();
    } else if (data) {
      if (tabular) { const at = [sheet.scrollTop, sheet.scrollLeft]; sheet.replaceChildren(table()); [sheet.scrollTop, sheet.scrollLeft] = at; } else charts.forEach((c) => c.set(data));
      note.textContent = sources();
    }
    share.show();
  }

  async function load() {
    const mine = ++turn, want = range;
    asked = Date.now();
    try {
      const d = await api(`${url}?range=${want}`, { signal: AbortSignal.timeout(15000) });
      if (mine !== turn) return;
      if (!(d?.count > 0 && d.step > 0 && d.series)) throw new Error("the answer is not understood");
      // The one that counts depends on how the machine is connected, and that may have changed.
      const s = d.series, join = (a, b) => (a && b ? { average: a.average.map((v, i) => v ?? b.average[i]), highest: a.highest.map((v, i) => v ?? b.highest[i]) } : a ?? b ?? null);
      [s.in, s.out] = [join(s.net_in, s.guest_in), join(s.net_out, s.guest_out)];
      // The cursor stays at its time while new points come.
      if (share.at !== null && data?.range === d.range) share.at = Math.max(0, share.at - Math.round((d.from - data.from) / d.step));
      data = { ...d, at: asked };
      wrong.hidden = !d.problem;
      wrong.textContent = d.problem ? `The history is not being written: ${d.problem}. A restart of Oxhive would lose what is only in memory.` : "";
    } catch (e) {
      if (mine !== turn) return;
      if (data?.range !== want) { data = null; charts.forEach((c) => c.clear()); note.textContent = ""; }
      wrong.hidden = false;
      wrong.textContent = `The history is not available: ${e.message}`;
    }
    draw();
  }

  return {
    el: h("section", { class: "usage", "aria-label": "Use over time" }, h("div", { class: "bar" }, h("h2", { class: "grow" }, "Use"), choice, swap), wrong, nothing, grid, sheet, source),
    /** As often as there is something new. */
    update() {
      if (!charts.length) grid.replaceChildren(...build().map((c) => c.el));
      const every = { hour: 10, day: 60 }[range] ?? 300;
      if (Date.now() - asked >= every * 1000 - 500 || (!data && Date.now() - asked > 9000)) load();
      if (share.at === null) share.show();
    },
  };
}
