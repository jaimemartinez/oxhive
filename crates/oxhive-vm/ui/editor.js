// Drawing the networks: lines that are pulled from one piece to another, by hand, with the keyboard or from a list. What is drawn is a
// draft that only this page knows (`sketch.js` says what can be joined and what it means) until it is reviewed and applied, each node in one order.

import { api, attempt, btn, fail, field, h, icon, openDialog, redraw, run, save, saved, select, state, svg, tell } from "./lib.js";
import { arrange, dots, neighbours, picture, placed, route, under } from "./drawing.js";
import { adopt, fleet, reached } from "./nodes.js";
import { plural, some } from "./paths.js";
import { MOST as kMOST, back as kBack, between as kBetween, blank as kBlank, cardsOf as kCardsOf, drawn as kDrawn, intentOf as kIntentOf, join as kJoin, nodeOf as kNodeOf, nothing as kNothing, onOf as kOnOf, orders as kOrders, part as kPart, rebase as kRebase, redo as kRedo, remove as kRemove, scene as kScene, settle as kSettle, thing as kThing, together as kTogether, told as kTold, ungroup as kUngroup } from "./sketch.js";
import { FACE, MAP, addressOf, glyph, keepPlaces, memory, places, readAnswers, ruler } from "./map.js";
import { networkForm } from "./networks.js";
import { groupForm } from "./cards.js";
import { betweenForm } from "./shared.js";
import { editContainer, mayContain, mayStart, newContainer } from "./containers.js";
import { mayTurn, turnOn } from "./off.js";
import { makers, newVm } from "./create.js";
import { editVm } from "./settings.js";
import { placeOf } from "./machines.js";
import { inFront } from "./together.js";
import { beyond, can, everywhere, guests, isBox, limitTo, me } from "./users.js";
import { menuButton, showMenu } from "./widgets.js";

const EDGE = 56, SNAP = 14, HOLD = 380, OPENS = 600, PAST = 100, DAY = 86_400_000;
/** What the nodes said, for whoever comes back to the page: only the map is asked again then. */
let kept = null;
const GO = "administrator";

/** What there is in a node, as `sketch.js` reads it. */
function asNode(N, said) {
  const { data, state: got } = said.networks ?? {}, busy = Boolean(data?.pending), manage = limitTo(N.limit, () => everywhere(GO, "networks-manage")), ips = new Map();
  for (const p of data?.ports ?? []) ips.set(`${p.vm} ${p.network}`, p.ips);
  return {
    name: N.name, own: data?.node, mark: said.shared?.me, up: reached(N), manage, why: limitTo(N.limit, () => beyond(GO, "networks-manage")), busy, revision: data?.revision, intent: got === "ok" ? data.intent : null, off: got === "absent" && !said.networks.skipped && mayTurn(N), interfaces: data?.interfaces ?? [], view: said.shared ?? null, data,
    guests: guests(N).filter((v) => !v.template).map((v) => {
      const box = isBox(v.id), may = limitTo(N.limit, () => can(GO, "vm-configure", v.id)), cards = (box ? v.settings : inFront(v, true)).networks ?? [];
      const known = (c) => (c.network ? ips.get(`vm-${v.id} ${c.network}`) ?? c.addresses ?? (v.held ?? []).filter((x) => x.network === c.network).map((x) => x.address).concat(c.address ?? []) : []);
      return { id: v.id, name: v.settings.name, box, may, why: may ? "" : limitTo(N.limit, () => beyond(GO, "vm-configure")), away: Boolean(v.apart || v.isolated), status: v.status ?? v.state, tags: v.settings.tags ?? v.tags ?? [], cards, ips: Object.fromEntries(cards.map((c) => [kOnOf(c), known(c)])) };
    }),
  };
}

/** The page that follows what is being applied. Whoever leaves in the middle is still followed until that node ends, so that its change is kept. */
let follows = null;

