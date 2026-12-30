// What somebody draws in the map before it is applied: what can be joined to what and why not, the changes in words, and what
// becomes of them when somebody else changes the networks meanwhile. Nothing here knows of the page nor asks the server.
//
// A world is what the nodes said: `{ nodes: [{ name, own, mark, up, manage, why, busy, revision, intent, interfaces, view, guests }] }`, where `own` is
// how the node calls itself in its networks, `mark` what the others know it by, and each guest `{ id, name, box, may, why, cards, ips }`.
// A draft has, of each node, what it started from (`base`, `had`) and what is wanted (`want`, `now`): with both, it can always be
// told apart what somebody drew from what somebody else did.

import { KINDS, build, fits, inOrder, keyOf, machineItem, netItem, nodeItem, plural, portItem, portsInOrder, readKey, some } from "./paths.js";

const GROUP = "oxn-", copy = (x) => (x === undefined ? x : JSON.parse(JSON.stringify(x)));
/** The same whatever the order of its fields is, and with what is not said and what is empty as one thing. */
const plain = (x) => (Array.isArray(x) ? x.map(plain) : x && typeof x === "object" ? Object.fromEntries(Object.keys(x).sort().map((k) => [k, plain(x[k])]).filter(([, v]) => !(v === undefined || v === null || v === false || v === "" || (Array.isArray(v) && !v.length)))) : x);
export const same = (a, b) => JSON.stringify(plain(a)) === JSON.stringify(plain(b));
export const NAME = /^[a-z][a-z0-9-]{0,10}$/;
/** As many as the server takes in one order. */
export const MOST = 64;

export const blank = () => ({ v: 1, nodes: {}, between: [], clashes: [] });
export const nothing = (d) => !Object.keys(d.nodes).length && !d.between.length;
export const nodeOf = (w, name) => w.nodes.find((n) => n.name === name);
export const intentOf = (d, n) => d.nodes[n.name]?.want ?? n.intent;
export const cardsOf = (d, n, g) => d.nodes[n.name]?.cards[g.id]?.now ?? g.cards;
const guestOf = (n, id) => n?.guests.find((g) => g.id === Number(id));
/** What a card is on: `nat`, `net:NAME` or `bridge:NAME`. */
export const onOf = (c) => (c.network ? `net:${c.network}` : c.bridge ? `bridge:${c.bridge}` : "nat");
/** The address of a card and its place are given by the node, and are not a change. */
const cardsAs = (l) => l.map(({ mac, slot, ...c }) => c);
const nameOn = (on) => (on === "nat" ? "NAT" : on.slice(on.indexOf(":") + 1));
const overOf = (net, n) => net.kind.vlan?.interfaces?.[n.own];
/** The name of a card or of a group as it is read. */
const read = (i) => (i.startsWith(GROUP) ? `the group ${i.slice(GROUP.length)}` : i);
const listed = (l) => some(l, 6);

/** Leaves out what is as it was. */
function tidy(d) {
  for (const [name, n] of Object.entries(d.nodes)) {
    if (n.want && same(n.want, n.base)) n.want = n.base = n.revision = null;
    for (const [id, c] of Object.entries(n.cards)) if (same(cardsAs(c.had), cardsAs(c.now))) delete n.cards[id];
    if (!n.want && !Object.keys(n.cards).length) delete d.nodes[name];
  }
  d.between = d.between.filter((b) => !(b.id && same([...b.had].sort(), [...b.nodes].sort())) && (b.id || b.nodes.length));
  d.clashes = d.clashes.filter((c) => d.nodes[c.node]);
  return d;
}
const entry = (d, name) => (d.nodes[name] ??= { revision: null, base: null, want: null, cards: {} });
/** `fn` gets the networks of that node as they are wanted, to change them. */
export function redo(w, was, name, fn) {
  const d = copy(was), n = nodeOf(w, name), e = entry(d, name);
  if (!e.want) Object.assign(e, { revision: n.revision, base: copy(n.intent), want: copy(n.intent) });
  fn(e.want);
  return tidy(d);
}
function recard(w, was, name, id, now) {
  const d = copy(was), g = guestOf(nodeOf(w, name), id), e = entry(d, name);
  (e.cards[id] ??= { name: g.name, box: g.box, had: copy(g.cards), now: null }).now = now;
  return tidy(d);
}

// ---- What each piece is ----

/** What a key of the map means here, or null if it is only a group of the drawing. */
export function thing(w, model, key) {
  const [kind, a, b] = readKey(key ?? "");
  if (kind === "machine") { const n = nodeOf(w, a), g = guestOf(n, b); return g ? { what: "machine", key, n, g, name: g.name } : null; }
  if (kind === "port") { const p = model.ports.get(key), n = nodeOf(w, a); return p && n ? { what: "port", key, n, p, name: p.title, iface: b, card: n.interfaces.find((i) => i.name === b) } : null; }
  if (kind === "node") { const n = nodeOf(w, a); return n ? { what: "node", key, n, name: a } : null; }
  if (["network", "nat", "bridge"].includes(kind)) { const net = model.nets.get(key); return net ? { what: "network", key, net, kind: net.kind, name: net.name, gone: net.mark === "gone" } : null; }
  return null;
}
const hereOn = (t, n) => t.net.on.find((o) => o.node.name === n.name && !o.gone);
const targetOf = (t) => (t.kind === "nat" ? "nat" : `${t.kind === "bridge" ? "bridge" : "net"}:${t.name}`);
const freshCard = (g, on) => (on === "nat" ? (g.box ? { mode: "nat", ports: [] } : { mode: "user", forwards: [] }) : on.startsWith("bridge:") ? { mode: "bridge", bridge: nameOn(on) } : g.box ? { mode: "named", network: nameOn(on) } : { mode: "named", network: nameOn(on), addresses: [], any_address: false, dhcp_server: false });
const no = (why) => ({ why });
const mayNot = (n) => (!n.up ? `${n.name} does not answer now` : !n.manage ? n.why : n.busy ? `${n.name} has a change of its networks that nobody has kept yet` : !n.intent ? `The network module of ${n.name} is not answering` : null);

/** Why a card cannot go in a group: the same as in the list of cards. */
function taken(n, want, i) {
  const ours = new Set(want.networks.map((x) => x.name)), others = i.users.filter((u) => !ours.has(u) && !n.intent.networks.some((x) => x.name === u) && !u.startsWith(GROUP));
  const held = want.bonds?.find((b) => b.node === n.own && b.cards.includes(i.name));
  if (held) return `it is already in the group ${held.name}`;
  if (i.needed) return "the node needs it for itself";
  if (i.keeper) return `it is kept by ${i.keeper}`;
  if (others.length) return `it is used by ${others.join(", ")}`;
  return i.whole ? null : "the node does not let networks have it whole";
}
const move = (want, own, from, to) => { for (const x of want.networks) { const on = x.kind.vlan?.interfaces; if (on && from.includes(on[own])) on[own] = to; } };

