// The map of the networks: a summary of all the nodes, and from there the path of one piece and nothing else. What goes by what is in
// `paths.js`, and where each thing is drawn in `drawing.js`; the design is in docs/NETWORK-MAP.md.

import { api, attempt, btn, bytes, field, h, icon, openDialog, redraw, save, saved, select, state, svg } from "./lib.js";
import { arrange, neighbours, picture, placed } from "./drawing.js";
import { fleet, reached } from "./nodes.js";
import { build, inOrder, keyOf, leftTo, path, plural, readKey, search, sift, some, summary, told, wanted } from "./paths.js";
import { editContainer } from "./containers.js";
import { editVm } from "./settings.js";
import { placeOf } from "./machines.js";
import { can, everywhere, guests, isBox, limitTo, me } from "./users.js";
import { menuButton } from "./widgets.js";

export const MAP = "#/networks/map";
export const addressOf = (key) => (key ? `${MAP}/${key}` : MAP);
/** For the menus of a machine or a container. */
export const inMap = (N, id) => ({ label: "Show in the map", icon: "map", run: () => { location.hash = addressOf(keyOf("machine", N.name, id)).slice(1); } });

const EVERY = 10_000, TALK = 5000, FIRST = 1200;
/** What was read stays when somebody goes from one piece to another, but not from one person to another. */
let kept = null;
export function memory() {
  const who = JSON.stringify([me().user, me().rights]);
  if (kept?.who !== who) kept = { who, answers: new Map(), read: 0, reading: null, machines: new Map(), was: {}, opened: new Map(), by: saved("map-by", "node"), talk: false, filter: {} };
  return kept;
}
/** Where somebody put each piece by hand, in this browser. The last one that was moved is at the end. */
const placeKey = () => `map-places ${me().user}`;
export function places() { try { return new Map(JSON.parse(saved(placeKey(), "[]"))); } catch { return new Map(); } }
export const keepPlaces = (spots) => save(placeKey(), JSON.stringify([...spots].slice(-400)));
/** The address of another node is for this one the same page, with only that node. */
const queryOf = (f) => { const q = new URLSearchParams(Object.entries(f).filter(([, v]) => v).map(([k, v]) => [k, v === true ? "1" : v])).toString(); return q ? `?${q}` : ""; };
const readQuery = (text) => { const q = new URLSearchParams(text ?? ""); return { node: q.get("node") ?? "", vlan: q.get("vlan") ?? "", tag: q.get("tag") ?? "", faulty: q.has("faulty") }; };

let brush = null;
/** How wide a text is. It is measured once. */
export function ruler(el) {
  const em = parseFloat(getComputedStyle(document.documentElement).fontSize) || 16, family = getComputedStyle(el).fontFamily || "sans-serif", known = new Map();
  brush ??= document.createElement("canvas").getContext?.("2d") ?? false;
  return { em, measure: (text, kind = "line") => {
    const k = `${kind} ${text}`;
    if (!known.has(k)) {
      if (brush) brush.font = `${kind === "title" ? 600 : 400} ${(kind === "title" ? 0.8125 : 0.75) * em}px ${family}`;
      known.set(k, brush ? brush.measureText(text).width : text.length * (kind === "title" ? 0.47 : 0.42) * em);
    }
    return known.get(k);
  } };
}
export const FACE = { vlan: "network", node: "node" }, MARK = { ok: "running", bad: "failed", off: "stopped", paused: "paused", warn: "warn", unknown: "unknown" };
export const glyph = (name) => icon(FACE[name] ?? name).firstChild.getAttribute("d");

/** What each node says of its networks, once for all the pages that draw it. `came` is called with each answer. */
export function readAnswers(mem, list, came = () => {}, now = false) {
  const last = fleet.tasks()[0], done = last && `${last.id} ${last.state}`;
  if (mem.reading || (!now && Date.now() - mem.read < EVERY && done === mem.done && list.every((N) => mem.answers.has(N.name)))) return mem.reading;
  mem.done = done;
  const names = new Set(list.map((N) => N.name));
  for (const n of mem.answers.keys()) if (!names.has(n)) mem.answers.delete(n);
  mem.reading = Promise.all(list.map(async (N) => {
    if (!reached(N)) { mem.answers.set(N.name, { name: N.name, state: "away", message: N.message }); return; }
    try {
      const map = await api(`${N.base}/networks/map`, { signal: AbortSignal.timeout(15_000) });
      mem.answers.set(N.name, { name: N.name, state: "ok", map });
    } catch (e) { mem.answers.set(N.name, { name: N.name, state: e.status === 404 || e.status === 405 ? "old" : "away", message: e.message }); }
    // The first time, what came is shown without waiting for the slowest, once it is seen that it is slow.
    came();
  })).finally(() => { mem.reading = null; mem.read = Date.now(); mem.machines.clear(); });
  return mem.reading;
}