export function editPage(S, given, query) {
  const token = follows = {};
  const mem = memory(), who = me().user, draftKey = `map-draft ${who}`, ask = new URLSearchParams(query ?? "");
  const nodes = () => fleet.list().filter((N) => N.node || N.base), homeOf = (name) => fleet.list().find((N) => N.name === name);
  if (kept?.who !== who) kept = { who, said: new Map(), read: 0 };
  let order = new Map(), world = null, model = null, scene = null, plan = null, gone = false, drawn = "", held = null, late = false, applying = null, clash = 0, sized = "", others = [];
  let draft = kBlank(), past = [], future = [], spots = places(), view = saved("map-view", "drawing"), chosen = new Set(), keep = new Set(), opened = new Set(), shut = new Set();
  const filter = { node: ask.get("node") ?? "", vlan: "", tag: "", find: "" };
  try {
    const old = JSON.parse(saved(draftKey, "null"));
    // One of long ago was forgotten, and what it was drawn on is another thing.
    if (old?.draft?.v === 1 && Date.now() - old.at < 30 * DAY) { draft = old.draft; if (old.applying) applying = { ...old.applying, rows: old.applying.nodes.map((node) => ({ node, state: "waits", steps: [] })) }; }
  } catch { /* it was not whole */ }
  const N0 = () => homeOf(filter.node) ?? nodes().find((N) => limitTo(N.limit, () => everywhere(GO, "networks-manage"))) ?? S;

  // ---- What is asked ----

  async function read(now = false) {
    const list = nodes();
    if (!now && Date.now() - kept.read < 5000 && list.every((N) => kept.said.has(N.name))) return;
    kept.read = Date.now();
    // Not when each node was last heard, that is another one each time.
    const known = (v) => JSON.stringify((v?.networks ?? []).map((n) => [n.id, n.revision, n.accepted, n.member]));
    let newer = false;
    await Promise.all([readAnswers(mem, list, undefined, now), ...list.map(async (N) => {
      if (!reached(N)) return;
      const may = limitTo(N.limit, () => everywhere(GO, "networks-manage"));
      const [networks, shared] = may ? await Promise.all([api(`${N.base}/networks`).catch(() => null), api(`${N.base}/networks/shared`).catch(() => null)]) : [null, null];
      const had = kept.said.get(N.name);
      newer ||= Boolean(had && (networks && networks.data?.revision !== had.networks?.data?.revision || shared && known(shared) !== known(had.shared)));
      kept.said.set(N.name, { networks: networks ?? kept.said.get(N.name)?.networks, shared: shared ?? kept.said.get(N.name)?.shared });
    })]);
    // The networks are others: the map, that is asked less often, has to be of the same moment.
    if (newer && !now) await readAnswers(mem, list, undefined, true);
  }
  /** The draft over what there is now. */
  function settle() {
    world = { nodes: nodes().map((N) => asNode(N, kept.said.get(N.name) ?? {})) };
    if (applying) return;
    const r = kRebase(world, draft);
    draft = r.draft;
    others = [...new Set([...others, ...r.others])];
    if (r.draft.clashes.length > clash) say(`Somebody else changed ${some(r.draft.clashes.map((c) => c.text))} too: choose what stays`);
    else if (r.others.length) say(`Somebody changed ${some(r.others)} meanwhile: your drawing is now over that`);
    clash = r.draft.clashes.length;
    store();
  }
  const store = () => save(draftKey, kNothing(draft) && !applying ? "null" : JSON.stringify({ at: Date.now(), draft, applying: applying && { before: applying.before, nodes: applying.rows.map((r) => r.node), title: applying.title } }));

  // ---- What there is on the page ----

  const said = h("p", { class: "muted heard", role: "status", "aria-live": "polite" }), say = (text) => { said.textContent = text; };
  const canvas = svg("svg", { class: "map drawing", role: "group", "aria-label": "Drawing of the networks" }), over = svg("svg", { class: "map over", "aria-hidden": "true" }), tip = h("div", { class: "tip", hidden: true });
  const list = h("div", { class: "map-list" }), box = h("div", { class: "map-box" }, canvas, over), about = h("section", { class: "piece-about", "aria-label": "What is chosen" }), changes = h("section", { class: "changes", "aria-label": "Changes" }), side = h("aside", { class: "map-side" }, about, changes);
  const undo = btn("Undo", () => step(past, future, "Undone"), "", { title: "Ctrl+Z" }), again = btn("Redo", () => step(future, past, "Done again"), "", { title: "Ctrl+Shift+Z" });
  const drop = btn("Discard", () => openDialog("Discard the drawing", h("p", {}, `${plural(kTold(world, draft).length, "change")} that nobody has applied. The networks stay as they are now.`), "Discard", () => { commit(kBlank(), "The drawing was discarded"); others = []; }, { danger: true }));
  const apply = btn("Review and apply", () => attempt(review(draft)), "primary"), close = h("a", { class: "btn", href: addressOf(ask.get("at") ?? "") }, "Close");
  const other = btn("", () => { view = view === "list" ? "drawing" : "list"; save("map-view", view); drawn = ""; draw(); other.focus(); }), tidy = btn("Arrange by itself", () => { spots = new Map(); keepPlaces(spots); say("Every piece is back in its place"); draw(); });
  const pick = (name, label, all) => { const s = h("select", { name, "aria-label": label, onchange: () => { filter[name] = s.value; draw(); } }); s.all = all; return s; };
  const byNode = pick("node", "Node", "All nodes"), byVlan = pick("vlan", "VLAN", "Any VLAN"), byTag = pick("tag", "Tag", "Any tag");
  const find = h("input", { type: "search", name: "find", placeholder: "Find a machine", "aria-label": "Find a machine", autocomplete: "off", spellcheck: "false", oninput: () => { filter.find = find.value; draw(); } });
  const news = h("div", { class: "pieces", role: "toolbar", "aria-label": "New pieces" }), bar = h("div", { class: "map-bar" }, find, byNode, byVlan, byTag, tidy);

  const options = (s, values, word = (v) => v) => { redraw(s, [["", s.all], ...values.map((v) => [String(v), word(v)])].map(([v, t]) => h("option", { value: v }, t))); s.value = filter[s.name]; s.hidden = values.length < 2 && !filter[s.name]; };
  /** One piece as the drawing has it now. */
  const thing = (key) => kThing(world, model, key), changed = (n) => { const e = draft.nodes[n.name]; return { ...n.data, before: n.intent?.networks ?? [], intent: kIntentOf(draft, n), interfaces: [...n.interfaces, ...(e?.want?.bonds ?? []).filter((b) => b.node === n.own && !n.interfaces.some((i) => i.name === `oxn-${b.name}`)).map((b) => ({ name: `oxn-${b.name}`, group: b.name, up: true, carrier: true, tagged: true, whole: true, users: [], problems: [], facts: {} }))] }; };

  function commit(next, text) {
    past = [...past.slice(1 - PAST), draft];
    future = [];
    // What others changed is said until this drawing is applied or thrown away.
    if (kNothing(draft)) others = [];
    draft = next;
    clash = draft.clashes.length;
    store();
    if (text) say(`${text}. Not applied yet`);
    draw();
  }
  function step(from, to, word) {
    if (!from.length || applying) return;
    to.push(draft);
    // What others did meanwhile stays.
    draft = kRebase(world, from.pop()).draft;
    store();
    say(`${word}. ${kNothing(draft) ? "There is nothing to apply" : plural(kTold(world, draft).length, "change")}`);
    draw();
  }
  /** What a joining, a cutting or a deleting answered. What else has to be written is asked in its form. */
  function does(x, at) {
    if (x.why) { say(x.why); if (at) hint(at, x.why); return false; }
    if (!x.ask) { commit(x.apply(), x.does); return true; }
    ASKS[x.ask.what](x);
    return true;
  }
  const VLAN = { type: "number", min: 1, max: 4094, required: false };
  const ASKS = {
    way: (x) => openDialog(x.does, [
      field("VLAN", "vlan", { ...VLAN, required: !x.ask.whole, value: x.ask.vlan ?? "", autofocus: true }, undefined, x.ask.whole ? "Leave it empty for the whole card." : `The node uses ${x.ask.by} for itself, so networks go by it with a VLAN.`),
      x.ask.used.length > 0 && h("p", { class: "muted" }, `Already by ${x.ask.by}: ${some(x.ask.used.map((u) => `${u.name}${u.vlan ? `, VLAN ${u.vlan}` : ", without a VLAN"}`), 6)}.`),
      h("p", { class: "muted" }, "The switch has to let that VLAN through on the port of that card."), x.ask.gives && h("p", {}, "The node gives the addresses of this network now, and it stops: whatever is behind the card has to give them."),
    ], "Connect", (f) => commit(x.apply({ vlan: f.get("vlan") ? Number(f.get("vlan")) : null }), x.does)),
    group: (x) => newGroup(kNodeOf(world, x.ask.node), x.ask.cards),
    between: (x) => newBetween(x.ask.nodes),
  };

  // ---- New pieces ----

  const newNetwork = (n, more = {}) => networkForm(changed(n), null, { given: more, done: (title, mutate) => { commit(kRedo(world, draft, n.name, mutate), title); drop1(more.spot, () => kTold(world, draft).filter((x) => x.kind === "new").at(-1)?.key); } });
  const newGroup = (n, cards = []) => groupForm(changed(n), null, { chosen: cards, done: (title, mutate) => commit(kRedo(world, draft, n.name, mutate), title) });
  function newBetween(names = [], spot) {
    const n = kNodeOf(world, names[0] ?? N0().name), from = n?.view, known = world.nodes.filter((x) => x.manage && x.up && x.mark), called = new Map(known.map((x) => [x.mark, x.name]));
    if (!from) throw new Error("The networks between nodes of this node are not known now");
    // With only one other node, it is that one.
    const rest = known.filter((x) => x !== n), partners = rest.length === 1 ? rest : rest.filter((x) => names.includes(x.name));
    betweenForm({ me: from.me, nodes: from.nodes.filter((x) => called.has(x.fingerprint)) }, { by: n.name, chosen: partners.map((x) => ({ fingerprint: x.mark, name: x.name })), done: ({ members, ...b }) => { commit(kBetween(world, draft, { ...b, nodes: members.map((m) => (m === from.me ? n.name : called.get(m))) }), `${b.name} between nodes`); drop1(spot, () => `network/${b.name}~shared`); } });
  }
  /** Where it was dropped is its place. */
  function drop1(spot, key) { const k = spot && key(); if (k) { spots.delete(k); spots.set(k, spot); keepPlaces(spots); draw(); } }
  /** The usual form, with the network already in it. What is only drawn does not exist for it yet. */
  function newGuest(N, box, net) {
    const back = location.hash, name = net?.kind === "shared" || net?.kind === "vlan" || net?.kind === "local" ? net.name : null, mark = net && model.nets.get(net.key)?.mark;
    if (mark === "new") throw new Error(`${name} is only drawn: review and apply first, and then make the machine on it`);
    if (box) newContainer(N); else newVm(N);
    let until = Date.now() + 5000, put = !name;
    const watch = setInterval(() => {
      const dlg = document.querySelector("dialog[open]");
      if (dlg) until = Date.now() + 1500;
      const how = dlg?.querySelector("[name=net]");
      if (how && !put) {
        put = true;
        const set = (s, v) => { if (s && [...s.options].some((o) => o.value === v)) { s.value = v; s.dispatchEvent(new Event("change", { bubbles: true })); } };
        if (box) set(how, `n:${name}`); else { set(how, "named"); set(dlg.querySelector("[name=network]"), name); }
      }
      if (Date.now() > until) finish();
    }, 100);
    // Those forms go to what they made, and whoever draws goes on drawing.
    const came = () => { const made = /\/(?:vm|containers)\/\d+$/.test(location.hash); finish(); if (made) { location.hash = back.slice(1); tell(`The ${box ? "container" : "machine"} is made, and it is in the drawing.`); } };
    const finish = () => { clearInterval(watch); removeEventListener("hashchange", came); };
    addEventListener("hashchange", came);
  }
  const manages = () => world?.nodes.filter((n) => n.manage && n.up && n.intent) ?? [];
  /** Also those where the networks are off, which are turned on on the way. */
  const could = () => world?.nodes.filter((n) => n.manage && n.up && (n.intent || n.off)) ?? [];
  const networkOn = (n, more) => (n.intent ? newNetwork(n, more) : turnOn(homeOf(n.name), "networks", async () => { await read(true); refresh(); const on = manages().find((x) => x.name === n.name); if (on) newNetwork(on, more); }));
  const holds = (N) => mayContain(N) || mayStart(N);
  const where = (t) => (t?.what === "network" ? world.nodes.find((n) => t.net.on.some((o) => o.node.name === n.name)) : t?.n) ?? (filter.node ? kNodeOf(world, filter.node) : null);
  /** On which node, if that is not known by where it was dropped. */
  function onNode(t, list, fn) {
    const n = where(t);
    if (n && list.includes(n)) return fn(n);
    if (!list.length) throw new Error("There is no node now where you can do that");
    if (list.length === 1) return fn(list[0]);
    return openDialog("On which node?", select("Node", "node", list.map((x) => [x.name, x.name]), list[0].name), "Go on", (f) => { const x = kNodeOf(world, f.get("node")); setTimeout(() => attempt((async () => fn(x))())); });
  }
  /** `t` is the piece where it was dropped, and `spot` its place if there was none there. */
  const NEW = [
    { id: "inside", label: "Network inside a node", icon: "network", shown: () => could().length, run: (t, spot) => onNode(t, could(), (n) => networkOn(n, { kind: "local", spot })) },
    { id: "card", label: "Network by a card", icon: "port", shown: () => could().length, run: (t, spot) => onNode(t, could(), (n) => networkOn(n, { kind: "vlan", over: t?.what === "port" ? t.iface : undefined, spot })) },
    { id: "between", label: "Network between nodes", icon: "map", shown: () => manages().length > 1, run: (t, spot) => newBetween(t?.what === "node" ? [t.name] : [], spot) },
    { id: "group", label: "Group of cards", icon: "cluster", shown: () => manages().length, run: (t) => onNode(t, manages(), (n) => newGroup(n, t?.what === "port" ? [t.iface] : [])) },
    { id: "nat", label: "NAT", icon: "exit", shown: () => world, run: (t) => (t?.what === "machine" ? does(kJoin(world, draft, model, t, thing(`nat/${encodeURIComponent(t.n.name)}`))) : chosenOf("machine").length ? joinAll(chosenOf("machine"), "nat") : connect([`nat/${encodeURIComponent((where(t) ?? kNodeOf(world, N0().name)).name)}`])) },
    { id: "vm", label: "Machine", icon: "vm", shown: () => makers().length, run: (t) => onNode(t, world.nodes.filter((n) => makers().some((N) => N.name === n.name)), (n) => newGuest(homeOf(n.name), false, t?.what === "network" ? t : null)) },
    { id: "box", label: "Container", icon: "box", shown: () => nodes().some(holds), run: (t) => onNode(t, world.nodes.filter((n) => holds(homeOf(n.name))), (n) => newGuest(homeOf(n.name), true, t?.what === "network" ? t : null)) },
  ];
  const chosenOf = (what) => [...chosen].filter((k) => thing(k)?.what === what);
  const make = (x, t = chosen.size === 1 ? thing([...chosen][0]) : null, spot) => attempt((async () => x.run(t, spot))());
  function drawNew() {
    redraw(news, [h("span", { class: "muted" }, "New:"), ...NEW.filter((x) => x.shown()).map((x) => { const b = btn([icon(x.icon), x.label], () => make(x), "", { "data-key": x.id, "data-new": x.id, title: "Press it, or drag it to its place" }); return b; })]);
  }

  // ---- Joining ----

  /** What happens if all of `keys` go to `to`. `from` is what is left for it: `*` is the only card that each one has. */
  function verdict(keys, to, from) {
    const t = thing(to), one = (d, x) => kJoin(world, d, model, x, t, from === "*" ? (x?.what === "machine" && kCardsOf(d, x.n, x.g).length === 1 ? kOnOf(kCardsOf(d, x.n, x.g)[0]) : undefined) : from);
    if (keys.length === 1) return one(draft, thing(keys[0]));
    const r = kTogether(world, draft, model, keys, one);
    if (!r.does.length) return { why: r.cannot[0] };
    return { does: r.cannot.length ? `Connects ${r.does.length} of ${keys.length} to ${t?.name}. ${r.cannot[0]}` : `Connects ${keys.length} to ${t?.name}`, apply: () => r.next };
  }
  const joinAll = (keys, to, from) => { const x = verdict(keys, to === "nat" ? `nat/${encodeURIComponent(thing(keys[0]).n.name)}` : to, from); return does(x); };
  const everything = () => [...model.nets.keys(), ...[...model.ports.keys()], ...model.nodes.map((n) => n.key), ...(world.nodes.flatMap((n) => n.guests.map((g) => `machine/${encodeURIComponent(n.name)}/${g.id}`)))];
  /** The same as pulling a line, written: all that it can be connected to, and why the rest cannot. */
  function connect(keys) {
    const all = keys.map(thing).filter(Boolean), machines = all.every((t) => t.what === "machine"), single = all.length === 1 && machines ? kCardsOf(draft, all[0].n, all[0].g) : [];
    if (!all.length) return;
    const title = all.length === 1 ? `Connect ${all[0].name}` : `Connect ${plural(all.length, "piece")}`, body = h("div", { class: "fields inner" });
    const how = machines && select(all.length > 1 ? "Their cards" : "Its card", "from", all.length > 1 ? [["", "One more card for each one"], ["*", "Instead of the card that each one has"]] : [["", "One more card"], ...single.map((c, i) => [kOnOf(c), `Card ${i + 1}, instead of ${c.network ?? c.bridge ?? "NAT"}`])], "");
    const looks = h("input", { type: "search", "aria-label": "Find in the list", placeholder: "Find in the list", oninput: () => fill() }), can = h("div", { class: "choices", role: "radiogroup", "aria-label": "Connect to" }), cannot = h("details", { class: "answer" }, h("summary", {}, "What it cannot be connected to, and why"), h("ul", { class: "steps" }));
    const nearby = everything().filter((k) => !keys.includes(k)).map((k) => ({ key: k, t: thing(k) })).filter(({ t }) => t && !(machines && t.what !== "network") && !(all.length === 1 && all[0].what !== "network" && t.what === "machine"));
    function fill() {
      const from = how?.querySelector("select").value || undefined, word = looks.value.trim().toLowerCase(), found = nearby.filter(({ t }) => !word || t.name.toLowerCase().includes(word)).map((x) => ({ ...x, v: verdict(keys, x.key, from) })), good = found.filter((x) => x.v.does), bad = found.filter((x) => x.v.why);
      const label = ({ t }) => `${t.name}${t.what === "network" ? (t.net.vlan ? `, VLAN ${t.net.vlan}` : "") : t.what === "port" ? `, card of ${t.n.name}` : t.what === "machine" ? ", machine" : ", node"}`, now = can.querySelector("input:checked")?.value;
      redraw(can, good.length ? good.slice(0, 60).map((x, i) => h("label", { "data-key": x.key }, h("input", { type: "radio", name: "to", value: x.key, required: true, checked: now ? now === x.key : i === 0 }), h("span", {}, label(x), h("small", {}, x.v.does)))) : [h("p", { class: "muted" }, "There is nothing here that it can be connected to")]);
      cannot.hidden = !bad.length;
      redraw(cannot.lastChild, bad.slice(0, 40).map((x) => h("li", {}, `${label(x)}: ${x.v.why}`)));
    }
    how?.addEventListener("change", fill);
    body.append(...[how, nearby.length > 10 && looks, can, cannot].filter(Boolean));
    fill();
    openDialog(title, body, "Connect", (f) => { const to = f.get("to"), from = f.get("from") || undefined; if (!to) throw new Error("Choose what to connect it to"); const v = verdict(keys, to, from); if (v.why) throw new Error(v.why); setTimeout(() => attempt((async () => does(v))())); });
  }
  const cut = (line) => { const [a, b] = line.split(" "); return does(kPart(world, draft, model, thing(a), thing(b))); };
  function removeAll(keys) {
    const lines = keys.filter((k) => k.includes(" ")), pieces = keys.filter((k) => !k.includes(" "));
    if (lines.length && !pieces.length) {
      const r = lines.reduce((s, l) => { const [a, b] = l.split(" "), x = kPart(world, s.next, model, thing(a), thing(b)); return x.why ? { ...s, why: x.why } : { next: x.apply(), does: [...s.does, x.does], why: s.why }; }, { next: draft, does: [] });
      if (r.does.length) { chosen.clear(); commit(r.next, r.does.length === 1 ? r.does[0] : `${plural(r.does.length, "line")} cut`); } else say(r.why);
      return;
    }
    if (pieces.length > 1) { const r = kTogether(world, draft, model, pieces, (d, t) => kRemove(world, d, model, t)); if (r.does.length) { chosen.clear(); commit(r.next, `${plural(r.does.length, "piece")} ${r.does.length === 1 ? "goes" : "go"} away${r.cannot.length ? `. ${r.cannot[0]}` : ""}`); } else say(r.cannot[0]); return; }
    const t = thing(pieces[0]), x = kRemove(world, draft, model, t);
    if (x.on) {
      openDialog(`Delete ${t.name}`, h("p", {}, `${x.why}. They can be disconnected with it, or moved to another network first.`), "Disconnect them and delete it", () => { const y = kRemove(world, draft, model, t, { all: true }); if (y.why) throw new Error(y.why); chosen.clear(); commit(y.apply(), y.does); }, { danger: true });
      return;
    }
    if (does(x)) chosen.clear();
  }

  // ---- What can be done with a piece ----

  function settings(t) {
    if (t.what === "machine") { const N = homeOf(t.n.name), v = guests(N).find((x) => x.id === t.g.id); return attempt(t.g.box ? editContainer(N, v) : editVm(v)); }
    if (t.what === "port") { const n = t.n; return groupForm(changed(n), kIntentOf(draft, n).bonds.find((b) => b.node === n.own && `oxn-${b.name}` === t.iface), { done: (title, mutate) => commit(kRedo(world, draft, n.name, mutate), title) }); }
    const n = world.nodes.find((x) => kIntentOf(draft, x)?.networks.some((y) => y.name === t.name) && t.net.on.some((o) => o.node.name === x.name));
    return networkForm(changed(n), kIntentOf(draft, n).networks.find((y) => y.name === t.name), { done: (title, mutate) => commit(kRedo(world, draft, n.name, mutate), title) });
  }
  function actions(t) {
    const locked = applying ? "Wait until the changes are applied" : null, connecting = { label: "Connect to…", icon: "plus", why: locked ?? (t.gone ? "It goes away in this drawing" : null), run: () => connect(chosen.has(t.key) && chosen.size > 1 ? [...chosen].filter((k) => !k.includes(" ")) : [t.key]) };
    const cuts = scene.links.filter((l) => (l.from === t.key || l.to === t.key) && l.whole && l.mark !== "gone").map((l) => ({ l, o: thing(l.from === t.key ? l.to : l.from) })).filter((x) => x.o).map(({ l, o }) => { const x = kPart(world, draft, model, thing(l.from), thing(l.to)); return { label: t.what === "machine" ? `Disconnect from ${o.name}` : `Cut from ${o.name}`, icon: "exit", why: locked ?? x.why, run: () => does(x) }; });
    if (t.what === "machine") return [connecting, ...cuts, { label: "Settings…", icon: "edit", why: locked ?? (t.g.may ? null : t.g.why), run: () => settings(t) }, { label: "Open", icon: "open", run: () => { location.hash = placeOf(t.g.id, homeOf(t.n.name)).slice(1); } }];
    const away = (label) => { const x = kRemove(world, draft, model, t); return { label, icon: "trash", danger: true, why: locked ?? (x.on ? null : x.why), run: () => removeAll([t.key]) }; };
    if (t.what === "network") {
      if (t.kind === "nat" || t.kind === "bridge") return [connecting];
      const cannot = t.kind === "shared" ? "The settings of a network between nodes are in the list of Networks" : t.gone ? "It goes away in this drawing" : world.nodes.some((n) => n.manage && n.intent && t.net.on.some((o) => o.node.name === n.name)) ? null : beyond(GO, "networks-manage");
      return [connecting, { label: "Settings…", icon: "edit", why: locked ?? cannot, run: () => settings(t) }, ...cuts.filter((c) => !c.label.startsWith("Disconnect")).slice(0, 8), away("Delete…")];
    }
    if (t.what === "port") {
      const g = kIntentOf(draft, t.n)?.bonds?.find((b) => b.node === t.n.own && (`oxn-${b.name}` === t.iface || b.cards.includes(t.iface))), whole = g && `oxn-${g.name}` === t.iface;
      return [connecting, ...(whole ? [{ label: "Settings…", icon: "edit", why: locked, run: () => settings(t) }, away("Undo the group")] : g ? [{ label: `Take it out of ${g.name}`, icon: "exit", why: locked, run: () => commit(kUngroup(world, draft, t.n, g.name, t.iface), `${t.name} is out of the group ${g.name}`) }] : [])];
    }
    const item = scene.columns[0].items.find((i) => i.key === t.key);
    return [connecting, ...(item?.fold !== undefined ? [{ label: item.fold ? "Hide its cards" : "Show its cards", icon: "port", run: () => fold(t.key) }] : []), { label: "Open", icon: "open", run: () => { location.hash = homeOf(t.name).home.slice(1); } }];
  }
  function fold(key) {
    const item = scene.columns.flatMap((c) => c.items).find((i) => i.key === key);
    if (item?.fold !== undefined) { if (item.fold) { shut.add(key); opened.delete(key); } else { shut.delete(key); opened.add(key); } } else if (opened.has(key)) opened.delete(key); else opened.add(key);
    draw();
  }
  function choose(key, more = false) {
    if (!more) { const only = chosen.size === 1 && chosen.has(key); chosen.clear(); if (only) { draw(); return; } }
    if (chosen.has(key)) chosen.delete(key); else chosen.add(key);
    say(chosen.size > 1 ? `${plural(chosen.size, "piece")} chosen` : chosen.size ? `${nameOf([...chosen][0])} chosen` : "Nothing chosen");
    draw();
  }
  const nameOf = (key) => (key.includes(" ") ? key.split(" ").map((k) => thing(k)?.name).join(" and ") : thing(key)?.name ?? key);

  // ---- Drawing ----

  const rows = (em) => Math.max(8, Math.floor((innerHeight - 220) / (3.4 * em)));
  function draw(force = false) {
    if (gone || !mem.answers.size || !kept.said.size) return;
    // Nothing moves under the hand of whoever is drawing.
    if (held?.on && !force) { late = true; return; }
    late = false;
    if (!world) settle();
    const got = nodes().map((N) => mem.answers.get(N.name) ?? { name: N.name, state: "reading" });
    model = kDrawn(world, draft, got);
    const { em, measure } = ruler(box);
    options(byNode, model.nodes.length > 1 ? model.nodes.map((n) => n.name) : []);
    options(byVlan, [...new Set([...model.nets.values()].map((n) => n.vlan).filter(Boolean))].sort((a, b) => a - b), (v) => `VLAN ${v}`);
    options(byTag, [...new Set(world.nodes.flatMap((n) => n.guests.flatMap((g) => g.tags)))].sort());
    if (ask.get("at")) { const k = ask.get("at"); ask.delete("at"); if (thing(k)) { chosen.add(k); keep.add(k); } }
    // What is chosen does not go into a group while it is.
    for (const k of chosen) if (!k.includes(" ") && !thing(k)) chosen.delete(k);
    scene = kScene(world, draft, model, { rows: rows(em), opened, shut, filter, by: mem.by, keep: new Set([...keep, ...chosen]), order });
    for (const k of chosen) if (k.includes(" ") && !scene.links.some((l) => `${l.from} ${l.to}` === k && l.mark !== "gone")) chosen.delete(k);
    paint(em, measure);
    drawNew();
    drawSide();
  }
  function paint(em, measure) {
    const width = Math.floor(box.clientWidth || 960), finger = matchMedia("(pointer: coarse)").matches, tall = (finger ? 2.75 : 2.25) * em, wants = view !== "list";
    plan = wants ? arrange(scene, { width, em, measure, tall, spot: 0 }) : null;
    if (plan) plan = placed(plan, spots);
    other.hidden = wants && !plan;
    other.textContent = view === "list" ? "See the drawing" : "See as a list";
    tidy.hidden = !plan || !spots.size;
    for (const el of [canvas, over]) el.toggleAttribute("hidden", !plan);
    list.hidden = Boolean(plan);
    const now = JSON.stringify([width, em, tall, scene.columns.map((c) => c.items), scene.links, [...chosen], [...spots], Boolean(plan), Boolean(applying)]);
    if (now === drawn) return;
    drawn = now;
    if (plan) {
      for (const el of [canvas, over]) for (const [k, v] of Object.entries({ width: plan.width, height: plan.height, viewBox: `0 0 ${plan.width} ${plan.height}` })) el.setAttribute(k, v);
      redraw(canvas, picture(scene, plan, { svg, glyph, edit: { chosen, reach: finger ? 1.25 : 0.7 } }));
      redraw(list, []);
    } else redraw(list, inWords());
  }
  /** The same pieces one below another, with what can be done with each one in its menu. */
  function inWords() {
    const joined = neighbours(scene);
    return scene.columns.filter((c) => c.items.length).map((c) => h("section", { "data-key": c.title, "aria-label": c.title }, h("h2", {}, c.title), h("ul", {}, c.items.map((i) => {
      const t = thing(i.key), depth = i.parent ? (c.items.find((x) => x.key === i.parent)?.parent ? 2 : 1) : 0;
      return h("li", { "data-key": i.key, class: `depth-${depth} ${i.mark ?? ""}` }, h("div", { class: "line" }, icon(FACE[i.kind] ?? i.kind),
        i.act ? btn(i.title, () => fold(i.key), "plain grow", { "aria-expanded": String(Boolean(i.open)) }) : h("label", { class: "name grow" }, h("input", { type: "checkbox", checked: chosen.has(i.key), onchange: () => choose(i.key, true) }), i.title),
        i.word && h("small", { class: "word" }, i.word), t && menuButton(() => actions(t), `Actions for ${i.title}`)),
      i.lines.map((l) => h("small", {}, l)), joined.get(i.key)?.length > 0 && h("small", { class: "joined" }, `Joined to ${some(joined.get(i.key), 6)}`));
    }))));
  }

  // ---- Beside the drawing ----

  const KIND = { new: "New", gone: "Goes away", changed: "Changes" };
  function drawSide() {
    undo.disabled = !past.length || Boolean(applying);
    again.disabled = !future.length || Boolean(applying);
    const words = kTold(world, draft), count = words.length;
    drop.disabled = !count || Boolean(applying);
    apply.disabled = !count || Boolean(applying) || draft.clashes.length > 0;
    apply.textContent = count ? `Review and apply (${count})` : "Review and apply";
    const pieces = [...chosen].filter((k) => !k.includes(" ")), one = chosen.size === 1 && thing([...chosen][0]), item = one && scene.columns.flatMap((c) => c.items).find((i) => i.key === one.key);
    about.hidden = view === "list" && !plan && !chosen.size;
    const buttons = (l) => h("div", { class: "line" }, l.map((x) => btn(x.label, x.run, x.danger ? "danger" : "", { why: x.why || undefined })));
    redraw(about, one ? [h("h2", { "data-key": "name" }, one.name), h("ul", { "data-key": "lines" }, [...(item?.lines ?? []), ...(item?.faults ?? []).map((f) => f.text)].map((l) => h("li", {}, l))), buttons(actions(one))]
      : chosen.size === 1 ? [h("h2", { "data-key": "name" }, nameOf([...chosen][0])), buttons([{ label: "Cut this line", danger: true, run: () => removeAll([...chosen]) }])]
      : chosen.size ? [h("h2", { "data-key": "name" }, `${plural(chosen.size, "piece")} chosen`), h("p", { class: "muted" }, some(pieces.map(nameOf), 6)), buttons([{ label: "Connect to…", run: () => connect(pieces) }, { label: "Delete…", danger: true, run: () => removeAll([...chosen]) }, { label: "Choose nothing", run: () => { chosen.clear(); draw(); } }])]
      : [h("p", { class: "muted" }, plan ? "Pull a line from the point of a piece to another one, or press a piece to see what can be done with it." : "Each piece has its actions in its menu. Choose several to connect them together.")]);
    redraw(changes, applying ? progress() : [
      h("h2", { "data-key": "title" }, count ? `${plural(count, "change")}, not applied yet` : "No changes"),
      draft.clashes.length > 0 && h("ul", { class: "notes", "data-key": "clashes" }, draft.clashes.map((c) => h("li", { "data-key": `${c.node} ${c.field} ${c.name}` }, h("p", {}, `You changed ${c.text} on ${c.node}, and somebody else ${c.theirs} meanwhile.`), h("div", { class: "line" }, btn("Keep mine", () => commit(kSettle(world, draft, c, true), "Yours stays")), btn("Take theirs", () => commit(kSettle(world, draft, c, false), "Theirs stays")))))),
      others.length > 0 && h("p", { class: "muted", "data-key": "others" }, `Somebody changed ${some(others)} meanwhile. Your drawing is over what there is now, and nothing of theirs is undone.`),
      count > 0 && h("ul", { class: "drafted", "data-key": "list" }, words.map((x) => h("li", { class: x.kind, "data-key": `${x.key} ${x.text}` }, btn([h("b", {}, KIND[x.kind]), h("span", {}, x.text), ...x.more.map((m) => h("small", {}, m))], () => show(x.key), "plain", { title: "Show it in the drawing" })))),
    ]);
  }
  function show(key) {
    if (!thing(key)) return;
    chosen = new Set([key]);
    draw();
    const el = [...(plan ? canvas : list).querySelectorAll("[data-key]")].find((e) => e.getAttribute("data-key") === key);
    el?.scrollIntoView({ block: "center", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
    el?.querySelector(".piece, input")?.focus({ preventScroll: true });
  }

  // ---- Applying ----

  const NEEDS = "The node could be left out of reach";
  /** What it does in each node, as the nodes themselves say it, and only then it is asked for. */
  async function review(d, title = "Review and apply", submit = "Apply") {
    const all = kOrders(world, d);
    if (!all.length) throw new Error("There is nothing to apply");
    if (all.some((o) => o.count > kMOST)) throw new Error(`At most ${kMOST} machines and networks between nodes of one node can change at once: apply a part of it first`);
    say("Asking the nodes what it would do");
    const got = await Promise.all(all.map(async (o) => { try { return await api(`${homeOf(o.node).base}/networks/drawing/check`, { method: "POST", body: o.body() }); } catch (e) { return { steps: [], guests: [], problems: [e.status === 404 || e.status === 405 ? `${o.node} has an earlier version, that does not know how to do this: update it first` : e.message] }; } }));
    say("");
    const several = new Set(all.map((o) => o.node)).size > 1, problems = got.flatMap((g) => g.problems), risks = got.flatMap((g) => g.networks?.risks ?? []), steps = (l) => h("ul", { class: "steps" }, l.map((x) => h("li", {}, x)));
    const named = (t) => t.replace(/\bvm-(\d+)\b/g, (x, id) => world.nodes.flatMap((n) => n.guests).find((g) => g.id === Number(id))?.name ?? x);
    // The order names each machine, but of the networks it only says that they change.
    const means = kTold(world, d).filter((x) => x.more.length || !x.id);
    openDialog(title, [
      problems.length > 0 && [h("p", {}, h("b", { class: "error" }, "It cannot be done as it is drawn:")), steps(problems.map(named))],
      all.map((o, i) => got[i].steps.length > 0 && [several && h("h3", {}, o.node), h("p", {}, several ? "In this order:" : "This will be done, in this order:"), h("ol", { class: "steps" }, got[i].steps.map((x) => h("li", {}, x.text))),
        got[i].networks?.steps?.length > 0 && h("details", { class: "answer" }, h("summary", {}, "What the node does for it"), steps(got[i].networks.steps.map(named))),
        got[i].networks?.warnings?.length > 0 && [h("p", {}, "Keep in mind:"), steps(got[i].networks.warnings.map(named))],
        got[i].guests.some((g) => g.changes?.some((c) => !c.now)) && [h("p", {}, "It waits for the next start of the machine:"), steps(got[i].guests.flatMap((g) => (g.changes ?? []).filter((c) => !c.now).map((c) => `${g.name}: ${c.text}${c.why ? `. ${c.why}` : ""}`)))]]),
      means.length > 0 && [h("p", {}, "What it means:"), steps(means.map((x) => [x.text, ...x.more].join(". ")))],
      risks.length > 0 && !problems.length && [h("p", {}, h("b", { class: "error" }, "You could lose access to the node:")), steps(risks.map(named)), h("label", { class: "check" }, h("input", { type: "checkbox", name: "accept", required: true }), "I understand and want to go on")],
      got.some((g) => g.networks?.confirm) && h("p", { class: "muted" }, "If the node cannot be reached afterwards, the change of its networks undoes itself within a minute, and nothing else is done."),
    ], problems.length ? "Back to the drawing" : submit, () => { if (!problems.length) { const accept = risks.length > 0; setTimeout(() => attempt(go(d, all, accept, title))); } }, { wide: true, only: problems.length > 0 });
  }
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  /** One node after another. It stops at the first that fails. */
  async function go(before, all, accept, title) {
    applying = { before, title, rows: all.map((o) => ({ node: o.node, state: "waits", steps: [] })) };
    store();
    draw();
    const ids = new Map();
    try {
      for (const [i, o] of all.entries()) {
        const row = applying.rows[i], N = homeOf(o.node);
        for (const x of o.waits.filter((y) => !y.id)) { const v = await api(`${homeOf(x.from).base}/networks/shared`), made = v.networks.find((n) => n.definition.name === x.name && n.definition.cidr === x.cidr); if (!made) throw new Error(`${x.from} did not make ${x.name}`); ids.set(x.name, made.id); }
        row.state = "doing";
        try { await api(`${N.base}/networks/drawing`, { method: "POST", body: { ...o.body(ids), accept_risk: accept } }); } catch (e) { row.steps = [{ text: `The order for ${o.node}`, state: "failed", note: e.message }]; throw e; }
        await follow(N, row);
        // Nobody is looking any more: what is left waits for them, and when they come back it is said.
        if (gone) return;
      }
      await finished();
    } catch (e) { await failed(e); }
  }
  /** Until that order ends. What could leave the node out of reach is confirmed from here: that this page can say it is the proof. */
  async function follow(N, row) {
    let lost = 0, confirmed = null;
    for (;;) {
      if (follows !== token) return;
      let v;
      try { v = await api(`${N.base}/networks/drawing`, { signal: AbortSignal.timeout(8000) }); lost = 0; row.lost = false; } catch (e) {
        if (e.status) throw e;
        row.lost = true;
        lost ||= Date.now();
        if (Date.now() - lost > 180_000) throw new Error(`${N.name} does not answer. If its networks changed, that undoes itself`);
      }
      if (v) {
        row.steps = v.steps;
        const c = v.confirm;
        row.confirm = c && c.id !== confirmed ? c : null;
        if (row.confirm) {
          row.since ??= Date.now();
          const keep = async () => { confirmed = c.id; row.confirm = null; await run(`${N.base}/networks/confirm`, { method: "POST", body: { id: c.id } }); };
          row.keep = keep;
          row.undo = async () => { confirmed = c.id; row.confirm = null; await run(`${N.base}/networks/revert`, { method: "POST" }); };
          // Reaching this point from outside already proves it; with a risk, a person has to look.
          if (!c.person && Date.now() - row.since > 3000) await keep().catch(fail);
        } else row.since = undefined;
        if (v.ended) {
          const bad = v.steps.find((s) => s.state === "failed");
          row.state = bad ? "failed" : "done";
          if (bad) throw new Error(`${bad.text}: ${bad.note}`);
          return;
        }
      }
      if (!gone) drawSide();
      await wait(500);
    }
  }
  /** The machines too, without waiting for the next turn of the page. */
  const look = () => Promise.all([read(true).catch(() => {}), ...new Set(applying.rows.map((r) => homeOf(r.node)))].map(async (N) => {
    if (!N?.vms) return N;
    const [vms, containers] = await Promise.all([api(`${N.base}/vms`).catch(() => null), api(`${N.base}/containers`).catch(() => null)]);
    if (vms) N.vms = vms;
    if (containers) N.containers = containers;
    return adopt(N);
  }));
  async function finished() {
    const notes = applying.rows.flatMap((r) => r.steps.filter((s) => s.note).map((s) => `${s.text}: ${s.note}`)), n = applying.rows.reduce((s, r) => s + r.steps.length, 0);
    await look();
    applying = null;
    [past, future, draft, order, others] = [[], [], kBlank(), new Map(), []];
    chosen.clear();
    refresh();
    say(`Applied: ${plural(n, "step")} done${notes.length ? `. ${notes.join(". ")}` : ""}`);
  }
  /** What is done is not in the draft any more, because the nodes already have it. */
  async function failed(e) {
    if (gone || !applying) return;
    const { before, rows } = applying;
    applying = { before, rows, title: applying.title, ended: true, why: e.message };
    store();
    await look();
    settle();
    draw();
    say(`It stopped: ${e.message}`);
    changes.querySelector("button")?.focus();
  }
  function refresh() {
    settle();
    drawn = "";
    draw();
  }
  const STATES = { waits: ["stopped", "Waits"], doing: ["paused", "Now"], confirm: ["warn", "To be kept"], done: ["running", "Done"], failed: ["failed", "Failed"] };
  function progress() {
    // The step of a machine may have done a part of what it had to, and its note says which.
    const all = applying.rows.flatMap((r) => r.steps), broke = all.find((s) => s.state === "failed"), partly = Boolean(broke?.id), done = all.filter((s) => s.state === "done").length, end = (fn) => () => attempt((async () => { applying = null; [past, future] = [[], []]; refresh(); await fn?.(); })());
    return [h("h2", { "data-key": "title" }, applying.ended ? `It stopped: ${done} of ${plural(all.length || 1, "step")} done` : "Applying"),
      applying.rows.map((r) => h("div", { "data-key": `row ${r.node} ${applying.rows.indexOf(r)}` }, applying.rows.length > 1 && h("h3", {}, r.node), r.lost && !applying.ended && h("p", {}, "It does not answer now. If its networks changed, that undoes itself within a minute."),
        h("ul", { class: "applying" }, (r.steps.length ? r.steps : [{ text: "Its changes", state: r.state === "doing" ? "doing" : "waits" }]).map((s) => h("li", {}, state(...STATES[s.state]), h("span", {}, s.text, s.note && h("small", {}, s.note))))),
        r.confirm?.person && h("div", { class: "line" }, h("p", {}, "Is the node still reached as it has to be? Without an answer, the change undoes itself within a minute."), btn("Keep the change", () => attempt(r.keep()), "primary"), btn("Undo it", () => attempt(r.undo()))))),
      applying.ended && [applying.why !== `${broke?.text}: ${broke?.note}` && h("p", { "data-key": "why" }, applying.why), h("p", { class: "muted", "data-key": "left" }, done ? "What is done stays done, and nothing more was tried." : partly ? "Nothing else was changed." : "Nothing was changed."),
        h("div", { class: "line", "data-key": "ends" }, btn("Go on with the rest", end(() => (kNothing(draft) ? say("There is nothing left to apply") : review(draft))), "primary"), (done > 0 || partly) && btn("Go back to how it was", ((before) => end(() => { const d = kBack(world, before); if (kNothing(d)) { say("It already is as it was"); return undefined; } return review(d, "Go back to how it was", "Go back"); }))(applying.before)), btn("Leave it so", end()))]];
  }
  /** After reading the page again in the middle: the nodes go on, and they say how. */
  async function resume() {
    const { before, nodes: names = [], title } = applying;
    applying = { before, title, rows: names.map((node) => ({ node, state: "waits", steps: [] })) };
    try {
      let going = false;
      for (const row of applying.rows) {
        const v = await api(`${homeOf(row.node).base}/networks/drawing`).catch(() => null);
        if (v) { row.steps = v.steps; going ||= !v.ended; }
        if (gone) return;
        if (v && !v.ended) { await follow(homeOf(row.node), row); if (gone) return; } else if (v) row.state = v.steps.some((s) => s.state === "failed") ? "failed" : "done";
      }
      applying.resumed = going;
      await look();
      settle();
      const left = kRebase(world, draft).draft;
      if (kNothing(left)) await finished(); else throw new Error("The page was closed in the middle. What is done is not in the drawing any more, and the rest is here");
    } catch (e) { await failed(e); }
  }

  // ---- By hand ----

  let boxAt = null, frame = 0, last = null, speed = 0, waits = 0, overKey = null;
  const local = (x, y) => { boxAt ??= canvas.getBoundingClientRect(); return [x - boxAt.left, y - boxAt.top]; };
  const scroller = () => { for (let el = box; el; el = el.parentElement) if (el.scrollHeight > el.clientHeight + 4 && /auto|scroll/.test(getComputedStyle(el).overflowY)) return el; return document.scrollingElement; };
  const groupsOf = () => new Map([...canvas.querySelectorAll(".at")].map((g) => [g.getAttribute("data-key"), g]));
  const boxOf = (key) => plan.boxes.find((b) => b.item.key === key);

  /** Lines of the same network go together a part of their way: it is the one that ends nearer to the hand. */
  function lineAt(e) {
    const [, y] = local(e.clientX, e.clientY), far = (g) => ["from", "to"].reduce((s, k) => s + Math.abs((boxOf(g.getAttribute(`data-${k}`))?.anchor ?? Infinity) - y), 0);
    return document.elementsFromPoint(e.clientX, e.clientY).filter((x) => x.classList.contains("grip")).map((g) => [chosen.has(g.getAttribute("data-line")) ? -1 : far(g), g]).sort((a, b) => a[0] - b[0])[0]?.[1];
  }
  let aim = null;
  function aims(e) {
    if (held) return;
    const g = e.target.classList?.contains("grip") ? lineAt(e)?.previousSibling ?? null : null;
    if (g !== aim) { aim?.classList.remove("aim"); g?.classList.add("aim"); aim = g; }
  }
  function down(e) {
    if (e.button !== 0 || !plan || applying || held) return;
    const at = (name) => e.target.closest?.(`[data-${name}]`)?.getAttribute(`data-${name}`), pull = at("pull"), line = at("line") && lineAt(e)?.getAttribute("data-line"), key = at("of"), fresh = at("new"), touch = e.pointerType !== "mouse";
    if (at("fold") || (touch && !pull && !line && !key && !fresh)) return;
    held = { id: e.pointerId, x: e.clientX, y: e.clientY, touch, add: e.shiftKey || e.ctrlKey || e.metaKey, on: false, kind: fresh ? "new" : pull ? "pull" : line ? "end" : key ? "body" : "box", key: fresh ?? pull ?? line ?? key };
    if (fresh) held.make = NEW.find((x) => x.id === fresh);
    // A finger that moves at once moves the page. A point is only for pulling.
    if (touch && !pull) held.timer = setTimeout(() => { if (held && !held.on) { navigator.vibrate?.(10); begin(); } }, HOLD);
  }
  function begin() {
    held.on = true;
    boxAt = null;
    const { key, kind } = held, among = chosen.has(key) && chosen.size > 1 ? [...chosen].filter((k) => !k.includes(" ") && thing(k)?.what === thing(key)?.what) : [key];
    if (kind === "end") {
      const [a, b] = key.split(" "), [x] = local(held.x, held.y), [from, to] = [boxOf(a), boxOf(b)], near = Math.abs(x - from.x - from.w) < Math.abs(x - to.x);
      // The end that is nearer to the hand comes off, and the other one stays. Of a machine it is always the one of the network: it is the machine that moves.
      Object.assign(held, near || b.startsWith("machine/") ? { stays: b, off: a } : { stays: a, off: b });
      held.keys = [held.stays];
    } else if (kind === "pull" || kind === "body") held.keys = among;
    closeAll();
    canvas.classList.add("busy");
    document.body.append(tip);
    judge();
    if (kind === "new") { held.ghost = h("div", { class: "carried" }, held.make.label); document.body.append(held.ghost); }
    move(held);
  }
  const closeAll = () => document.dispatchEvent(new Event("pointerdown"));
  /** What each piece in sight answers, once and before anything moves. */
  function judge() {
    held.groups = groupsOf();
    held.says = new Map();
    if (held.kind === "box" || held.kind === "new") return;
    for (const b of plan.boxes) {
      const k = b.item.key;
      if (held.keys.includes(k) || (held.kind === "end" && k === held.off)) continue;
      const v = b.item.group ? { group: true } : held.kind === "end" ? moving(k) : verdict(held.keys, k, held.kind === "body" ? "*" : undefined);
      held.says.set(k, v);
      const g = held.groups.get(k);
      if (held.kind !== "body") { g?.classList.toggle("can", Boolean(v.does)); g?.classList.toggle("cannot", Boolean(v.why)); }
    }
    if (held.kind === "end") [...canvas.querySelectorAll(".wire")].find((w) => w.getAttribute("data-key") === held.key)?.classList.add("off");
  }
  /** A line that goes from one piece to another by one of its ends. */
  function moving(to) {
    const [stays, off] = [thing(held.stays), thing(held.off)], t = thing(to);
    if (!stays || !t) return { why: "It is a group of the drawing: open it and choose a piece" };
    if (stays.what === "machine") return kJoin(world, draft, model, stays, t, kOnOf(kCardsOf(draft, stays.n, stays.g).find((c) => (c.network ?? c.bridge ?? "NAT") === off.name) ?? {}));
    if (off.what === "machine" || off.what === "network") {
      const first = kPart(world, draft, model, stays, off);
      if (first.why) return first;
      const next = first.apply(), x = kJoin(world, next, kDrawn(world, next, [...mem.answers.values()]), stays, t);
      return x.why ? x : { ...x, does: `${first.does}. ${x.does}` };
    }
    return kJoin(world, draft, model, stays, t);
  }
  function move(e) {
    if (!held || (e.pointerId !== undefined && e.pointerId !== held.id)) return;
    [held.nx, held.ny] = [e.clientX ?? e.x, e.clientY ?? e.y];
    if (!held.on) {
      const far = Math.hypot(held.nx - held.x, held.ny - held.y);
      if (held.touch && held.timer && far > 10) { clearTimeout(held.timer); held = null; return; }
      if (far < 5 || (held.touch && held.timer)) return;
      begin();
      return;
    }
    frame ||= requestAnimationFrame(follow1);
  }
  /** At most once in each picture of the screen, and nothing else is measured nor drawn again. */
  function follow1() {
    frame = 0;
    if (!held?.on) return;
    const { nx, ny, kind } = held, began = performance.now();
    const view1 = held.scroller ??= scroller(), top = view1 === document.scrollingElement ? 0 : held.top ??= view1.getBoundingClientRect().top, low = view1 === document.scrollingElement ? innerHeight : held.low ??= view1.getBoundingClientRect().bottom;
    speed = ny < top + EDGE ? -Math.ceil((top + EDGE - ny) / 5) : ny > low - EDGE ? Math.ceil((ny - low + EDGE) / 5) : 0;
    if (speed) { const was = view1.scrollTop; view1.scrollTop += Math.max(-14, Math.min(14, speed)); if (view1.scrollTop !== was) { boxAt = null; frame ||= requestAnimationFrame(follow1); } }
    const [x, y] = local(nx, ny), inside = x > -8 && y > -8 && x < plan.width + 8 && y < plan.height + 40;
    if (kind === "box") {
      const [sx, sy] = held.from ??= local(held.x, held.y);
      over.replaceChildren(svg("rect", { class: "frame", x: Math.min(x, sx), y: Math.min(y, sy), width: Math.abs(x - sx), height: Math.abs(y - sy) }));
      return;
    }
    const at = inside ? under(plan, x, y, kind === "body" || kind === "new" ? 0 : SNAP, new Set(held.keys ?? [])) : null, k = at?.item.key ?? null, v = k && (held.says.get(k) ?? {});
    if (k !== overKey) {
      if (overKey) held.groups.get(overKey)?.classList.remove("target", "refused");
      if (k) held.groups.get(k)?.classList.add(kind === "new" || v.does ? "target" : v.why ? "refused" : "over");
      overKey = k;
      clearTimeout(waits);
      const text = kind === "new" ? (at ? `${held.make.label}: here, on ${at.item.title}` : "") : v?.does ?? v?.why ?? (at?.item.group ? (at.item.open ? "" : "Wait a moment, and it opens") : kind === "end" ? `Let it go here to cut it from ${nameOf(held.off)}` : "");
      tip.hidden = !text;
      tip.textContent = text;
      tip.className = `tip ${v?.why ? "no" : ""}`;
    }
    // Over a group that is closed, without moving for a moment, it opens.
    if (k && (at.item.group || at.item.fold === false) && !at.item.open && at.item.act !== "find" && !(Math.hypot(nx - (held.rx ?? -99), ny - (held.ry ?? -99)) < 6)) {
      [held.rx, held.ry] = [nx, ny];
      clearTimeout(waits);
      waits = setTimeout(() => { if (held?.on && overKey === k) fold1(k); }, OPENS);
    }
    const near = `translate(${Math.min(nx + 14, innerWidth - 300)}px, ${ny + 18}px)`;
    tip.style.transform = near;
    if (held.ghost) held.ghost.style.transform = `translate(${nx + 12}px, ${ny - 12}px)`;
    if (kind === "body") for (const key of held.keys) held.groups.get(key)?.setAttribute("transform", `translate(${nx - held.x} ${(y - (held.from ??= local(held.x, held.y))[1]).toFixed(1)})`);
    if (kind === "pull" || kind === "end") {
      const lines = held.keys.map((key) => {
        const b = boxOf(key), [px, py] = v?.does ? nearest(at, b) : [x, y], mine = dots(b).sort((p, q) => Math.hypot(p[0] - px, p[1] - py) - Math.hypot(q[0] - px, q[1] - py))[0] ?? [b.x + b.w, b.anchor];
        return `M${mine[0].toFixed(1)} ${mine[1].toFixed(1)}L${px.toFixed(1)} ${py.toFixed(1)}`;
      }).join("");
      if (!held.line) { held.line = svg("path", { class: "pulled" }); held.end = svg("circle", { class: "end", r: 4 }); over.replaceChildren(held.line, held.end); }
      held.line.setAttribute("d", lines);
      const [ex, ey] = v?.does ? nearest(at, boxOf(held.keys[0])) : [x, y];
      held.end.setAttribute("cx", ex);
      held.end.setAttribute("cy", ey);
      held.line.setAttribute("class", `pulled ${v?.does ? "good" : v?.why ? "no" : ""}`);
    }
    canvas.dataset.slowest = Math.max(Number(canvas.dataset.slowest ?? 0), performance.now() - began).toFixed(2);
  }
  /** The point of a piece that looks to the other one. */
  const nearest = (at, b) => (at.x > b.x + b.w / 2 ? [at.x, at.anchor] : [at.x + at.w, at.anchor]);
  /** The same drawing with that group open, and what is held goes on in the hand. */
  function fold1(k) {
    const item = boxOf(k)?.item;
    if (item?.fold !== undefined) { shut.delete(k); }
    opened.add(k);
    draw(true);
    overKey = null;
    boxAt = null;
    judge();
    canvas.classList.add("busy");
    frame ||= requestAnimationFrame(follow1);
  }
  function up(e) {
    if (!held || (e.pointerId !== undefined && e.pointerId !== held.id)) return;
    const was = held;
    clearTimeout(was.timer);
    if (!was.on) {
      held = null;
      if (e.type !== "pointerup" || was.kind === "new") return;
      if (was.kind === "box") { if (chosen.size) { chosen.clear(); draw(); } return; }
      const item = was.kind === "body" && boxOf(was.key)?.item;
      if (item?.group) fold(was.key); else choose(was.key, was.add);
      return;
    }
    if (frame) { cancelAnimationFrame(frame); frame = 0; }
    [was.nx, was.ny] = [e.clientX ?? was.nx, e.clientY ?? was.ny];
    const [x, y] = local(was.nx, was.ny), key = overKey, v = key && was.says.get(key), good = e.type === "pointerup", em = plan.em, inside = x > -8 && y > -8 && x < plan.width + 8;
    let after = null;
    if (good && was.kind === "box") {
      const [sx, sy] = was.from ?? local(was.x, was.y), r = { x: Math.min(x, sx), y: Math.min(y, sy), w: Math.abs(x - sx), h: Math.abs(y - sy) };
      const got = plan.boxes.filter((b) => !b.item.group && b.item.ties && r.x < b.x + b.w && b.x < r.x + r.w && r.y < b.y + b.h && b.y < r.y + r.h).map((b) => b.item.key);
      // With a machine among them it is about machines: a rectangle takes also what is behind.
      const machines = got.filter((k) => k.startsWith("machine/"));
      chosen = new Set([...(was.add ? chosen : []), ...(machines.length ? machines : got)]);
      say(`${plural(chosen.size, "piece")} chosen`);
    } else if (good && was.kind === "new") after = () => { if (inside) make(was.make, key ? thing(key) : null, key ? undefined : [x / em, y / em]); };
    else if (good && was.kind === "body") {
      if (v?.does) {
        const t = thing(was.keys[0]);
        // With several cards it is not known which one moves, and that is asked.
        after = () => (was.keys.length === 1 && t?.what === "machine" && kCardsOf(draft, t.n, t.g).length > 1 ? connect(was.keys) : does(v));
      } else if (v?.why) after = () => { say(v.why); hint([was.nx, was.ny], v.why); };
      else if (!key && inside) {
        const [, fy] = was.from ?? local(was.x, was.y);
        for (const k of was.keys) { const b = boxOf(k); spots.delete(k); spots.set(k, [(b.x + was.nx - was.x) / em, (b.y + y - fy) / em]); }
        keepPlaces(spots);
        say(`${was.keys.length > 1 ? plural(was.keys.length, "piece") : nameOf(was.key)} stays there`);
      }
    } else if (good) {
      if (v?.does) after = () => does(v);
      else if (v?.why) after = () => { say(v.why); hint([was.nx, was.ny], v.why); };
      else if (was.kind === "end" && !key) after = () => cut(was.key);
      else say("Nothing was joined");
    } else say("Nothing was changed");
    const waited = late;
    stopHold();
    drawn = "";
    draw();
    // What the nodes answered meanwhile comes now, once what was in the hand is done.
    if (waited) setTimeout(() => { if (!gone && !held && !applying) { settle(); draw(); } });
    if (after) attempt((async () => after())());
  }
  function stopHold() {
    clearTimeout(waits);
    held?.ghost?.remove();
    for (const g of held?.groups?.values() ?? []) { g.classList.remove("can", "cannot", "target", "refused", "over"); g.removeAttribute("transform"); }
    canvas.classList.remove("busy");
    for (const w of canvas.querySelectorAll(".off")) w.classList.remove("off");
    over.replaceChildren();
    tip.remove();
    tip.hidden = true;
    held = null;
    overKey = null;
    boxAt = null;
    // The click that comes after is of the dropping.
    const eat = (x) => { x.preventDefault(); x.stopPropagation(); };
    addEventListener("click", eat, { capture: true, once: true });
    setTimeout(() => removeEventListener("click", eat, { capture: true }), 0);
  }
  /** Why not, beside the hand, for a moment. */
  function hint([x, y], text) {
    const el = h("div", { class: "tip no" }, text);
    document.body.append(el);
    el.style.transform = `translate(${Math.max(8, Math.min(x + 14, innerWidth - 300))}px, ${Math.min(y + 18, innerHeight - 80)}px)`;
    const end = () => { el.remove(); removeEventListener("pointerdown", end, true); };
    addEventListener("pointerdown", end, true);
    setTimeout(end, 6000);
  }

  // ---- With the keyboard ----

  function keys(e) {
    if (gone || document.querySelector("dialog[open], .menu")) return;
    if (e.key === "Escape") { if (held) { if (held.on) up({ type: "cancel" }); else held = null; e.preventDefault(); } else if (chosen.size && !e.target.closest?.("input")) { chosen.clear(); draw(); } return; }
    if (e.target.closest?.("input:not([type=checkbox]), select, textarea")) return;
    if ((e.ctrlKey || e.metaKey) && !e.altKey && ["z", "y"].includes(e.key.toLowerCase())) { e.preventDefault(); if (!held) (e.shiftKey || e.key.toLowerCase() === "y" ? again : undo).click(); return; }
    if (e.ctrlKey || e.metaKey || e.altKey || applying || held) return;
    if (e.key === "Delete" && chosen.size) { e.preventDefault(); attempt((async () => removeAll([...chosen]))()); return; }
    const key = e.target.closest?.("[data-of]")?.getAttribute("data-of"), b = key && plan && boxOf(key);
    if (!b) return;
    const go = (to) => { if (to) { e.preventDefault(); [...canvas.querySelectorAll("[data-of]")].find((x) => x.getAttribute("data-of") === to.item.key)?.focus(); } }, side1 = { ArrowLeft: -1, ArrowRight: 1 }[e.key], mine = plan.boxes.filter((x) => x.col === b.col);
    if (e.key === "Enter" || e.key === " ") { e.preventDefault(); if (b.item.group) fold(key); else choose(key, e.shiftKey || e.key === " "); }
    else if (e.key === "ArrowUp" || e.key === "ArrowDown") go(mine[mine.indexOf(b) + (e.key === "ArrowUp" ? -1 : 1)]);
    else if (side1) go(plan.boxes.filter((x) => x.col === b.col + side1).sort((x, y) => Math.abs(x.anchor - b.anchor) - Math.abs(y.anchor - b.anchor))[0]);
    else if (e.key.toLowerCase() === "c" && !b.item.group) { e.preventDefault(); connect(chosen.has(key) && chosen.size > 1 ? [...chosen].filter((k) => !k.includes(" ")) : [key]); }
    else if (e.key === "Delete" && !b.item.group) { e.preventDefault(); attempt((async () => removeAll([key]))()); }
    else if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) { const t = thing(key), r = e.target.getBoundingClientRect(); if (t) { e.preventDefault(); showMenu(r.left + 20, r.top + 20, actions(t), e.target.closest("[data-of]")); } }
  }
  canvas.addEventListener("contextmenu", (e) => { const el = e.target.closest?.("[data-of]"), t = el && thing(el.getAttribute("data-of")); if (held?.touch || matchMedia("(pointer: coarse)").matches) { e.preventDefault(); return; } if (t) { e.preventDefault(); showMenu(e.clientX, e.clientY, actions(t), el); } });
  canvas.addEventListener("click", (e) => { const k = e.target.closest?.("[data-fold]")?.getAttribute("data-fold"); if (k) fold(k); });
  canvas.addEventListener("dragstart", (e) => e.preventDefault());
  canvas.addEventListener("pointerdown", down);
  canvas.addEventListener("pointermove", aims);
  canvas.addEventListener("pointerleave", aims);
  news.addEventListener("pointerdown", down);
  // While something is in the hand the page stays, and otherwise a finger moves it.
  const still = (e) => { if (held?.on || (held && !held.timer && held.touch)) e.preventDefault(); };
  for (const el of [canvas, news]) el.addEventListener("touchmove", still, { passive: false });
  const moved = () => { boxAt = null; };
  const heard = [["pointermove", move], ["pointerup", up], ["pointercancel", up], ["blur", () => { if (held?.on) up({ type: "cancel" }); }], ["keydown", keys]];
  for (const [what, fn] of heard) addEventListener(what, fn);
  addEventListener("scroll", moved, { capture: true, passive: true });
  for (const what of ["pointerover", "pointerleave", "focusin", "focusout"]) canvas.addEventListener(what, (e) => {
    if (held) return;
    const k = what === "pointerleave" || what === "focusout" ? null : e.target.closest?.("[data-of]")?.getAttribute("data-of") ?? null;
    if (k === last) return;
    last = k;
    for (const w of canvas.querySelectorAll(".wire")) w.classList.toggle("lit", k !== null && (w.getAttribute("data-from") === k || w.getAttribute("data-to") === k));
  });

  const watch = new ResizeObserver(() => { const now = `${box.clientWidth} ${innerHeight}`; if (now !== sized) { sized = now; requestAnimationFrame(() => draw()); } });
  watch.observe(box);
  let started = false;
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("p", { class: "path crumbs" }, h("a", { href: MAP }, "Whole map"), h("span", {}, "Edit")), h("h1", { tabindex: "-1" }, "Edit the networks"), said), h("div", { class: "tools" }, undo, again, drop, other, close, apply)),
      news, bar, h("div", { class: "map-desk" }, h("div", { class: "map-sheet" }, box, list), side)],
    async update() {
      await read();
      if (gone) return;
      if (!started) { started = true; world = { nodes: nodes().map((N) => asNode(N, kept.said.get(N.name) ?? {})) }; if (applying) { attempt(resume()); draw(); return; } }
      if (held?.on) { late = true; return; }
      if (!applying?.rows || applying.ended) settle();
      draw();
    },
    stop() {
      gone = true;
      watch.disconnect();
      if (held) stopHold();
      tip.remove();
      for (const [what, fn] of heard) removeEventListener(what, fn);
      removeEventListener("scroll", moved, { capture: true });
    },
  };
}