// ---- What can be joined ----

const ORDER = ["machine", "network", "port", "node"];
/**
 * Whether these two can be joined: `{ why }` if not, and otherwise `{ does, apply(more) }`, where `ask` says what else has to be written.
 * `from` is what the card was on when its line is moved and not a new one.
 */
export function join(w, d, model, a, b, from) {
  if (!a || !b) return no("It is a group of the drawing: open it and choose a piece");
  if (a.key === b.key) return no("It is the same piece");
  if (ORDER.indexOf(a.what) > ORDER.indexOf(b.what)) [a, b] = [b, a];
  if (a.gone || b.gone) return no(`${(a.gone ? a : b).name} goes away in this drawing`);
  const how = JOINS[`${a.what} ${b.what}`];
  return typeof how === "string" ? no(how) : how(w, d, model, a, b, from);
}
const JOINS = {
  "machine network": plug,
  "machine machine": "Two machines are joined by a network: connect both to the same one",
  "machine port": "A machine goes on a network, and the network goes out by the card: connect each one to the network",
  "machine node": (w, d, m, a, b) => no(a.n === b.n ? "It is already on that node" : "A machine goes to another node from its own page, with Move"),
  "network network": (w, d, m, a, b) => no([a, b].some((t) => t.kind === "nat") ? `NAT is of each machine by itself, and not of a network: connect ${(a.kind === "nat" ? b : a).name} to a card, or its machines to NAT too`
    : "Two networks are joined by a machine that has a card on each one, and works as the router"),
  "network port": way,
  "network node": stay,
  "port port": gather,
  "port node": (w, d, m, a, b) => no(a.n === b.n ? "It is a card of that node" : "It is a card of another node"),
  "node node": (w, d, m, a, b) => {
    const bad = [a.n, b.n].map(mayNot).find(Boolean) ?? [[a, b], [b, a]].map(([x, y]) => !x.n.view?.nodes.some((o) => o.fingerprint === y.n.mark) && `${x.name} is not paired with ${y.name}`).find(Boolean);
    return bad ? no(bad) : { does: `Makes a network between ${a.name} and ${b.name}`, ask: { what: "between", nodes: [a.name, b.name] }, apply: (more) => between(w, d, { ...more, nodes: more.nodes ?? [a.name, b.name] }) };
  },
};

function plug(w, d, model, { n, g }, t, from) {
  const to = targetOf(t), now = cardsOf(d, n, g), most = g.box ? 4 : 8;
  if (!g.may) return no(g.why);
  if (g.away) return no(`${g.name} is a copy without its networks: decide first in its page whether it can be connected`);
  if (!hereOn(t, n)) {
    if (t.kind === "shared") return no(`${t.name} is not on ${n.name}: join the node ${n.name} to it first`);
    if (t.kind === "vlan" || t.kind === "vxlan") return no(`${t.name} is not on ${n.name}, where ${g.name} is${t.kind === "vlan" ? ": join it first to a card of that node" : ""}`);
    return no(`${t.name} is only inside ${t.net.of ?? t.net.on[0]?.node.name}, and ${g.name} is on ${n.name}`);
  }
  if (now.some((c) => onOf(c) === to)) return no(`${g.name} is already on ${t.name}`);
  if (g.box && t.kind === "bridge") return no("A container cannot use a bridge that was made outside Oxhive");
  const at = from ? now.findIndex((c) => onOf(c) === from) : -1;
  if (at < 0 && now.length >= most) return no(`${g.name} has ${most} cards, and there is no room for one more: move one of them`);
  const card = freshCard(g, to);
  return at < 0 ? { does: `Connects ${g.name} to ${t.name}`, apply: () => recard(w, d, n.name, g.id, [...now, card]) }
    : { does: `Moves ${g.name} from ${nameOn(from)} to ${t.name}`, apply: () => recard(w, d, n.name, g.id, now.map((c, i) => (i === at ? { ...(c.slot === undefined ? {} : { slot: c.slot }), ...(c.mac && !g.box ? { mac: c.mac } : {}), ...card } : c))) };
}

const OWN_WAY = { nat: "NAT goes out by wherever the node goes out: it has no card of its own", bridge: "It was made outside Oxhive: its card is chosen where it was made", shared: "A network between nodes goes encrypted by wherever each node goes out: it has no card of its own", vxlan: "A tunnel between nodes goes by wherever each node goes out: it has no card of its own" };
function way(w, d, model, t, port) {
  const { n, p, iface, card } = port, bad = mayNot(n);
  if (OWN_WAY[t.kind]) return no(OWN_WAY[t.kind]);
  if (bad) return no(bad);
  const want = intentOf(d, n), mine = want.networks.find((x) => x.name === t.name), here = hereOn(t, n), over = here && mine && overOf(mine, n);
  if (p.mark === "gone") return no(`${p.title} goes away in this drawing`);
  if (t.kind === "local" && !here) return no(`${t.name} is only inside ${t.net.on[0]?.node.name}, and ${p.title} is a card of ${n.name}`);
  if (over === iface) return no(`${t.name} already goes out by ${p.title}`);
  const held = want.bonds?.find((b) => b.node === n.own && b.cards.includes(iface));
  if (held) return no(`${p.title} is part of the group ${held.name}: connect it to the group`);
  if (card && !card.whole && !card.tagged) return no(`The node does not let networks use ${p.title}${card.needed ? ": it needs it for itself" : ""}`);
  if (!here && mine) return no(`${n.name} already has another network called ${t.name}`);
  const used = want.networks.filter((x) => x.name !== t.name && overOf(x, n) === iface), whole = card?.whole ?? true;
  const place = (vlan) => {
    const other = used.find((x) => (x.kind.vlan.vlan ?? null) === vlan);
    if (other) throw new Error(vlan === null ? `${other.name} already has all of ${p.title}: write a VLAN` : `${other.name} already is VLAN ${vlan} of ${p.title}`);
    if (vlan === null && !whole) throw new Error(`The node uses ${p.title} for itself: networks can only go by it with a VLAN`);
  };
  if (!here) {
    // The same network in one more node: with another VLAN it would be another one.
    const from = w.nodes.filter((x) => x.intent).map((x) => intentOf(d, x)?.networks.find((y) => y.name === t.name && y.kind.vlan && (y.kind.vlan.vlan ?? null) === (t.net.vlan ?? null))).find(Boolean);
    if (!from) return no(`It is not known how ${t.name} is`);
    return { does: `Takes ${t.name} also to ${n.name}, by ${p.title}`, apply: () => { place(from.kind.vlan.vlan ?? null); return redo(w, d, n.name, (i) => i.networks.push({ ...copy(from), fronts: undefined, door: undefined, kind: { vlan: { vlan: from.kind.vlan.vlan ?? null, interfaces: { [n.own]: iface } } } })); } };
  }
  const vlan = mine.kind.vlan?.vlan ?? null;
  return {
    does: `${t.name} goes out by ${p.title}`, ask: { what: "way", name: t.name, by: p.title, vlan, whole, used: used.map((x) => ({ name: x.name, vlan: x.kind.vlan.vlan ?? null })), gives: Boolean(mine.dhcp) },
    apply: ({ vlan: v = vlan } = {}) => {
      place(v);
      return redo(w, d, n.name, (i) => { const x = i.networks.find((y) => y.name === t.name); x.kind = { vlan: { vlan: v, interfaces: { ...x.kind.vlan?.interfaces, [n.own]: iface } } }; delete x.dhcp; });
    },
  };
}