export function mapPage(S, given, query) {
  const mem = memory(), key = given ?? "", parts = readKey(key), seeing = parts[0] === "see";
  mem.filter = { ...readQuery(query), ...(S.base && !query ? { node: S.name } : {}) };
  if (!mem.opened.has(key)) mem.opened.set(key, new Set());
  const opened = mem.opened.get(key);
  let model = null, scene = null, plan = null, gone = false, sized = "", drawn = "", talks = [], timer = null, seen = null, lit = null, began = Date.now();
  let view = saved("map-view", "drawing");
  const nodes = () => fleet.list().filter((N) => N.node || N.base);
  const homeOf = (name) => fleet.list().find((N) => N.name === name);
  const guestOf = (node, id) => { const N = homeOf(node); return N && guests(N).find((v) => v.id === id); };

  // ---- What is asked ----

  const read = () => readAnswers(mem, nodes(), () => { if (!mem.read && Date.now() - began > FIRST) draw(); });
  /** The machines of the path, or all of them where there are few. */
  async function people(want, limit) {
    const at = JSON.stringify([want, limit, mem.filter]);
    const has = mem.machines.get(at);
    if (has) return has.value ?? has.promise;
    const promise = Promise.all(want.map(async (w) => {
      const N = homeOf(w.node), q = new URLSearchParams({ limit: String(limit), ...(w.on && { on: w.on.join(",") }), ...(w.id && { id: String(w.id) }), ...(mem.filter.tag && !w.id && { tag: mem.filter.tag }), ...(mem.filter.faulty && !w.id && { faults: "true" }) });
      try { return [w.node, await api(`${N.base}/networks/map/machines?${q}`, { signal: AbortSignal.timeout(15_000) })]; } catch (e) { return [w.node, { total: 0, faults: 0, machines: [], error: e.message }]; }
    })).then((all) => { const value = new Map(all); mem.machines.set(at, { value }); return value; });
    mem.machines.set(at, { promise });
    return promise;
  }

  // ---- What there is on the page ----

  const title = h("h1", {}, "Map of the networks"), where = h("p", { class: "path crumbs" }), said = h("p", { class: "muted", role: "status" });
  const about = h("div", { class: "about" }), canvas = svg("svg", { class: "map", role: "group", "aria-label": "Map of the networks" }), list = h("div", { class: "map-list" }), note = h("p", { class: "muted" }), box = h("div", { class: "map-box" }, canvas);
  const found = h("ul", { class: "found-list", hidden: true });
  const find = h("input", { type: "search", name: "find", placeholder: "Machine, address, network, card or node", "aria-label": "Find in the map", autocomplete: "off", spellcheck: "false", oninput: () => offer(), onkeydown: (e) => {
    if (e.key === "Enter") { e.preventDefault(); found.querySelector("a")?.click(); }
    if (e.key === "Escape" && find.value) { e.stopPropagation(); find.value = ""; offer(); }
    if (e.key === "ArrowDown") { e.preventDefault(); found.querySelector("a")?.focus(); }
  } });
  const people0 = () => fleet.list().flatMap((N) => guests(N).filter((v) => !v.template).map((v) => ({ node: N.name, id: v.id, name: v.settings.name, kind: isBox(v.id) ? "box" : "vm",
    find: [...(v.macs ?? []), ...(v.settings.networks ?? []).flatMap((c) => c.addresses ?? c.address ?? []), ...(v.agent?.addresses ?? []).map((a) => a.ip), ...(v.held ?? []).map((x) => x.address)] })));
  function offer() {
    const all = model ? search(model, people0(), find.value) : [];
    found.hidden = !find.value.trim();
    redraw(found, all.length ? all.map((x) => h("li", { "data-key": x.key }, h("a", { href: addressOf(x.key), onclick: () => { find.value = ""; found.hidden = true; } }, icon(x.kind), h("span", { class: "grow" }, x.name), h("small", {}, x.hint)))) : [h("li", { class: "muted" }, "Nothing is called so")]);
  }
  const choice = (name, label, all) => { const s = h("select", { name, "aria-label": label, onchange: () => { mem.filter = { ...mem.filter, [name]: s.value }; filtered(); } }); s.all = all; return s; };
  const byNode = choice("node", "Node", "All nodes"), byVlan = choice("vlan", "VLAN", "Any VLAN"), byTag = choice("tag", "Tag", "Any tag");
  const faulty = h("input", { type: "checkbox", name: "faulty", onchange: () => { mem.filter = { ...mem.filter, faulty: faulty.checked }; filtered(); } });
  const only = h("label", { class: "check" }, faulty, "Only with faults");
  const by = h("select", { name: "by", "aria-label": "Put machines together by", onchange: () => { mem.by = by.value; save("map-by", by.value); draw(); } }, [["node", "Together by node"], ["tag", "Together by tag"], ["network", "Together by network"]].map(([v, t]) => h("option", { value: v }, t)));
  const talking = h("input", { type: "checkbox", name: "talk", onchange: () => { mem.talk = talking.checked; listen(); draw(); } });
  const layer = h("label", { class: "check" }, talking, "Who speaks with whom");
  const way = btn("Do these two see each other?", () => { location.hash = `${MAP.slice(1)}/see`; });
  const other = btn("", () => { view = view === "list" ? "drawing" : "list"; save("map-view", view); drawn = ""; draw(); other.focus(); });
  const bar = h("div", { class: "map-bar" }, h("div", { class: "finder" }, find, found), byNode, byVlan, byTag, only, by, layer);
  function filtered() {
    history.replaceState(null, "", addressOf(key) + queryOf(mem.filter));
    draw();
  }
  const draws = () => fleet.list().some((N) => limitTo(N.limit, () => everywhere("administrator", "networks-manage") || can("administrator", "vm-configure")));
  const edit = btn([icon("edit"), "Edit"], () => { location.hash = `${MAP.slice(1)}/edit${queryOf({ node: mem.filter.node || (parts[0] === "node" && model.nodes.length > 1 ? parts[1] : ""), at: key })}`; }, "primary");
  const more = menuButton(() => [{ label: "Save as SVG", icon: "save", why: canvas.hasAttribute("hidden") ? "Look at the drawing first: this is the list" : null, run: keep }, { label: "Print…", icon: "log", run: () => print() }], "Save or print");

  // ---- Drawing ----

  const options = (s, values) => {
    const now = String(mem.filter[s.name] ?? ""), all = [["", s.all], ...values.map((v) => [String(v), s === byVlan ? `VLAN ${v}` : String(v)])];
    // What was asked for in the address and is not there is said, and not changed for something else.
    if (now && !values.some((v) => String(v) === now)) all.push([now, `${now} (there is none)`]);
    redraw(s, all.map(([v, t]) => h("option", { value: v }, t)));
    s.value = now;
    s.hidden = all.length < 3 && !now;
  };
  /** How many pieces fit one above another in the window, without counting what is above them. */
  const rows = (em) => { const top = box.getBoundingClientRect?.().top || 220; return Math.max(8, Math.floor((innerHeight - Math.min(top, innerHeight / 2)) / (3.4 * em))); };

  let turn = 0;
  async function draw() {
    if (gone || !mem.answers.size) return;
    const mine = ++turn, missing = nodes().filter((N) => !mem.answers.has(N.name)).map((N) => ({ name: N.name, state: "reading" }));
    if (missing.length && Date.now() - began < FIRST) return;
    model = build([...mem.answers.values(), ...missing]);
    const { em, measure } = ruler(box), high = rows(em), filter = mem.filter;
    options(byNode, model.nodes.length > 1 ? model.nodes.map((n) => n.name) : []);
    options(byVlan, [...new Set([...model.nets.values()].map((n) => n.vlan).filter(Boolean))].sort((a, b) => a - b));
    options(byTag, [...new Set([...model.nets.values()].flatMap((n) => Object.keys(n.tags)))].sort());
    [faulty.checked, by.value, talking.checked] = [Boolean(filter.faulty), mem.by, mem.talk];
    const all = everywhere();
    way.hidden = !all;
    if (seeing) { bar.hidden = more.hidden = other.hidden = note.hidden = true; if (seen === null) see(); return; }
    let machines = null;
    if (!key) {
      scene = summary(model, { rows: high, was: mem.was, filter, opened });
      if (scene.direct && scene.waits) {
        const got = await people(model.nodes.filter((n) => n.machines).map((n) => ({ node: n.name })), 200);
        if (mine !== turn || gone) return;
        machines = [...got].flatMap(([node, a]) => a.machines.map((m) => ({ ...m, node })));
        scene = summary(model, { rows: high, was: mem.was, filter, machines, opened });
      }
      // With a filter there is less, and it does not decide for the whole.
      if (!Object.values(filter).some(Boolean)) mem.was = scene.was;
    } else {
      const want = wanted(model, key).filter((w) => reached(homeOf(w.node) ?? {}));
      const got = await people(want, want.length > 4 ? 40 : 200);
      if (mine !== turn || gone) return;
      scene = path(model, key, { rows: high, machines: got, opened, by: mem.by, filter });
    }
    layer.hidden = !all || !key;
    by.hidden = !scene?.columns.some((c) => c.items.some((i) => i.key.startsWith("some/")));
    drawAbout();
    if (!scene) { canvas.setAttribute("hidden", ""); list.hidden = false; redraw(list, [h("p", {}, "It is not here any more, or it is another node that has it now.")]); drawn = ""; return; }
    paint(em, measure);
  }

  function paint(em, measure) {
    const width = Math.floor(box.clientWidth || 960), finger = matchMedia("(pointer: coarse)").matches, tall = (finger ? 2.75 : 2.25) * em, spot = (finger ? 2.75 : 1.5) * em, wants = view !== "list";
    plan = wants ? arrange(scene, { width, em, measure, tall, spot, talks: mem.talk ? arcs() : [] }) : null;
    // With everything in sight, as somebody left it when they drew.
    if (plan && scene.direct && !Object.values(mem.filter).some(Boolean)) plan = placed(plan, places());
    const drawing = Boolean(plan);
    // Where it does not fit it is the vertical path, and there is no button for something that cannot be.
    other.hidden = wants && !drawing;
    other.textContent = view === "list" ? "See the drawing" : "See as a list";
    canvas.toggleAttribute("hidden", !drawing);
    list.hidden = drawing;
    const now = JSON.stringify([drawing, width, em, tall, scene.focus, scene.columns.map((c) => c.items.map((i) => ({ ...i, machine: undefined }))), scene.links, plan?.arcs, mem.talk && talks, scene.direct && [...places()]]);
    if (now === drawn) return;
    drawn = now;
    if (drawing) {
      for (const [k, v] of Object.entries({ width: plan.width, height: plan.height, viewBox: `0 0 ${plan.width} ${plan.height}` })) canvas.setAttribute(k, v);
      redraw(canvas, picture(scene, plan, { svg, glyph, href: addressOf, act }));
      redraw(list, []);
    } else redraw(list, inWords());
    drawTalk();
  }
  /** The same as the drawing, one thing below another. */
  function inWords() {
    const joined = neighbours(scene);
    return scene.columns.filter((c) => c.items.length).map((c) => h("section", { "data-key": c.title, "aria-label": c.title }, h("h2", {}, c.title), h("ul", {}, c.items.map((i) => {
      const depth = c.items.some((x) => x.key === i.parent) ? 1 + Number(c.items.some((x) => x.key === c.items.find((y) => y.key === i.parent)?.parent)) : 0;
      return h("li", { "data-key": i.key, class: `depth-${depth}` }, h("div", { class: "line" }, icon(FACE[i.kind] ?? i.kind), i.act ? btn(i.title, () => act(i), "plain", { "aria-expanded": String(Boolean(i.open)) }) : h("a", { class: "name grow", href: addressOf(i.key), "aria-current": i.key === scene.focus && "true" }, i.title),
        i.state !== "ok" && state(MARK[i.state], i.word || { bad: "With a fault", unknown: "Not known", warn: "Look at it" }[i.state] || "")),
      i.lines.map((l) => h("small", {}, l)), i.faults?.length > 0 && h("ul", { class: "faults" }, i.faults.map((f) => h("li", {}, f.key && f.key !== i.key ? h("a", { href: addressOf(f.key) }, f.text) : f.text))),
      i.more > 0 && h("small", {}, `${i.more} more with a fault`), joined.get(i.key)?.length > 0 && h("small", { class: "joined" }, `Joined to ${some(joined.get(i.key), 6)}`));
    }))));
  }
  function act(item) {
    if (item.act === "find") { find.focus(); return; }
    if (opened.has(item.key)) opened.delete(item.key); else opened.add(item.key);
    draw();
  }

  // ---- What it says of a piece ----

  const count = (n) => n.toLocaleString("en");
  function drawAbout() {
    const has = [...mem.answers.values()], nets = sift(model, mem.filter), faults = model.faults.length + model.nodes.reduce((s, n) => s + (n.more ?? 0), 0);
    if (!key) {
      const total = nets.nodes.reduce((s, n) => s + n.machines, 0), text = [model.nodes.length > 1 && plural(nets.nodes.length, "node"), plural(nets.nets.filter((n) => n.kind !== "nat").length, "network"), plural(total, "machine")].filter(Boolean).join(", ");
      const words = `${text}, containers too. ${faults ? `${plural(faults, "fault")} in sight.` : has.every((a) => a.state === "ok") ? "No faults." : "What answered has no faults."}`;
      if (said.textContent !== words) said.textContent = words;
      about.hidden = true;
      return;
    }
    const [kind, a, b] = parts, item = scene?.item, names = { port: ["Nodes", a], machine: [a], node: [], network: [], nat: [a], bridge: [a], tunnel: ["Between nodes"], kind: [], machines: [] }[kind] ?? [];
    const name = scene?.title ?? parts.at(-1), crumbs = names.filter((n) => n !== "Nodes" && n !== name);
    redraw(where, [h("a", { href: MAP + queryOf({ ...mem.filter }) }, "Whole map"), ...crumbs.map((c) => (model.byName.has(c) ? h("a", { href: addressOf(keyOf("node", c)) }, c) : h("span", {}, c))), h("span", {}, name)]);
    if (title.textContent !== name) title.textContent = name;
    about.hidden = !scene;
    if (!scene) return;
    const m = kind === "machine" && scene.machines.find((x) => x.id === Number(b)), words = kind === "machine" ? m && ofMachine(m) : told(model, key);
    redraw(about, [item && h("p", {}, state(MARK[item.state] ?? "unknown", item.word || { ok: "No faults", bad: "With a fault", unknown: "Not known" }[item.state] || ""), item.lines.length > 0 && `. ${item.lines.join(". ")}.`),
      item?.faults?.length > 0 && h("ul", { class: "faults" }, item.faults.slice(0, 5).map((f) => h("li", {}, f.key && f.key !== key ? h("a", { href: addressOf(f.key) }, f.text) : f.text))),
      words && !["kind", "machines"].includes(kind) && h("p", { class: "falls" }, h("b", {}, kind === "machine" ? "What it depends on: " : model.ports.get(key)?.link === false ? "What it means: " : "If it fails: "), words), h("div", { class: "line" }, ...doing(kind, a, b, m))]);
    const line = plural(scene.columns.reduce((s, c) => s + c.items.length, 0), "piece in sight", "pieces in sight");
    if (said.textContent !== line) said.textContent = line;
  }
  /** What leaves this machine without network, or alone on its node, one thing by one. */
  function ofMachine(m) {
    const n = model.byName.get(m.node), ports = n.ports.filter((p) => p.link), nets = [...new Set(m.cards.map((c) => n.at.get(c.on)).filter(Boolean))].map((k) => model.nets.get(k));
    if (!m.cards.length) return "It has no network card.";
    const tell = (level) => [...ports, ...nets].filter((x) => leftTo(model, n, m.cards, x.key)?.state === level).filter((x, i, all) => !(x.in && all.some((o) => o.key === x.in))).map((x) => (x.kind === "nat" ? "NAT" : x.kind === "card" ? `the card ${x.title}` : x.kind === "group" ? `the group ${x.title}` : `the network ${x.name}`));
    const bad = tell("bad"), warn = tell("warn"), ok = tell("ok"), out = [];
    if (bad.length) out.push(`It is left without network if ${bad.length > 1 ? `any of these fails: ${some(bad, 5)}` : `${bad[0]} fails`}.`);
    if (warn.length) out.push(`It reaches only what is on its node without ${some(warn, 5)}.`);
    if (ok.length) out.push(`It has another way if ${ok.length > 1 ? `one of these fails: ${some(ok, 5)}` : `${ok[0]} fails`}.`);
    return out.join(" ") || "No card of the node keeps it from what it reaches.";
  }
  function doing(kind, a, b, m) {
    const N = homeOf(kind === "network" ? model.nets.get(key)?.on[0]?.node.name : a) ?? S, to = (label, href) => h("a", { class: "btn", href }, label), rights = (fn) => limitTo(N.limit, fn);
    if (kind === "machine" && m) return [to("Open", placeOf(m.id, N)), everywhere() && to("Who does it see?", `${MAP}/see/${keyOf(`${a}:${b}`, "", "")}`), rights(() => can("administrator", "vm-configure", m.id)) && m.cards.length > 0 && btn("Move a card…", () => move(m))];
    if (kind === "node") return [to("Open", N.home), rights(() => everywhere()) && to("Its networks", `${N.link}/networks`)];
    if (kind === "network" || kind === "port" || kind === "tunnel" || kind === "nat" || kind === "bridge") return [rights(() => everywhere()) && to("In the list", `${N.link}/networks`)];
    return [];
  }

  // ---- Moving a card, which only opens the same settings as always ----

  async function facts(N, m, card, net) {
    const { data } = await api(`${N.base}/networks`).catch(() => ({})), intent = data?.intent ?? {}, mine = (intent.groups ?? []).filter((g) => g.vms?.includes(`vm-${m.id}`)).map((g) => g.name), rules = (intent.rules ?? []).filter((r) => mine.includes(r.to) || mine.includes(r.from?.group));
    const from = model.nets.get(model.byName.get(m.node).at.get(card.on)), away = net.kind === "shared" || from?.kind === "shared", on = m.status !== "stopped";
    return h("div", { class: "next", role: "note" }, h("h3", {}, `A card goes from ${from?.name ?? "its network"} to ${net.name}`), h("ul", { class: "steps" },
      h("li", {}, card.ips.length ? `Address: ${some(card.ips)} is of ${from?.name}, and it does not go with it. ${net.cidrs.length ? `${net.name} is ${net.cidrs.join(", ")}: ` : ""}write a fixed one below, or leave it empty for one that nobody has fixed.` : `Address: it gets one of ${net.name}${net.cidrs.length ? `, ${net.cidrs.join(", ")}` : ""}.`),
      data && h("li", {}, away ? "Rules: a network between nodes has its own groups and rules, and not those of this node. Look at them before saving." : mine.length ? `Rules: it stays in ${some(mine)}, and ${rules.length ? `${plural(rules.length, "rule names them", "rules name them")}: ${some(rules.map((r) => r.name))}. ${rules.length === 1 ? "It counts" : "They count"} in ${net.name} too.` : "no rule names them."}` : "Rules: it is in no group, so no rule by group lets anybody reach it there."),
      h("li", {}, on ? `What is cut: whoever is connected to it by ${from?.name ?? "that network"}, as soon as the change is done.` : "Nothing is cut: it is off."),
      h("li", {}, isBox(m.id) ? (on ? "When: the next time that it starts." : "When: at its next start.") : on ? "When: below, at the end, it says whether it is now or at its next start." : "When: at its next start.")));
  }
  /** `net` if it was chosen by dropping the machine there. Nothing changes until the settings are saved. */
  function move(m, net) {
    // The map may be read again while the dialog is open: what is kept here are names, and not its pieces.
    const N = homeOf(m.node), n = model.byName.get(m.node), targets = inOrder([...n.at.entries()].filter(([on]) => on.startsWith("net:")).map(([, k]) => model.nets.get(k)));
    const go = async (i, to) => {
      const guest = guestOf(m.node, m.id);
      if (!guest) throw new Error("It is not here any more");
      const card = m.cards[i], name = to.on.find((o) => o.node.name === m.node)?.name;
      if (!name) throw new Error(`${to.name} is not on ${m.node} any more`);
      if (model.byName.get(m.node).at.get(card.on) === to.key) throw new Error(`Its card ${i + 1} is already on ${to.name}`);
      const chosen = { card: i, network: name, note: await facts(N, m, card, to) };
      if (isBox(m.id)) await editContainer(N, guest, chosen); else await editVm(guest, chosen);
    };
    // The one that the path is about, if it has only that one; a card that is there already is not moved.
    const movable = m.cards.map((c, i) => [i, model.nets.get(n.at.get(c.on))]).filter(([, from]) => !net || from?.key !== net.key), other = targets.find((x) => x.key !== movable[0]?.[1]?.key);
    if (net && movable.length === 1) return attempt(go(movable[0][0], net));
    const cards = movable.map(([i, from]) => [String(i), `Card ${i + 1}, on ${from?.name ?? "a network that is not here"}`]), to = net ? [net] : targets;
    if (!cards.length) return openDialog("Move a card", h("p", {}, `${m.name} is already on ${net.name} with all its cards.`), "Close", async () => {}, { only: true });
    openDialog(`Move a card of ${m.name}`, [select("Card", "card", cards, cards[0][0]), select("To the network", "to", to.map((x) => [x.key, x.name]), (net ?? other)?.key), h("p", { class: "muted" }, "Its settings are opened with this written, and with what would change. Nothing is done until they are saved.")], "Go on", async (f) => {
      const chosen = model.nets.get(f.get("to"));
      if (!chosen) throw new Error("There is no other network on this node");
      await go(Number(f.get("card")), chosen);
    });
  }
  let held = null;
  /** Only with a mouse: a finger moves the page, and both it and the keyboard have the button. */
  function take(e) {
    if (e.pointerType !== "mouse" || e.button !== 0 || !plan) return;
    const k = e.target.closest?.("[data-of]")?.getAttribute("data-of"), m = scene.machines?.find((x) => keyOf("machine", x.node, x.id) === k) ?? scene.columns.flatMap((c) => c.items).find((i) => i.key === k)?.machine;
    if (m && limitTo(homeOf(m.node)?.limit, () => can("administrator", "vm-configure", m.id))) held = { m, x: e.clientX, y: e.clientY, ghost: null, over: null };
  }
  function carry(e) {
    if (!held) return;
    if (!held.ghost) {
      if (Math.hypot(e.clientX - held.x, e.clientY - held.y) < 6) return;
      held.ghost = h("div", { class: "carried" }, held.m.name);
      box.append(held.ghost);
      canvas.classList.add("carrying");
    }
    held.ghost.style.transform = `translate(${e.clientX + 12}px, ${e.clientY + 8}px)`;
    const at = document.elementFromPoint(e.clientX, e.clientY)?.closest?.("[data-of]"), net = model.nets.get(at?.getAttribute("data-of"));
    const good = net?.on.some((o) => o.node.name === held.m.node && o.name) ? at : null;
    if (good !== held.over) { held.over?.classList.remove("target"); good?.classList.add("target"); held.over = good; held.net = good && net; }
  }
  function drop(e) {
    if (!held) return;
    const { m, ghost, over, net } = held;
    held = null;
    if (!ghost) return;
    ghost.remove();
    over?.classList.remove("target");
    canvas.classList.remove("carrying");
    // The click that comes after is of the dropping, and not of the piece.
    addEventListener("click", (x) => { x.preventDefault(); x.stopPropagation(); }, { capture: true, once: true });
    setTimeout(() => dispatchEvent(new Event("click")), 0);
    if (net && e.type === "pointerup") move(m, net);
  }
  canvas.addEventListener("dragstart", (e) => e.preventDefault());
  canvas.addEventListener("pointerdown", take);
  const heard = [["pointermove", carry], ["pointerup", drop], ["pointercancel", drop], ["keydown", (e) => { if (e.key === "Escape" && held) drop(e); }]];
  for (const [what, does] of heard) addEventListener(what, does);

  // ---- The hand and the keyboard ----

  /** The lines of what is pointed at. Only their class changes. */
  function light(e) {
    const k = e.type === "pointerleave" || e.type === "focusout" ? null : e.target.closest?.("[data-of]")?.getAttribute("data-of") ?? null;
    if (k === lit) return;
    lit = k;
    for (const w of canvas.querySelectorAll("[data-from]")) w.classList.toggle("lit", k !== null && (w.getAttribute("data-from") === k || w.getAttribute("data-to") === k));
  }
  for (const what of ["pointerover", "pointerleave", "focusin", "focusout"]) canvas.addEventListener(what, light);
  canvas.addEventListener("keydown", (e) => {
    const at = e.target.closest?.("[data-of]"), step = { ArrowUp: [0, -1], ArrowDown: [0, 1], ArrowLeft: [-1, 0], ArrowRight: [1, 0] }[e.key];
    if (!at || !step || !plan) return;
    const b = plan.boxes.find((x) => x.item.key === at.getAttribute("data-of")), mine = plan.boxes.filter((x) => x.col === b.col + step[0]);
    const to = step[1] ? mine[mine.indexOf(b) + step[1]] : mine.sort((x, y) => Math.abs(x.anchor - b.anchor) - Math.abs(y.anchor - b.anchor))[0];
    if (!to) return;
    e.preventDefault();
    [...canvas.querySelectorAll("[data-of]")].find((x) => x.getAttribute("data-of") === to.item.key)?.focus();
  });

  // ---- Who speaks with whom ----

  function arcs() {
    const all = new Map();
    for (const t of talks) { const k = [t.a, t.b].sort().join(" "), has = all.get(k); if (has) has.total += t.total; else all.set(k, { ...t }); }
    return [...all.values()].filter((t) => t.a !== t.b).sort((x, y) => y.total - x.total).slice(0, 24);
  }
  async function listen() {
    clearTimeout(timer);
    if (gone || !mem.talk || !key || !everywhere() || !model) return;
    const own = wanted(model, key).slice(0, 8), names = new Set(), got = await Promise.all(own.map(async (w) => { const N = homeOf(w.node); try { return [w.node, await api(`${N.base}/networks/talks`)]; } catch { return null; } }));
    if (gone || !mem.talk) return;
    const end = (node, e) => (e.vm?.startsWith("vm-") ? keyOf("machine", e.node ?? node, e.vm.slice(3)) : null);
    talks = got.filter(Boolean).flatMap(([node, a]) => a.talks.map((t) => ({ a: end(node, t.from), b: end(node, t.to), from: t.from.name ?? guestOf(node, Number(t.from.vm?.slice(3)))?.settings.name ?? t.from.ip, to: t.to.name ?? guestOf(node, Number(t.to.vm?.slice(3)))?.settings.name ?? t.to.ip, service: t.service, network: t.network, total: t.sent + t.received })))
      .filter((t) => { const k = [t.from, t.to, t.service, t.network].join(" "); return !names.has(k) && names.add(k); });
    talks.fault = got.filter((x) => !x).length;
    await draw();
    timer = setTimeout(listen, TALK);
  }
  function drawTalk() {
    note.hidden = !mem.talk || !key;
    if (note.hidden) { redraw(note, []); return; }
    const shown = new Set(scene.columns.flatMap((c) => c.items.map((i) => i.key))), mine = talks.filter((t) => shown.has(t.a) || shown.has(t.b)).sort((x, y) => y.total - x.total);
    redraw(note, [h("span", {}, `Counted only while this is open, and only what the rules let through. What is said is not read. ${talks.fault ? `${plural(talks.fault, "node does", "nodes do")} not say it.` : ""}`),
      h("ul", { class: "talks" }, mine.length ? mine.slice(0, 20).map((t) => h("li", { "data-key": [t.from, t.to, t.service, t.network].join(" ") }, `${t.from} calls ${t.to} on ${t.service}, ${bytes(t.total)}`)) : [h("li", {}, "Nobody in sight has said anything yet")])]);
  }

  // ---- Whether two see each other ----

  const machineNamed = (text) => {
    const t = text.trim(), all = people0(), [node, id] = [t.slice(0, t.lastIndexOf(":")), t.slice(t.lastIndexOf(":") + 1)];
    const hit = all.filter((m) => (m.node === node && String(m.id) === id) || `${m.name} (${m.node})` === t || m.name === t || String(m.id) === t);
    if (hit.length > 1) throw new Error(`Several are called ${t}: choose one with its node, such as ${hit[0].name} (${hit[0].node})`);
    return hit[0];
  };
  function see() {
    const [, from = "", to = "", service = ""] = parts, shown = (t) => { try { const m = t && machineNamed(t); return m ? (fleet.several() ? `${m.name} (${m.node})` : m.name) : t; } catch { return t; } };
    seen = {};
    title.textContent = "Do these two see each other?";
    redraw(where, [h("a", { href: MAP }, "Whole map"), h("span", {}, "Do these two see each other?")]);
    about.hidden = false;
    const ends = h("datalist", { id: "map-ends" }, people0().map((m) => h("option", { value: fleet.several() ? `${m.name} (${m.node})` : m.name })));
    const form = h("form", { class: "question", onsubmit: (e) => {
      e.preventDefault();
      const f = new FormData(form), short = (t) => { const m = machineNamed(t); return m ? `${m.node}:${m.id}` : t.trim(); };
      try { const next = `${MAP}/see/${keyOf(short(f.get("from")), short(f.get("to")), f.get("service").trim().toLowerCase())}`; if (location.hash === next) answer(); else location.hash = next; } catch (err) { said.textContent = err.message; }
    } }, field("From", "from", { value: shown(from), list: "map-ends", placeholder: "machine or address", autocomplete: "off" }), field("To", "to", { value: shown(to), list: "map-ends", placeholder: "machine or address", autocomplete: "off" }),
    field("On", "service", { value: service || "tcp/443", placeholder: "tcp/443", autocomplete: "off" }), h("button", { class: "btn primary" }, "Check"), ends);
    about.replaceChildren(form);
    canvas.setAttribute("hidden", "");
    said.textContent = "Nothing is sent: it is what the rules and the networks say now.";
    if (from && to && service) attempt(answer());
  }
  const PART = { card: "Card", network: "Network", address: "Address", leaving: "Leaving", nodes: "Between nodes", arriving: "Arriving", limit: "Limit" };
  const STEP = { passes: ["running", "Passes"], unknown: ["warn", "Not known"], stops: ["failed", "Stops here"] };
  /** The way comes from who judges the packets: here it is only drawn. */
  async function answer() {
    const [, from, to, service] = parts, one = machineNamed(from), two = machineNamed(to), node = one?.node ?? two?.node ?? S.name, N = homeOf(node);
    said.textContent = "Asking";
    try {
      // What is on another node is known there by its address.
      const ip = async (m) => { const a = await api(`${homeOf(m.node).base}/networks/map/machines?id=${m.id}`), found = a.machines[0]?.cards.flatMap((c) => c.ips)[0]; if (!found) throw new Error(`${m.name} is on another node and its address is not known: write its address`); return found; };
      const end = async (m, text) => (!m ? text : m.node === node ? `vm-${m.id}` : ip(m));
      const a = await api(`${N.base}/networks/follow`, { method: "POST", body: { from: await end(one, from), to: await end(two, to), service } });
      if (gone) return;
      const names = [one?.name ?? from, two?.name ?? to], stops = (w) => w.steps.find((s) => s.state === "stops") ?? w.steps.find((s) => s.state === "unknown"), rule = (w) => [...w.steps].reverse().find((s) => s.rule);
      const nodeOf = (m, text, key) => ({ key: m ? keyOf("machine", m.node, m.id) : key, kind: m?.kind ?? "network", title: m?.name ?? text, state: "ok", lines: [m ? m.node : "An address"], faults: [] });
      const ways = a.ways.map((w, i) => ({ key: model.byName.get(node)?.at.get(`net:${w.network}`) ?? `way/${i}`, kind: "network", title: w.network ?? "Its other card", state: { passes: "ok", stops: "bad", unknown: "unknown" }[w.state], word: { passes: "", stops: "Stops", unknown: "Not known" }[w.state],
        lines: w.state === "passes" ? [rule(w) ? `Rule ${rule(w).rule} lets it pass` : "Nothing in Oxhive stops it"] : [stops(w)?.rule && `Rule ${stops(w).rule}`].filter(Boolean), faults: w.state === "passes" ? [] : [{ text: stops(w)?.detail ?? a.summary }] }));
      const ends = [nodeOf(one, from, "from"), { ...nodeOf(two, to, "to") }];
      const late = (w) => ["arriving"].includes(stops(w)?.what);
      scene = { focus: null, columns: [{ title: "From", items: [ends[0]] }, { title: "Networks", items: ways }, { title: "To", items: [ends[1]] }], links: a.ways.flatMap((w, i) => [{ from: ends[0].key, to: ways[i].key, bad: w.state === "stops" && !late(w) }, { from: ways[i].key, to: ends[1].key, bad: w.state === "stops" }]) };
      const { em, measure } = ruler(box);
      drawn = "";
      other.hidden = false;
      paint(em, measure);
      other.hidden = true;
      said.textContent = `${{ passes: `${names[0]} reaches ${names[1]} on ${service}: Oxhive does not stop it`, stops: `${names[0]} does not reach ${names[1]} on ${service}`, unknown: `It is not known whether ${names[0]} reaches ${names[1]} on ${service}` }[a.state]}. ${a.changing ? "With the last change, which is not kept yet." : ""}`;
      redraw(note, a.ways.map((w) => h("div", { "data-key": w.network ?? "" }, a.ways.length > 1 && h("h3", {}, w.network ? `By ${w.network}` : "By its other card"), h("ol", { class: "way" }, w.steps.map((s) => h("li", {}, h("b", {}, PART[s.what] ?? s.what), h("span", {}, s.detail), state(...STEP[s.state]), h("span", { class: "to" }, s.rule && `Rule ${s.rule}`)))))));
      note.hidden = false;
    } catch (e) { if (!gone) { said.textContent = e.message; canvas.setAttribute("hidden", ""); list.hidden = true; note.hidden = true; } }
  }

  // ---- To take it away ----

  /** As it is seen, without its addresses nor what is only said to who does not see it. */
  function keep() {
    const copy = canvas.cloneNode(true), look = ["fill", "stroke", "stroke-width", "stroke-dasharray", "stroke-linecap", "stroke-linejoin", "font-size", "font-weight", "font-family", "text-anchor", "opacity"], from = [...canvas.querySelectorAll("*")];
    [...copy.querySelectorAll("*")].forEach((el, i) => {
      if (["text", "path", "rect"].includes(el.nodeName)) { const s = getComputedStyle(from[i]); for (const k of look) el.setAttribute(k, s.getPropertyValue(k)); }
      for (const { name } of [...el.attributes]) if (/^(href|aria-|data-|role|tabindex|class)/.test(name)) el.removeAttribute(name);
    });
    for (const { name } of [...copy.attributes]) if (/^(aria-|role|class)/.test(name)) copy.removeAttribute(name);
    copy.setAttribute("xmlns", "http://www.w3.org/2000/svg");
    copy.prepend(svg("rect", { width: "100%", height: "100%", fill: getComputedStyle(document.body).backgroundColor }));
    const link = h("a", { href: URL.createObjectURL(new Blob([new XMLSerializer().serializeToString(copy)], { type: "image/svg+xml" })), download: "networks.svg" });
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 10_000);
  }

  const watch = new ResizeObserver(() => { const now = `${box.clientWidth} ${innerHeight}`; if (now !== sized) { sized = now; if (seeing) { if (plan) { const { em, measure } = ruler(box); drawn = ""; paint(em, measure); other.hidden = true; } } else draw(); } });
  watch.observe(box);
  const head = h("header", { class: "head" }, h("div", { class: "grow" }, where, title, said), h("div", { class: "tools" }, way, other, edit, more));
  where.hidden = !key;
  edit.hidden = seeing || !draws();
  title.tabIndex = -1;
  if (mem.answers.size) draw();
  return {
    el: [head, bar, about, box, list, note],
    async update() {
      await read();
      if (gone) return;
      await draw();
      if (mem.talk && !timer) listen();
    },
    stop() {
      gone = true;
      clearTimeout(timer);
      watch.disconnect();
      held?.ghost?.remove();
      for (const [what, does] of heard) removeEventListener(what, does);
    },
  };
}