function stay(w, d, model, t, { n }) {
  const bad = mayNot(n);
  if (bad) return no(bad);
  if (t.kind === "nat") return no("NAT of each node is always there");
  if (OWN_WAY[t.kind] && t.kind !== "shared") return no(t.kind === "vxlan" ? "The nodes of a tunnel are written in its settings" : OWN_WAY.bridge);
  if (t.kind === "shared") return member(w, d, model, t, n);
  if (!hereOn(t, n)) return no(t.kind === "vlan" ? `Connect it to one of the cards of ${n.name}` : `${t.name} is only inside ${t.net.on[0]?.node.name}: a network between nodes is another kind`);
  if (t.kind === "local") return no(`${t.name} is already only inside ${n.name}`);
  return { does: `${t.name} stays only inside ${n.name}`, apply: () => inside(w, d, n, t.name) };
}
const inside = (w, d, n, name) => redo(w, d, n.name, (i) => { i.networks.find((x) => x.name === name).kind = { local: { node: n.own } }; });

function gather(w, d, model, a, b) {
  if (a.n !== b.n) return no("They are cards of different nodes");
  const n = a.n, bad = mayNot(n), want = intentOf(d, n);
  if (bad) return no(bad);
  const groups = [a, b].map((x) => want.bonds?.find((g) => g.node === n.own && GROUP + g.name === x.iface));
  if (groups[0] && groups[1]) return no("They are two groups: undo one of them first");
  const cards = [a, b].filter((x, i) => !groups[i]), group = groups[0] ?? groups[1];
  for (const c of cards) {
    if (!c.card || c.p.kind === "group") return no(`${c.name} was made outside Oxhive`);
    const why = taken(n, want, c.card);
    if (why) return no(`${c.name} cannot be in a group: ${why}`);
  }
  if (group) return { does: `Puts ${cards[0].name} in the group ${group.name}`, apply: () => redo(w, d, n.name, (i) => { i.bonds.find((g) => g.name === group.name && g.node === n.own).cards.push(cards[0].iface); move(i, n.own, [cards[0].iface], GROUP + group.name); }) };
  return { does: `Groups ${a.name} and ${b.name}`, ask: { what: "group", node: n.name, cards: [a.iface, b.iface] }, apply: (more) => bond(w, d, n, more) };
}
/** A new group of cards, with the networks that were on them. */
export function bond(w, d, n, { name, cards, mode, preferred }) {
  if ((intentOf(d, n).bonds ?? []).some((b) => b.node === n.own && b.name === name)) throw new Error(`There is already a group called ${name}`);
  return redo(w, d, n.name, (i) => { i.bonds = [...(i.bonds ?? []), { node: n.own, name, cards, mode, ...(preferred && { preferred }) }]; move(i, n.own, cards, GROUP + name); });
}

// ---- Between nodes ----

const agreed = (n, id) => n.view?.networks.find((x) => x.id === id);
const nodesOf = (w, id) => w.nodes.filter((n) => { const x = agreed(n, id); return x?.accepted && x.member; }).map((n) => n.name);
export function between(w, was, b) {
  const d = copy(was);
  if (w.nodes.some((n) => b.nodes.includes(n.name) && namesOn(w, d, n).has(b.name))) throw new Error(`One of those nodes already has a network called ${b.name}`);
  d.between.push({ shares: 8, ...b, id: null, had: [] });
  return d;
}
function member(w, d, model, t, n) {
  const made = d.between.find((b) => b.name === t.name && (b.id ?? null) === (t.net.id ?? null)), id = t.net.id;
  if (hereOn(t, n)) return no(`${n.name} is already on ${t.name}`);
  if (namesOn(w, d, n).has(t.name)) return no(`${n.name} already has another network called ${t.name}`);
  const nodes = made?.nodes ?? nodesOf(w, id), by = nodes.map((x) => nodeOf(w, x)).find((x) => x && !mayNot(x));
  if (!by) return no(`None of the nodes that are on ${t.name} can be told from here`);
  if (!by.view?.nodes.some((x) => x.fingerprint === n.mark)) return no(`${by.name} is not paired with ${n.name}: pair them first, in Nodes`);
  const shares = made?.shares ?? agreed(by, id)?.definition.shares;
  if (shares && nodes.length >= shares) return no(`${t.name} was made for ${plural(shares, "node")} at the most`);
  return { does: `Joins ${n.name} to ${t.name}`, apply: () => {
    const next = copy(d), b = next.between.find((x) => x.name === t.name && (x.id ?? null) === (id ?? null));
    if (b) b.nodes.push(n.name); else next.between.push({ id, name: t.name, cidr: agreed(by, id).definition.cidr, shares, had: nodes, nodes: [...nodes, n.name] });
    return tidy(next);
  } };
}
const sharedOn = (w, d, n) => {
  const now = (n.view?.networks ?? []).filter((x) => x.accepted && x.member && !d.between.some((b) => b.id === x.id && !b.nodes.includes(n.name))).map((x) => x.definition.name);
  return [...now, ...d.between.filter((b) => b.nodes.includes(n.name)).map((b) => b.name)];
};
export const namesOn = (w, d, n) => new Set([...(intentOf(d, n)?.networks ?? []).map((x) => x.name), ...sharedOn(w, d, n)]);

// ---- What is cut and what goes ----

/** Who of a node is on a network in the drawing, by name. */
const whoIs = (d, n, on) => n.guests.filter((g) => cardsOf(d, n, g).some((c) => onOf(c) === on));
/** The line between two pieces: the same answers as `join`. */
export function part(w, d, model, a, b) {
  if (!a || !b) return no("It is a group of the drawing: open it and choose a line");
  if (ORDER.indexOf(a.what) > ORDER.indexOf(b.what)) [a, b] = [b, a];
  if (a.what === "machine") {
    const on = targetOf(b), { n, g } = a;
    if (!g.may) return no(g.why);
    if (!cardsOf(d, n, g).some((c) => onOf(c) === on)) return no(`${g.name} is not on ${b.name}`);
    return { does: `Disconnects ${g.name} from ${b.name}`, apply: () => recard(w, d, n.name, g.id, cardsOf(d, n, g).filter((c) => onOf(c) !== on)) };
  }
  if (a.what !== "network") return no("There is no line between them");
  if (a.kind === "shared") {
    const { n } = b, made = d.between.find((x) => x.name === a.name && (x.id ?? null) === (a.net.id ?? null)), on = whoIs(d, n, `net:${a.name}`), bad = mayNot(n);
    if (bad) return no(bad);
    if (on.length) return no(`${listed(on.map((g) => g.name))} of ${n.name} ${on.length === 1 ? "is" : "are"} on ${a.name}: move or disconnect ${on.length === 1 ? "it" : "them"} first`);
    return { does: `Takes ${n.name} out of ${a.name}`, apply: () => { const next = copy(d), nodes = made?.nodes ?? nodesOf(w, a.net.id), i = next.between.findIndex((x) => x.name === a.name && (x.id ?? null) === (a.net.id ?? null)), b2 = i < 0 ? { id: a.net.id, name: a.name, cidr: a.net.cidrs[0], had: nodes } : next.between[i]; b2.nodes = nodes.filter((x) => x !== n.name); if (i < 0) next.between.push(b2); return tidy(next); } };
  }
  if (OWN_WAY[a.kind]) return no(OWN_WAY[a.kind]);
  const { n } = b, bad = mayNot(n);
  if (bad) return no(bad);
  if (a.kind === "local") return no(`${a.name} is only inside ${n.name}, and it has nothing to be cut from`);
  return { does: `${a.name} stays only inside ${n.name}`, apply: () => inside(w, d, n, a.name) };
}

/** Takes a card out of its group, or the whole group. */
export function ungroup(w, d, n, name, card) {
  const b = intentOf(d, n).bonds.find((x) => x.name === name && x.node === n.own);
  if (card && b.cards.length > 1) return redo(w, d, n.name, (i) => { const x = i.bonds.find((y) => y.name === name && y.node === n.own); x.cards = x.cards.filter((c) => c !== card); if (x.preferred === card) delete x.preferred; });
  const to = b.preferred ?? b.cards.find((c) => n.interfaces.find((i) => i.name === c)?.carrier) ?? b.cards[0];
  return redo(w, d, n.name, (i) => { i.bonds = i.bonds.filter((x) => x.name !== name || x.node !== n.own); move(i, n.own, [GROUP + name], to); });
}

/** `with` takes away also the cards of whoever is on it. */
export function remove(w, d, model, t, { all = false } = {}) {
  if (!t) return no("It is a group of the drawing: open it and choose a piece");
  if (t.what === "machine") return no("A machine is deleted from its own page");
  if (t.what === "node") return no("A node is not taken away from here");
  if (t.what === "port") {
    const g = intentOf(d, t.n)?.bonds?.find((b) => b.node === t.n.own && GROUP + b.name === t.iface), bad = mayNot(t.n);
    return !g ? no("A card is there while the node has it") : bad ? no(bad) : { does: `Undoes the group ${g.name}`, apply: () => ungroup(w, d, t.n, g.name) };
  }
  if (t.kind === "nat" || t.kind === "bridge") return no(t.kind === "nat" ? "NAT of each node is always there" : OWN_WAY.bridge);
  if (t.gone) return no("It already goes away");
  const nodes = t.net.on.filter((o) => !o.gone).map((o) => nodeOf(w, o.node.name)), bad = nodes.map((n) => (n ? mayNot(n) : "One of its nodes is not known")).find(Boolean), on = nodes.flatMap((n) => (n ? whoIs(d, n, `net:${t.name}`).map((g) => ({ n, g })) : []));
  if (bad) return no(bad);
  if (on.length && !all) return { ...no(`${listed(on.map((x) => x.g.name))} ${on.length === 1 ? "is" : "are"} on it`), on };
  const locked = on.find((x) => !x.g.may);
  if (locked) return no(locked.g.why);
  return { does: `Deletes ${t.name}`, apply: () => {
    let next = d;
    for (const { n, g } of on) next = recard(w, next, n.name, g.id, cardsOf(next, n, g).filter((c) => onOf(c) !== `net:${t.name}`));
    if (t.kind === "shared") {
      next = copy(next);
      const b = next.between.find((x) => x.name === t.name && (x.id ?? null) === (t.net.id ?? null));
      if (b) b.nodes = []; else next.between.push({ id: t.net.id, name: t.name, cidr: t.net.cidrs[0], had: nodesOf(w, t.net.id), nodes: [] });
      return tidy(next);
    }
    for (const n of nodes) next = redo(w, next, n.name, (i) => { i.networks = i.networks.filter((x) => x.name !== t.name); });
    return next;
  } };
}

/** Several at once: what can be, and who cannot and why. `pairs` has an answer of `join`, `part` or `remove` for each one. */
export function together(w, d, model, keys, one) {
  let next = d;
  const does = [], cannot = [];
  for (const k of keys) {
    const t = thing(w, model, k), a = one(next, t);
    if (a.why) cannot.push(`${t?.name ?? "A group"}: ${a.why}`); else { next = a.apply(); does.push(a.does); }
  }
  return { next, does, cannot };
}

// ---- In words ----

const kindIn = (net, n) => (net.kind.local ? "only inside the node" : net.kind.vxlan ? `by the tunnel ${net.kind.vxlan.vni}` : `by ${read(overOf(net, n) ?? "a card of another node")}${net.kind.vlan.vlan ? `, VLAN ${net.kind.vlan.vlan}` : ", without a VLAN"}`);
const byKey = (l, key) => new Map((l ?? []).map((x) => [key(x), x]));
const bondKey = (b) => `${b.node} ${b.name}`;
const MODE = { lacp: "all at once", backup: "one works and the others wait" };

/** The rules of the node that name this machine, which count only for its networks that are not between nodes. */
function lost(w, d, n, g, now) {
  if (!n.intent) return 0;
  const between = new Set(sharedOn(w, d, n)), own = (l) => l.some((c) => c.network && !between.has(c.network)), mine = (n.intent.groups ?? []).filter((x) => x.vms?.includes(`vm-${g.id}`)).map((x) => x.name);
  return now.length && own(g.cards) && !own(now) ? (n.intent.rules ?? []).filter((r) => mine.includes(r.to) || mine.includes(r.from?.group)).length : 0;
}
/** What the draft does, one thing in each line: `{ key, text, more, kind }`. */
export function told(w, d) {
  const out = [], several = w.nodes.length > 1, on = (n) => (several ? ` on ${n.name}` : "");
  for (const [name, e] of Object.entries(d.nodes)) {
    const n = nodeOf(w, name);
    if (!n) { out.push({ key: keyOf("node", name), kind: "changed", text: `The changes of ${name} wait: it is not here now`, more: [] }); continue; }
    if (e.want) {
      const [was, will] = [byKey(e.base.networks, (x) => x.name), byKey(e.want.networks, (x) => x.name)], [bwas, bwill] = [byKey(e.base.bonds, bondKey), byKey(e.want.bonds, bondKey)];
      for (const [k, b] of bwill) if (!bwas.has(k)) out.push({ node: name, kind: "new", key: keyOf("port", name, GROUP + b.name), text: `Group ${listed(b.cards)} as ${b.name}${on(n)}`, more: [(MODE[b.mode] ?? b.mode).replace(/^./, (c) => c.toUpperCase())] });
        else if (!same(bwas.get(k), b)) out.push({ node: name, kind: "changed", key: keyOf("port", name, GROUP + b.name), text: `Change the group ${b.name}${on(n)}: ${listed(b.cards)}`, more: [] });
      for (const [k, x] of will) {
        const old = was.get(k), key = keyOf("network", k + (x.kind.vlan ? `~${x.kind.vlan.vlan ?? "whole"}` : x.kind.vxlan ? "~vxlan" : `@${name}`));
        if (!old) out.push({ node: name, kind: "new", key, text: `Create ${k}${on(n)}, ${kindIn(x, n)}`, more: [x.cidrs?.length && `Its addresses are ${x.cidrs.join(", ")}`, x.dhcp && "The node gives them"].filter(Boolean) });
        else if (!same(old, x)) {
          const [a, b] = [kindIn(old, n), kindIn(x, n)], more = [!same(old.cidrs, x.cidrs) && `Its addresses are ${x.cidrs.join(", ")}, and were ${old.cidrs.join(", ")}`, old.dhcp && !x.dhcp && "The node stops giving its addresses: something in that network has to give them", !old.dhcp && x.dhcp && "The node gives its addresses"].filter(Boolean);
          out.push({ node: name, kind: "changed", key, text: a === b ? `Change the settings of ${k}${on(n)}` : `${k}${on(n)} goes ${b}, and not ${a}`, more });
        }
      }
      for (const [k, x] of was) if (!will.has(k)) out.push({ node: name, kind: "gone", key: keyOf("network", k + (x.kind.vlan ? `~${x.kind.vlan.vlan ?? "whole"}` : x.kind.vxlan ? "~vxlan" : `@${name}`)), text: `Delete ${k}${on(n)}`, more: [x.fronts?.length && `${plural(x.fronts.length, "service")} on it ${x.fronts.length === 1 ? "goes" : "go"} too`].filter(Boolean) });
      for (const [k, b] of bwas) if (!bwill.has(k)) out.push({ node: name, kind: "gone", key: keyOf("port", name, GROUP + b.name), text: `Undo the group ${b.name}${on(n)}`, more: [] });
    }
    for (const [id, c] of Object.entries(e.cards)) {
      const g = guestOf(n, id), had = c.had.map(onOf), now = c.now.map(onOf), gone = had.filter((x) => !now.includes(x)), come = now.filter((x) => !had.includes(x)), names = (l) => listed(l.map(nameOn));
      const ips = gone.flatMap((x) => g?.ips?.[x] ?? []), rules = g ? lost(w, d, n, g, c.now) : 0;
      out.push({ node: name, id: Number(id), kind: "changed", key: keyOf("machine", name, id), text: !come.length ? `Disconnect ${c.name} from ${names(gone)}` : gone.length ? `${c.name} moves from ${names(gone)} to ${names(come)}` : `Connect ${c.name} to ${names(come)}`,
        more: [ips.length && `Its address ${listed([...new Set(ips)])} does not go with it`, !now.length && "It is left without network", rules > 0 && `${plural(rules, "rule stops", "rules stop")} being used for it: rules of the node do not count between nodes`].filter(Boolean) });
    }
  }
  for (const b of d.between) {
    const key = keyOf("network", `${b.name}~shared`), come = b.nodes.filter((x) => !b.had.includes(x)), gone = b.had.filter((x) => !b.nodes.includes(x));
    if (!b.id) out.push({ kind: "new", key, text: b.nodes.length > 1 ? `Create ${b.name} between ${listed(b.nodes)}` : `Create ${b.name}, for now only on ${b.nodes[0]}`, more: [`Its addresses are ${b.cidr}, for ${plural(b.shares, "node")} at the most`] });
    else if (!b.nodes.length) out.push({ kind: "gone", key, text: `${listed(b.had)} ${b.had.length === 1 ? "leaves" : "leave"} ${b.name}, and nobody is left on it`, more: [] });
    else out.push({ kind: "changed", key, text: [come.length && `${listed(come)} ${come.length === 1 ? "joins" : "join"} ${b.name}`, gone.length && `${listed(gone)} ${gone.length === 1 ? "leaves" : "leave"} ${b.name}`].filter(Boolean).join(". "), more: [] });
  }
  return out;
}

// ---- What others changed meanwhile ----

const LISTS = { networks: (x) => x.name, bonds: bondKey, nodes: (x) => x.name };
/** Puts the draft over what there is now. What only one of the two touched stays as they left it; what both did waits for somebody to choose. */
export function rebase(w, was) {
  const d = copy(was), others = [], had = (c) => was.clashes.some((x) => x.node === c.node && x.field === c.field && x.name === c.name);
  // Of what cannot be asked now, it goes on being as it was.
  d.clashes = was.clashes.filter((c) => { const n = nodeOf(w, c.node); return !n?.up || (c.field !== "cards" && (n.busy || !n.intent)); });
  for (const [name, e] of Object.entries(d.nodes)) {
    const n = nodeOf(w, name);
    if (!n?.up) continue;
    if (e.want && n.intent && !n.busy) {
      const want = copy(n.intent), base = copy(n.intent);
      let foreign = e.revision !== n.revision && !same({ ...e.base, networks: 0, bonds: 0, nodes: 0 }, { ...n.intent, networks: 0, bonds: 0, nodes: 0 });
      for (const [field, key] of Object.entries(LISTS)) {
        const [b, m, t] = [e.base[field], e.want[field], n.intent[field]].map((l) => byKey(l, key)), out = [], from = [];
        for (const k of new Set([...t.keys(), ...m.keys(), ...b.keys()])) {
          const [x, mine, theirs] = [b.get(k), m.get(k), t.get(k)], moved = !same(x, theirs), done = same(mine, theirs);
          if (moved && !done && e.revision !== n.revision) foreign = true;
          let [put, on] = [mine, theirs];
          if (same(x, mine)) put = theirs;
          else if (moved && !done) { d.clashes.push({ node: name, field, name: k, text: `${field === "bonds" ? `the group ${k.split(" ")[1]}` : field === "nodes" ? `the node ${k}` : k}`, theirs: theirs ? "changed it" : "deleted it" }); on = x; }
          if (put) out.push(put);
          if (on) from.push(on);
        }
        if (out.length || want[field]) want[field] = out;
        if (from.length || base[field]) base[field] = from;
      }
      if (foreign) others.push(`the networks of ${name}`);
      Object.assign(e, { revision: n.revision, base: copy(base), want: copy(want) });
    }
    for (const [id, c] of Object.entries(e.cards)) {
      const g = guestOf(n, id);
      if (!g) { delete e.cards[id]; others.push(`${c.name}, which is not on ${name} any more`); continue; }
      c.name = g.name;
      if (same(cardsAs(g.cards), cardsAs(c.now))) { delete e.cards[id]; continue; }
      if (same(cardsAs(g.cards), cardsAs(c.had))) { c.had = copy(g.cards); continue; }
      const clash = { node: name, field: "cards", name: id, text: `the cards of ${g.name}`, theirs: "changed them" };
      if (!had(clash)) others.push(clash.text);
      d.clashes.push(clash);
    }
  }
  d.between = d.between.filter((b) => {
    if (!b.id) { const made = w.nodes.flatMap((n) => n.view?.networks ?? []).find((x) => x.definition.name === b.name && x.definition.cidr === b.cidr && x.accepted); if (made) { b.id = made.id; b.had = nodesOf(w, made.id); } return true; }
    b.had = nodesOf(w, b.id);
    return b.nodes.length || b.had.length;
  });
  return { draft: tidy(d), others };
}
/** `mine` writes over what the other did; otherwise, it is left as they did it. */
export function settle(w, was, c, mine) {
  const d = copy(was), n = nodeOf(w, c.node), e = d.nodes[c.node];
  d.clashes = d.clashes.filter((x) => x.node !== c.node || x.field !== c.field || x.name !== c.name);
  if (!e || !n) return tidy(d);
  if (c.field === "cards") {
    const g = guestOf(n, c.name);
    if (mine && g) e.cards[c.name].had = copy(g.cards); else delete e.cards[c.name];
    return tidy(d);
  }
  const key = LISTS[c.field], theirs = (n.intent[c.field] ?? []).find((x) => key(x) === c.name), put = (l) => [...(l ?? []).filter((x) => key(x) !== c.name), ...(theirs ? [copy(theirs)] : [])];
  e.base[c.field] = put(e.base[c.field]);
  if (!mine) e.want[c.field] = put(e.want[c.field]);
  return tidy(d);
}

// ---- What is told to each node ----

/** One order for each node, those that make something for the others first. `body(ids)` gives it, with the numbers of the networks between nodes that were made. */
export function orders(w, d) {
  const all = new Map(), at = (name, late) => { const k = `${late ? 1 : 0} ${name}`; if (!all.has(k)) all.set(k, { node: name, late, between: [], networks: null, guests: [], waits: [] }); return all.get(k); };
  const makes = new Set(), takes = new Set();
  for (const b of d.between) {
    const come = b.nodes.filter((x) => !b.had.includes(x)), gone = b.had.filter((x) => !b.nodes.includes(x)), mark = (x) => nodeOf(w, x)?.mark;
    if (!b.id) {
      const [first, ...rest] = b.nodes;
      makes.add(first);
      at(first).between.push({ do: "create", network: { name: b.name, cidr: b.cidr, shares: b.shares, members: b.nodes.map(mark), gateway: b.gateway || null, dns: b.dns ?? [], names: Boolean(b.names), ipv6: b.ipv6 ?? "" } });
      for (const x of rest) { takes.add(x); at(x, true).waits.push({ from: first, name: b.name, cidr: b.cidr }); }
    } else if (come.length) {
      const by = b.had.map((x) => nodeOf(w, x)).find((n) => n && !mayNot(n) && b.nodes.includes(n.name)) ?? b.had.map((x) => nodeOf(w, x)).find((n) => n && !mayNot(n)), x = agreed(by, b.id), def = x.definition, known = def.members.map((m) => m.fingerprint), news = come.map(mark).filter((m) => !known.includes(m));
      if (news.length) { makes.add(by.name); at(by.name).between.push({ do: "change", id: b.id, revision: x.revision, change: { gateway: def.gateway, dns: def.dns, names: def.names, ipv6: def.ipv6 ?? "", members: [...known, ...news], groups: def.groups, rules: def.rules, ...(def.exits && { exits: def.exits }) } }); }
      for (const y of come) { takes.add(y); at(y, true).waits.push({ id: b.id, name: b.name }); }
    }
    for (const y of gone) at(y, takes.has(y)).between.push({ do: "leave", id: b.id });
  }
  for (const [name, e] of Object.entries(d.nodes)) {
    // What a machine goes to may be what another node makes.
    const o = at(name, takes.has(name));
    if (e.want) o.networks = { revision: e.revision, intent: e.want };
    o.guests = Object.entries(e.cards).map(([id, c]) => ({ id: Number(id), had: c.had, networks: c.now }));
  }
  return [...all.values()].sort((a, b) => Number(Boolean(a.late)) - Number(Boolean(b.late))).map((o) => ({ node: o.node, waits: o.waits, count: o.between.length + o.waits.length + o.guests.length,
    body: (ids = new Map()) => ({ ...(o.networks && { networks: o.networks }), between: [...o.waits.map((x) => ({ do: "accept", id: x.id ?? ids.get(x.name) ?? "", name: x.name })), ...o.between], guests: o.guests }) }));
}

/** What would leave everything that this draft touched as it was before it. `was` is that draft, and the world is the one of now. */
export function back(w, was) {
  const d = blank();
  for (const [name, o] of Object.entries(was.nodes)) {
    const n = nodeOf(w, name);
    if (!n) continue;
    const e = entry(d, name);
    if (o.want && n.intent) {
      Object.assign(e, { revision: n.revision, base: copy(n.intent), want: copy(n.intent) });
      for (const [field, key] of Object.entries(LISTS)) {
        const [b, m] = [byKey(o.base[field], key), byKey(o.want[field], key)], list = byKey(e.want[field], key);
        for (const k of new Set([...b.keys(), ...m.keys()])) if (!same(b.get(k), m.get(k)) && same(list.get(k), m.get(k))) { if (b.has(k)) list.set(k, copy(b.get(k))); else list.delete(k); }
        if (list.size || e.want[field]) e.want[field] = [...list.values()];
      }
    }
    for (const [id, c] of Object.entries(o.cards)) { const g = guestOf(n, id); if (g && same(cardsAs(g.cards), cardsAs(c.now))) e.cards[id] = { name: g.name, box: g.box, had: copy(g.cards), now: copy(c.had) }; }
  }
  for (const b of was.between) {
    const id = b.id ?? w.nodes.flatMap((n) => n.view?.networks ?? []).find((x) => x.definition.name === b.name && x.definition.cidr === b.cidr)?.id;
    if (id) d.between.push({ ...b, id, had: nodesOf(w, id), nodes: b.had });
  }
  return tidy(d);
}

// ---- The drawing of it ----

/** The answers of the nodes with the draft in them. What goes away stays, and says so. */
export function drawn(w, d, answers) {
  const marks = new Map(), out = answers.map((a) => {
    const n = nodeOf(w, a.name);
    if (a.state !== "ok" || !n) return a;
    const e = d.nodes[a.name], map = { ...a.map }, was = byKey(e?.base?.networks, (x) => x.name), will = byKey(e?.want?.networks, (x) => x.name), known = byKey(map.networks, (x) => x.name);
    const line = (x, mark) => { const v = x.kind.vlan; return { ...known.get(x.name), name: x.name, kind: v ? "vlan" : x.kind.vxlan ? "vxlan" : "local", vlan: v?.vlan ?? undefined, over: v?.interfaces?.[n.own], cidrs: x.cidrs, nodes: x.kind.vxlan?.nodes.length, gateway: x.gateway, door: x.door, mark }; };
    if (e?.want) {
      for (const [k, x] of will) known.set(k, !was.has(k) ? line(x, "new") : same(was.get(k), x) ? known.get(k) ?? line(x) : { ...line(x, "changed"), had: overOf(was.get(k), n) ?? null });
      for (const [k, x] of was) if (!will.has(k)) known.set(k, line(x, "gone"));
      const [bw, bn] = [e.base, e.want].map((i) => byKey((i.bonds ?? []).filter((b) => b.node === n.own), (b) => b.name)), piece = byKey(map.pieces, (p) => p.name);
      for (const [k, b] of bn) if (!same(bw.get(k), b)) {
        const link = b.cards.some((c) => piece.get(c)?.link);
        piece.set(GROUP + k, { ...piece.get(GROUP + k), name: GROUP + k, label: k, kind: "group", link, mode: b.mode, mark: bw.has(k) ? "changed" : "new" });
        for (const [c, p] of piece) if (b.cards.includes(c)) piece.set(c, { ...p, in: GROUP + k }); else if (p.in === GROUP + k) piece.set(c, { ...p, in: undefined });
      }
      for (const k of bw.keys()) if (!bn.has(k)) { piece.set(GROUP + k, { ...piece.get(GROUP + k), name: GROUP + k, label: k, kind: "group", mark: "gone" }); for (const [c, p] of piece) if (p.in === GROUP + k) piece.set(c, { ...p, in: undefined }); }
      map.pieces = [...piece.values()];
    }
    for (const b of d.between) {
      const [had, has] = [b.had.includes(a.name), b.nodes.includes(a.name)];
      if (!had && !has) continue;
      if (!known.has(b.name) || had !== has) known.set(b.name, { name: b.name, kind: "shared", id: b.id ?? undefined, cidrs: [b.cidr], nodes: b.nodes.length || b.had.length, ...known.get(b.name), mark: !b.id ? "new" : has ? "changed" : "gone", part: Boolean(b.id && b.nodes.length) });
    }
    map.networks = [...known.values()];
    // NAT is there although nobody uses it yet, so that somebody can be put on it.
    const ways = new Map([["nat", { on: ["nat"], machines: 0, running: 0 }]]);
    for (const g of n.guests) { const on = [...new Set(cardsOf(d, n, g).map(onOf))].sort(), k = on.join(" "), x = ways.get(k) ?? { on, machines: 0, running: 0 }; x.machines++; x.running += Number(g.status !== "stopped"); ways.set(k, x); }
    map.ways = [...ways.values()];
    for (const x of map.networks) if (x.mark) marks.set(`${a.name} ${x.name}`, x);
    for (const p of map.pieces ?? []) if (p.mark) marks.set(`${a.name} ${p.name}`, p);
    return { ...a, map };
  });
  const model = build(out);
  for (const net of model.nets.values()) {
    const on = net.on.map((o) => { const m = marks.get(`${o.node.name} ${net.name}`); o.mark = m?.mark; o.gone = m?.mark === "gone"; o.had = m?.had; return m?.mark; });
    net.mark = ["nat", "bridge"].includes(net.kind) ? undefined : on.every((m) => m === "gone") ? "gone" : on.every((m) => m === "new") ? "new" : on.some(Boolean) ? "changed" : undefined;
  }
  for (const p of model.ports.values()) p.mark = marks.get(`${p.node.name} ${p.name}`)?.mark;
  return model;
}

const WORD = { new: "New", gone: "Goes away", changed: "Changes" };
const marked = (item, mark) => (mark ? { ...item, mark, word: WORD[mark] } : item);

/**
 * All the pieces that can be drawn upon, also the cards that nobody uses. What does not fit is in groups that open, and what the draft touches is
 * always outside of them. `opened` has the keys of the groups that are open, and `shut` the nodes that are closed.
 */
export function scene(w, d, model, { rows, opened = new Set(), shut = null, filter = {}, by = "node", keep = new Set(), order = new Map() }) {
  const word = (filter.find ?? "").trim().toLowerCase(), touched = new Set([...told(w, d).map((x) => x.key), ...keep]);
  // Also what a machine that moves leaves and where it goes.
  for (const [name, e] of Object.entries(d.nodes)) for (const c of Object.values(e.cards)) for (const x of [...c.had, ...c.now]) touched.add(model.byName.get(name)?.at.get(onOf(x)));
  const nodes = model.nodes.filter((n) => !filter.node || n.name === filter.node), nets = inOrder(model.nets.values()).filter((n) => n.on.some((o) => nodes.includes(o.node)) && (!filter.vlan || String(n.vlan) === filter.vlan || touched.has(n.key)));
  // What changes its kind while it is drawn upon stays where it was, and the new ones go at the end.
  nets.forEach((n) => { if (!order.has(n.name)) order.set(n.name, order.size); });
  nets.sort((a, b) => order.get(a.name) - order.get(b.name));
  const show = new Map(), ports = (n) => portsInOrder(n), total = nodes.reduce((s, n) => s + ports(n).length + 1, 0), wide = total <= rows * 1.5;
  const left = nodes.flatMap((n) => {
    const open = opened.has(n.key) || (wide && !shut?.has(n.key)), item = { ...nodeItem(n, { closed: !open }), fold: ports(n).length ? open : undefined }, all = ports(n).filter((p) => open || p.mark || touched.has(p.key));
    show.set(n.key, n.key);
    for (const p of n.ports) show.set(p.key, all.includes(p) ? p.key : n.key);
    return [item, ...all.map((p) => marked(portItem(model, p, { parent: p.in && all.some((x) => x.key === p.in) ? p.in : n.key }), p.mark))];
  });
  const mid = [], closed = (key, kind, title, lines, list) => { const open = opened.has(key); mid.push({ key, kind, title, lines, state: list.some((n) => n.faults.length) ? "bad" : "ok", faults: [], group: true, act: "open", open }); return open; };
  const one = (n, parent) => { show.set(n.key, n.key); mid.push(marked({ ...netItem(n), ...(parent && { parent }) }, n.mark)); };
  if (fits(nets.length, rows * 1.25)) nets.forEach((n) => one(n));
  else for (const [kind, title] of KINDS) {
    const list = nets.filter((n) => n.kind === kind), out = list.filter((n) => n.mark || touched.has(n.key)), rest = list.filter((n) => !out.includes(n)), key = keyOf("kind", kind);
    out.forEach((n) => one(n));
    if (rest.length === 1) one(rest[0]);
    else if (rest.length) { rest.forEach((n) => show.set(n.key, key)); if (closed(key, "network", title, [kind === "nat" ? `On ${plural(rest.length, "node")}` : plural(rest.length, "network")], rest)) rest.forEach((n) => one(n, key)); }
  }
  const at = new Map(nets.map((n, i) => [n.key, i])), all = nodes.flatMap((n) => { const v = nodeOf(w, n.name); return (v?.guests ?? []).map((g) => ({ n, v, g, key: keyOf("machine", n.name, g.id), cards: cardsOf(d, v, g), change: d.nodes[n.name]?.cards[g.id] })); })
    .filter((m) => (!filter.tag || m.g.tags.includes(filter.tag) || m.change) && (!word || m.g.name.toLowerCase().includes(word) || m.change));
  const first = (m) => Math.min(Infinity, ...(m.change?.had ?? m.cards).map((c) => at.get(m.n.at.get(onOf(c))) ?? Infinity)), sorted = (l) => l.map((m) => [first(m), m]).sort(([a, x], [b, y]) => a - b || x.g.name.localeCompare(y.g.name, "en", { numeric: true })).map(([, m]) => m);
  const right = [], items = new Map(), machine = (m, parent) => {
    const { g, n } = m, faults = model.faults.filter((f) => f.key === m.key), ips = m.cards.flatMap((c) => g.ips?.[onOf(c)] ?? []);
    show.set(m.key, m.key);
    items.set(m.key, m);
    right.push(marked({ ...machineItem({ id: g.id, node: n.name, name: g.name, kind: g.box ? "container" : "machine", status: g.status, tags: g.tags, problems: faults.map((f) => f.text), cards: [{ ips }] }, model), ...(parent && { parent }) }, m.change && "changed"));
  };
  if (fits(all.length, rows * 1.5)) sorted(all).forEach((m) => machine(m));
  else {
    sorted(all.filter((m) => m.change || touched.has(m.key))).forEach((m) => machine(m));
    const names = new Map(), into = (t, m) => { if (!names.has(t)) names.set(t, []); names.get(t).push(m); };
    for (const m of all.filter((x) => !items.has(x.key))) { if (by === "tag") into(m.g.tags[0] ?? "", m); else if (by === "network") into(nameOn(onOf(m.cards[0] ?? { network: "no network" })), m); else into(m.n.name, m); }
    for (const [t, list] of [...names].sort(([x], [y]) => x.localeCompare(y, "en", { numeric: true }))) {
      const key = keyOf("some", by, t), open = opened.has(key);
      list.forEach((m) => show.set(m.key, key));
      right.push({ key, kind: "vm", title: by === "tag" ? (t ? `Tag ${t}` : "Without a tag") : t, lines: [`${plural(list.length, "machine")}, ${list.filter((m) => m.g.status !== "stopped").length} on`], state: "ok", faults: [], group: true, act: "open", open });
      if (open) { const shown = sorted(list).slice(0, 100); shown.forEach((m) => machine(m, key)); if (list.length > 100) right.push({ key: `more/${key}`, kind: "vm", title: `${list.length - 100} more`, lines: ["Look for them by name"], state: "unknown", faults: [], group: true, act: "find", parent: key }); }
    }
  }
  // A line is of the pieces that are seen: several that end in the same group are one, and it is not cut from there.
  const links = new Map(), link = (from, to, more) => {
    const [a, b] = [show.get(from), show.get(to)];
    if (!a || !b || a === b) return;
    const k = `${a} ${b}`, has = links.get(k), whole = a === from && b === to;
    links.set(k, { from: a, to: b, bad: Boolean(has?.bad || more.bad), mark: has && has.mark !== more.mark ? undefined : more.mark, whole });
  };
  for (const n of nets) for (const o of n.on.filter((x) => nodes.includes(x.node))) {
    const over = o.over?.length ? o.over : [o.node.key];
    for (const k of over) link(k, n.key, { bad: model.ports.get(k)?.link === false, mark: o.mark === "gone" || o.mark === "new" ? o.mark : o.mark === "changed" && o.had !== undefined && !o.over?.includes(keyOf("port", o.node.name, o.had)) ? "new" : undefined });
    // By where it went before.
    const had = o.had && keyOf("port", o.node.name, o.had);
    if (o.mark === "changed" && had && !o.over?.includes(had) && model.ports.has(had)) link(had, n.key, { mark: "gone" });
  }
  for (const m of all) {
    const had = new Set((m.change?.had ?? m.cards).map(onOf)), now = new Set(m.cards.map(onOf));
    for (const on of new Set([...had, ...now])) { const k = m.n.at.get(on); if (k) link(k, m.key, { mark: !had.has(on) ? "new" : !now.has(on) ? "gone" : undefined }); }
  }
  // By which sides a line can be pulled from each one.
  for (const [list, ties] of [[left, ["out"]], [mid, ["in", "out"]], [right, ["in"]]]) for (const i of list) if (!i.group && i.mark !== "gone") i.ties = ties;
  return { columns: [{ title: "Nodes and cards", items: left }, { title: "Networks", items: mid }, { title: "Machines", items: right }], links: [...links.values()], focus: null, show };
}
