// What there is between a cable and a machine, on all the nodes: what goes by what, who is left without network if something
// falls, and what is worth drawing in the room that there is. Nothing here knows of the page, so that it can be tried alone.

export const plural = (n, one, many = `${one}s`) => `${n.toLocaleString("en")} ${n === 1 ? one : many}`;
/** The first ones of a list, and how many more. */
export const some = (l, most = 3) => (l.length > most + 1 ? `${l.slice(0, most).join(", ")} and ${l.length - most} more` : l.length > 1 ? `${l.slice(0, -1).join(", ")} and ${l.at(-1)}` : l[0] ?? "");
const byName = (a, b) => a.name.localeCompare(b.name, "en", { numeric: true });
const group = (list, key) => { const all = new Map(); for (const x of list) { const k = key(x); if (!all.has(k)) all.set(k, []); all.get(k).push(x); } return all; };

/** Its address, after that of the map. */
export const keyOf = (...parts) => parts.map((p) => encodeURIComponent(p)).join("/");
export function readKey(key) { try { return key.split("/").map(decodeURIComponent); } catch { return []; } }

export const KINDS = [["vlan", "By a card of the node"], ["shared", "Between nodes, encrypted"], ["vxlan", "Between nodes, without encryption"], ["local", "Only inside a node"], ["nat", "NAT"], ["bridge", "Bridges made outside Oxhive"], ["other", "Networks"]];
const RANK = Object.fromEntries(KINDS.map(([k], i) => [k, i]));

// ---- What there is ----

/**
 * `answers` has one of each node: `{ name, state, map }`, where `state` is `ok`, `old` (it does not say it yet), `away` or `reading`.
 * A network that is on several nodes is one: those between nodes by their number, and those with a VLAN by their name and VLAN.
 */
export function build(answers) {
  const nodes = [], ports = new Map(), nets = new Map(), faults = [], tunnels = new Map(), used = new Set();
  const net = (key, more) => { if (!nets.has(key)) nets.set(key, { key, on: [], spans: 0, tags: {}, services: [], exits: new Set(), machines: 0, running: 0, faulty: 0, faults: [], ...more }); return nets.get(key); };
  for (const a of answers) {
    let name = a.name;
    for (let n = 2; used.has(name); n++) name = `${a.name} (${n})`;
    used.add(name);
    const m = a.state === "ok" ? a.map : null, node = { key: keyOf("node", name), name, state: a.state, message: a.message, whole: Boolean(m?.pieces), at: new Map(), ports: [], out: [], ways: m?.ways ?? [], machines: 0, running: 0, protected: 0, faulty: 0, faults: [] };
    nodes.push(node);
    if (!m) continue;
    const port = (n) => keyOf("port", name, n);
    for (const p of m.pieces ?? []) {
      const made = { ...p, key: port(p.name), node, title: p.label ?? p.name, in: p.in && port(p.in), members: [], problems: p.problems ?? [], faults: [], nets: [] };
      ports.set(made.key, made);
      node.ports.push(made);
    }
    for (const p of node.ports) if (p.in) ports.get(p.in)?.members.push(p.key);
    node.out = (m.out ?? []).map(port).filter((k) => ports.has(k));
    const place = (n, over, more) => n.on.push({ node, over, problems: [], machines: 0, running: 0, faulty: 0, ...more });
    for (const n of m.networks ?? []) {
      // What keeps apart two that are called the same.
      const mark = n.kind === "shared" ? "~shared" : n.kind === "vxlan" ? "~vxlan" : n.kind === "vlan" ? `~${n.vlan ?? "whole"}` : `@${name}`;
      const made = net(keyOf("network", n.name + mark), { name: n.name, kind: n.kind ?? "other", vlan: n.vlan, id: n.id, cidrs: n.cidrs ?? [], gateway: n.gateway });
      const over = n.kind === "vlan" ? [port(n.over)].filter((k) => ports.has(k)) : ["shared", "vxlan"].includes(n.kind) ? node.out : null;
      place(made, over, { problems: n.problems ?? [], name: n.name });
      made.spans = Math.max(made.spans, n.nodes ?? 0);
      for (const e of n.exits ?? []) made.exits.add(e);
      made.door ||= Boolean(n.door);
      for (const [t, c] of Object.entries(n.tags ?? {})) made.tags[t] = (made.tags[t] ?? 0) + c;
      made.services.push(...(n.services ?? []).map((s) => ({ ...s, node: name })));
      node.at.set(`net:${n.name}`, made.key);
    }
    const all = new Set(node.ways.flatMap((w) => w.on));
    if (all.has("nat")) { const n = net(keyOf("nat", name), { name: "NAT", kind: "nat", cidrs: [], of: name }); place(n, node.whole ? node.out : null); node.at.set("nat", n.key); }
    for (const on of all) if (on.startsWith("bridge:")) {
      const b = on.slice(7), over = m.bridges?.find((x) => x.name === b)?.over, n = net(keyOf("bridge", name, b), { name: b, kind: "bridge", cidrs: [], of: name });
      place(n, over ? over.map(port).filter((k) => ports.has(k)) : null, { unknown: !over });
      node.at.set(on, n.key);
    }
    for (const w of node.ways) {
      for (const k of ["machines", "running", "protected"]) node[k] += w[k] ?? 0;
      node.faulty += w.faults ?? 0;
      for (const on of w.on) {
        const n = nets.get(node.at.get(on)), here = n?.on.find((o) => o.node === node);
        if (here) for (const x of [n, here]) { x.machines += w.machines; x.running += w.running; x.faulty += w.faults ?? 0; }
      }
    }
    for (const f of m.faults ?? []) {
      const key = { card: port(f.name), group: port(f.name), node: node.key, machine: keyOf("machine", name, f.id), tunnel: keyOf("tunnel", name, f.name) }[f.what] ?? node.at.get(`net:${f.network}`) ?? node.key;
      const label = { machine: f.name, tunnel: `${name} and ${f.name}`, node: name, service: `${f.name} on ${f.network}` }[f.what] ?? ports.get(key)?.title ?? f.name;
      const fault = { key, what: f.what, name: label, node: name, text: f.text, on: f.on ?? f.networks?.map((n) => `net:${n}`) ?? (f.network ? [`net:${f.network}`] : []) };
      faults.push(fault);
      if (f.what === "tunnel") tunnels.set(key, { key, a: name, b: f.name, text: f.text, nets: (f.networks ?? []).map((n) => node.at.get(`net:${n}`)).filter(Boolean) });
    }
    node.more = m.more_faults ?? 0;
  }
  const model = { nodes: nodes.sort(byName), ports, nets, tunnels, faults, byName: new Map(nodes.map((n) => [n.name, n])) };
  for (const n of nets.values()) for (const o of n.on) for (const k of o.over ?? []) ports.get(k).nets.push(n.key);
  // Each fault is in its piece and in what holds it, so that nothing that is closed keeps quiet.
  for (const f of faults) {
    model.byName.get(f.node).faults.push(f);
    ports.get(f.key)?.faults.push(f);
    for (const on of f.what === "card" || f.what === "group" ? [] : f.on) nets.get(model.byName.get(f.node).at.get(on))?.faults.push(f);
  }
  for (const p of ports.values()) for (const k of p.members) p.faults.push(...ports.get(k).faults);
  for (const n of nodes) {
    // Those that the node knows by name and are not looked at from here.
    if (n.state === "away") n.faults.push({ key: n.key, what: "node", name: n.name, node: n.name, text: n.message ?? "It does not answer now", on: [] });
  }
  model.faults = nodes.flatMap((n) => n.faults);
  return model;
}

/** All that has to work for the card or group to carry something. `up` is one that is taken as if it had its cable; if it is a group, all its cards. */
const works = (model, key, down, up) => {
  const p = model.ports.get(key);
  if (!p || down.has(key)) return false;
  if (p.in && p.in === up) return true;
  const below = !p.members.length || p.members.some((k) => works(model, k, down, up));
  // A group has no link because none of its cards has it.
  return below && (p.link || key === up || p.members.includes(up));
};
/** A card without link has already failed: what it means is seen by comparing with how it would be with its cable. */
const dead = (model, key) => (model.ports.get(key)?.link === false ? key : undefined);

export const usedPort = (p) => p.nets.length > 0 || p.members.length > 0 || Boolean(p.in) || Boolean(p.node.out.includes(p.key)) || p.problems.length > 0;

/** The order that things have everywhere: it depends on what they are and never on how they are. */
export const inOrder = (nets) => [...nets].sort((a, b) => (RANK[a.kind] ?? 9) - (RANK[b.kind] ?? 9) || byName(a, b) || a.key.localeCompare(b.key));
/** Each group with its cards below, and then the other cards. */
export const portsInOrder = (node) => node.ports.filter((p) => !p.in || !node.ports.some((x) => x.key === p.in)).sort((a, b) => (b.kind === "group") - (a.kind === "group") || byName(a, b)).flatMap((p) => [p, ...node.ports.filter((x) => x.in === p.key).sort(byName)]);

// ---- What falls ----

/** What is left of each network of a node: 2, all of it; 1, only among those of the node; 0, nothing. */
function reach(model, node, net, down, up) {
  if (down.has(node.key) || down.has(net.key)) return 0;
  const o = net.on.find((x) => x.node === node);
  if (!o || o.over === null) return net.kind === "local" ? 1 : 2;
  // Not known by where the node goes out: what is not known is not said to fall.
  if (!o.over.length) return 2;
  return o.over.some((k) => works(model, k, down, up)) ? 2 : net.kind === "nat" ? 0 : 1;
}

/**
 * Who loses what if that piece fails, from how things are now: a way that is already cut is not another way. Of a card without link, who has lost it.
 * `cut` has each network that something loses, with the nodes where it does.
 */
export function fall(model, key) {
  const down = new Set([key]), none = new Set(), up = dead(model, key), out = { cut: new Map(), affected: 0, other: 0, inside: 0, without: 0, stopped: 0, protected: 0 };
  for (const node of model.nodes) {
    const now = new Map(), then = new Map();
    for (const [on, k] of node.at) {
      const net = model.nets.get(k);
      now.set(on, reach(model, node, net, none, up));
      then.set(on, reach(model, node, net, down));
      if (then.get(on) < now.get(on)) { if (!out.cut.has(k)) out.cut.set(k, []); out.cut.get(k).push(node.name); }
    }
    if (node.key === key) Object.assign(out, { stopped: node.running, protected: node.protected });
    for (const w of node.ways) {
      if (!w.on.some((on) => then.get(on) < now.get(on))) continue;
      const best = Math.max(...w.on.map((on) => then.get(on)));
      out.affected += w.machines;
      out[best === 2 ? "other" : best === 1 ? "inside" : "without"] += w.machines;
    }
  }
  return out;
}

const are = (n) => (n === 1 ? "is" : "are");
/** The same in words. */
export function told(model, key) {
  const [kind, a, b] = readKey(key), f = fall(model, key), nets = inOrder([...f.cut.keys()].map((k) => model.nets.get(k))), held = nets.filter((n) => n.on.some((o) => o.machines > 0 && f.cut.get(n.key).includes(o.node.name)));
  const rest = () => [f.other && `${f.other === f.affected ? (f.other === 1 ? "It has" : "All of them have") : `${f.other.toLocaleString("en")} ${f.other === 1 ? "has" : "have"}`} another way out.`,
    f.inside && `${f.inside.toLocaleString("en")} ${f.inside === 1 ? "reaches" : "reach"} only what is on the same node.`, f.without ? `${f.without.toLocaleString("en")} ${are(f.without)} left without network.` : "Nobody is left without network."].filter(Boolean).join(" ");
  if (kind === "node") {
    const n = model.byName.get(a);
    if (!n?.machines) return n?.state === "ok" ? "It has no machines." : "What it has is not known.";
    return [`${f.stopped === 0 ? "None of its machines is on." : `${plural(f.stopped, "machine that is on", "machines that are on")} would stop.`}`, f.protected > 0 && `${plural(f.protected, "machine")} ${are(f.protected)} started on another node by high availability, if there is room.`,
      [...f.cut.keys()].map((k) => model.nets.get(k)).some((x) => x.on.length > 1) && "Its networks go on in the other nodes."].filter(Boolean).join(" ");
  }
  if (kind === "tunnel") {
    const t = model.tunnels.get(key), on = (name) => t.nets.reduce((s, k) => s + (model.nets.get(k).on.find((o) => o.node.name === name)?.machines ?? 0), 0);
    return t ? `What is on ${a} and on ${b} does not reach each other by ${some(t.nets.map((k) => model.nets.get(k).name))}. On ${a} that is ${plural(on(a), "card")}${model.byName.has(b) ? ` and on ${b} ${on(b).toLocaleString("en")}` : ""}. The rest of each network goes on.` : "This tunnel is not known, or it works now.";
  }
  if (kind === "machine") return "";
  if (kind === "port") {
    const p = model.ports.get(key), over = p?.in && model.ports.get(p.in);
    if (!p) return "";
    if (over && works(model, over.key, new Set([key]))) return `Nobody is left without network: ${over.title} goes on with ${some(over.members.filter((k) => k !== key && works(model, k, new Set())).map((k) => model.ports.get(k).title))}.`;
    if (!nets.length) return p.nets.length || over?.nets.length ? "What goes by it is also cut elsewhere." : "No network goes by it now.";
    if (!p.link && f.affected) return `${plural(f.affected, "machine has", "machines have")} lost ${some(held.map((n) => (n.kind === "nat" ? "NAT" : n.name)))}. ${rest()}`;
  }
  // Whoever sees some machines is not told that there are no others.
  if (!f.affected) return `${model.nets.get(key)?.on.some((o) => o.node.whole) ?? true ? "No machine" : "None of your machines"} is on ${kind === "port" ? "what goes by it" : "it"}.`;
  return `${plural(f.affected, "machine loses", "machines lose")} ${some(held.map((n) => (n.kind === "nat" ? "NAT" : n.name)))}. ${rest()}`;
}

/** The same question of a machine that is known by its cards: what is left to it. */
export function leftTo(model, node, cards, key) {
  const down = new Set([key]), up = dead(model, key), on = [...new Set(cards.map((c) => c.on))].filter((o) => node.at.has(o));
  const left = on.map((o) => reach(model, node, model.nets.get(node.at.get(o)), down)), had = on.map((o) => reach(model, node, model.nets.get(node.at.get(o)), new Set(), up));
  if (!on.length || left.every((l, i) => l === had[i])) return null;
  const by = on.filter((o, i) => left[i] === 2).map((o) => model.nets.get(node.at.get(o)).name);
  return by.length ? { state: "ok", text: `Has another way: ${some(by)}` } : Math.max(...left) === 1 ? { state: "warn", text: up ? "Reaches only its node" : "Would reach only its node" } : { state: "bad", text: "Left without network" };
}

// ---- What is worth drawing ----

/** Whether that many fit, without changing its mind for one more or one less. */
export const fits = (count, rows, was) => count <= (was === false ? Math.floor(rows * 0.8) : rows);

/** Only what the filters let through. */
export function sift(model, { node, vlan, tag, faulty } = {}) {
  const net = (n) => (!node || n.on.some((o) => o.node.name === node)) && (!vlan || String(n.vlan) === vlan) && (!tag || n.tags[tag]) && (!faulty || n.faults.length > 0 || n.on.some((o) => o.over?.some((k) => model.ports.get(k).faults.length)));
  const nets = inOrder(model.nets.values()).filter(net), ways = (n) => nets.some((x) => x.on.some((o) => o.node === n));
  const nodes = model.nodes.filter((n) => (!node || n.name === node) && (!faulty || n.faults.length > 0) && (!(vlan || tag) || ways(n)));
  return { nodes, nets };
}

const speed = (s) => (s >= 1000 ? `${s / 1000} Gb/s` : s > 0 ? `${s} Mb/s` : "");
const MODE = { lacp: "LACP", backup: "one works, the others wait" };
const worst = (l) => (l.length ? "bad" : "ok");
const inside = (faults, own) => faults.filter((f) => f.key !== own);

export function portItem(model, p, { parent } = {}) {
  const lines = [p.link ? [p.kind === "group" ? `Group of ${plural(p.members.length, "card")}` : null, p.mode && MODE[p.mode], speed(p.speed)].filter(Boolean).join(", ") || "Link" : null, p.working === false && p.link ? "Waits, in case another fails" : null, p.node.out.includes(p.key) ? "The node goes out by it" : null].filter(Boolean);
  return { key: p.key, kind: p.kind === "group" ? "cluster" : "port", title: p.title, lines, state: p.problems.length ? "bad" : p.link ? "ok" : "off", word: p.link ? "" : "No link", faults: p.problems.map((text) => ({ text })), parent };
}
const nodeWord = { old: "This node does not say it yet: it has an earlier version", away: "It does not answer now", reading: "Asking" };
export function nodeItem(n, { closed = true } = {}) {
  const said = closed ? n.faults : n.faults.filter((f) => f.key === n.key), down = n.ports.filter((p) => usedPort(p));
  return { key: n.key, kind: "node", title: n.name, state: n.state === "ok" ? worst(said) : n.state === "away" ? "bad" : "unknown", faults: n.state === "away" ? [{ text: n.message ?? nodeWord.away }] : said.map(within), more: n.more,
    lines: n.state === "ok" ? [[`${n.running.toLocaleString("en")} of ${plural(n.machines, "machine")} on`, closed && down.length > 0 && plural([...new Set(n.at.values())].filter((k) => !k.startsWith("nat/")).length, "network")].filter(Boolean).join(", ")] : n.state === "away" ? [] : [nodeWord[n.state]] };
}
const within = (f) => ({ key: f.key, text: f.name === f.node ? f.text : `${f.name}: ${f.text}` });
export const netLines = (n) => {
  const tunnel = n.spans > 1 && `On ${plural(Math.max(n.spans, n.on.length), "node")}`;
  return [[n.vlan ? `VLAN ${n.vlan}` : null, n.kind === "vlan" && !n.vlan ? "The whole card" : null, n.cidrs[0], n.of].filter(Boolean).join(", ") || { shared: "Between nodes", vxlan: "Between nodes", local: "Only inside the node" }[n.kind],
    [n.machines ? plural(n.machines, "machine") : n.on.some((o) => o.node.whole) ? "No machines" : "None of your machines", tunnel || (n.on.length > 1 && `on ${n.on.length} nodes`)].filter(Boolean).join(", ").replace(", On", ", on")].filter(Boolean);
};
export function netItem(n) {
  const own = [...new Set(n.on.flatMap((o) => o.problems.map((p) => (n.on.length > 1 ? `${o.node.name}: ${p}` : p))))], seen = new Set(own);
  const rest = n.faults.filter((f) => f.what !== "network").map((f) => ({ key: f.key, text: n.on.length > 1 && f.what !== "tunnel" ? `${f.name} on ${f.node}: ${f.text}` : `${f.name}: ${f.text}` })).filter((f) => !seen.has(f.text));
  const extra = [n.services.length && plural(n.services.length, "service"), n.exits.size && "Rules for what leaves", n.door && "Open to remote access", n.on.some((o) => o.unknown) && "By which card it goes out is not known"].filter(Boolean);
  return { key: n.key, kind: "network", title: n.name, state: worst([...own, ...rest]), faults: [...own.map((text) => ({ text })), ...rest], lines: [...netLines(n), ...(extra.length ? [extra.join(", ")] : [])], count: n.machines };
}
export function machineItem(m, model, about) {
  const node = model.byName.get(m.node), left = about && node ? leftTo(model, node, m.cards, about) : null;
  const ips = [...new Set(m.cards.flatMap((c) => c.ips))];
  return { key: keyOf("machine", m.node, m.id), kind: m.kind === "container" ? "box" : "vm", title: m.name, state: m.problems.length ? "bad" : m.status === "stopped" ? "off" : m.status === "paused" ? "paused" : "ok", word: m.status === "stopped" ? "Off" : m.status === "paused" ? "Paused" : "", faults: m.problems.map((text) => ({ text })),
    lines: [[some(ips, 1), model.nodes.length > 1 && m.node].filter(Boolean).join(", "), left?.text].filter(Boolean), left: left?.state, machine: m };
}
const count = (list, of) => list.reduce((s, x) => s + of(x), 0);

/** Several in one, with its counts, and what fails inside in sight. */
function closed(key, kind, title, lines, faults, act, most = 4, count = 0) {
  return { key, kind, title, lines, state: worst(faults), faults: faults.slice(0, most).map(within), more: Math.max(0, faults.length - most), group: true, act, count };
}
/** With many, those with a fault one by one and the rest together: what fails is found without opening anything. */
function shorten(list, rows, was, one, rest) {
  if (fits(list.length, rows, was)) return { items: list.map(one), all: true };
  const bad = list.filter((x) => x.faults.length > 0 || (x.state && x.state !== "ok")).slice(0, Math.max(2, Math.floor(rows / 2)));
  const left = list.filter((x) => !bad.includes(x));
  return { items: [...bad.map(one), ...rest(left)], all: false };
}

const wires = (model, nets, nodes) => nets.flatMap((n) => n.on.filter((o) => nodes.includes(o.node)).flatMap((o) => (o.over?.length ? o.over.map((k) => ({ from: k, to: n.key, bad: !works(model, k, new Set()) || o.problems.length > 0 })) : [{ from: o.node.key, to: n.key, bad: o.problems.length > 0 }])));
/** The same with the nodes closed. */
const short = (model, links, shown) => {
  const all = new Map();
  for (const l of links) {
    const from = shown.has(l.from) ? l.from : model.ports.get(l.from)?.node.key, at = shown.get(from)?.to ?? from, to = shown.get(l.to)?.to ?? l.to, k = `${at} ${to}`;
    if (at && to) all.set(k, { from: at, to, bad: l.bad || all.get(k)?.bad });
  }
  return [...all.values()];
};

/**
 * What the map shows before anything is pressed. `rows` is how many pieces fit one above another, `was` what was decided the last time, and
 * `machines` those there are, if they are few enough to be here. With few pieces everything is seen, and with many, groups.
 */
export function summary(model, { rows, was = {}, filter = {}, machines = null, opened = new Set() }) {
  const { nodes, nets } = sift(model, filter), total = count(nodes, (n) => n.machines), ports = count(nodes, (n) => n.ports.filter(usedPort).length + 1);
  const direct = fits(Math.max(ports, nets.length, total), rows, was.direct) && nodes.every((n) => n.state !== "reading");
  if (direct) {
    const left = nodes.flatMap((n) => [nodeItem(n, { closed: false }), ...portsInOrder(n).filter(usedPort).map((p) => portItem(model, p, { parent: p.in ?? n.key }))]);
    const mine = place(model, (machines ?? []).filter((m) => nodes.some((n) => n.name === m.node) && (!filter.tag || m.tags.includes(filter.tag))), nets).map((m) => machineItem(m, model));
    return { direct, was: { direct }, waits: machines === null && total > 0, columns: [{ title: "Nodes and cards", items: left }, { title: "Networks", items: nets.map(netItem) }, { title: "Machines", items: mine }],
      links: [...wires(model, nets, nodes), ...ends(model, machines ?? [], nets, new Set(mine.map((m) => m.key)))] };
  }
  const show = new Map();
  const N = shorten(nodes, opened.has("nodes") ? Infinity : rows, was.nodes, nodeItem, (rest) => {
    rest.forEach((n) => show.set(n.key, { to: "nodes" }));
    return [closed("nodes", "node", `${plural(rest.length, "node")}${rest.length < nodes.length ? " without faults" : ""}`, [`${count(rest, (n) => n.running).toLocaleString("en")} of ${plural(count(rest, (n) => n.machines), "machine")} on`, some(rest.map((n) => n.name))], [], "open")];
  });
  const one = (n) => { show.set(n.key, {}); return netItem(n); };
  // The networks one by one, or by what they are.
  let M;
  if (fits(nets.length, rows, was.nets)) M = nets.map(one);
  else M = [...group(nets, (n) => n.kind)].map(([kind, list]) => {
    const key = keyOf("kind", kind);
    if (list.length === 1) return one(list[0]);
    list.forEach((n) => show.set(n.key, { to: key }));
    return closed(key, "network", KINDS.find(([k]) => k === kind)[1], [`${kind === "nat" ? `On ${plural(list.length, "node")}` : plural(list.length, "network")}, ${plural(count(list, (n) => n.machines), "card of machines", "cards of machines")}`], [...new Set(list.flatMap((n) => n.faults))], undefined, 4, count(list, (n) => n.machines));
  });
  const faulty = nodes.flatMap((n) => n.faults).filter((f) => f.what === "machine"), hidden = count(nodes, (n) => n.faulty) - new Set(faulty.map((f) => f.key)).size, ways = nodes.flatMap((n) => n.ways), several = count(ways.filter((w) => w.on.length > 1), (w) => w.machines), without = count(ways.filter((w) => !w.on.length), (w) => w.machines);
  const all3 = total > 0 ? [closed("machines", "vm", plural(total, "machine"), [`${count(nodes, (n) => n.running).toLocaleString("en")} on`, several > 0 && `${several.toLocaleString("en")} on more than one network`, without > 0 && `${without.toLocaleString("en")} without a card`].filter(Boolean), faulty, undefined, 6)] : [];
  if (all3[0]) all3[0].more += Math.max(0, hidden);
  for (const n of N.items) if (n.key !== "nodes") show.set(n.key, {});
  const links = short(model, wires(model, nets, nodes), show);
  return { direct, was: { direct, nodes: N.all, nets: M.every((x) => !x.group) }, columns: [{ title: "Nodes", items: N.items }, { title: "Networks", items: M }, { title: "Machines", items: all3 }],
    links: [...links, ...M.filter((x) => all3[0] && x.count > 0).map((x) => ({ from: x.key, to: "machines", bad: false }))] };
}

/** The machines beside the first of their networks, so that their lines do not cross without need. */
function place(model, machines, nets) {
  const at = new Map(nets.map((n, i) => [n.key, i])), first = (m) => { const all = m.cards.map((c) => at.get(model.byName.get(m.node)?.at.get(c.on))).filter((i) => i !== undefined); return all.length ? Math.min(...all) : Infinity; };
  return machines.map((m) => [first(m), m]).sort(([a, x], [b, y]) => a - b || byName(x, y) || x.id - y.id).map(([, m]) => m);
}
const ends = (model, machines, nets, shown) => machines.flatMap((m) => [...new Set(m.cards.map((c) => model.byName.get(m.node)?.at.get(c.on)))].filter((k) => k && nets.some((n) => n.key === k)).map((k) => ({ from: k, to: keyOf("machine", m.node, m.id), bad: false }))).filter((l) => shown.has(l.to));

/** What has to be asked to draw the path of a piece: of which nodes, on which networks. */
export function wanted(model, key) {
  const [kind, a, b] = readKey(key), on = (n, keys) => [...n.at].filter(([, k]) => keys.includes(k)).map(([o]) => o);
  const of = (keys, nodes = model.nodes) => nodes.map((n) => ({ node: n.name, on: on(n, keys) })).filter((x) => x.on.length);
  if (kind === "machine") return [{ node: a, id: Number(b) }];
  if (kind === "machines") return model.nodes.filter((n) => n.machines).map((n) => ({ node: n.name }));
  if (kind === "node") return model.byName.get(a)?.machines ? [{ node: a }] : [];
  if (kind === "port") { const p = model.ports.get(key); return p ? of(carried(model, p), [p.node]) : []; }
  if (kind === "tunnel") return of(model.tunnels.get(key)?.nets ?? [], model.nodes.filter((n) => [a, b].includes(n.name)));
  if (kind === "kind") return [];
  return model.nets.has(key) ? of([key]) : [];
}
/** The networks that go by a card, also through its group. */
const carried = (model, p) => [...new Set([...p.nets, ...(p.in ? model.ports.get(p.in)?.nets ?? [] : [])])];

/**
 * Only what goes by that piece, both ways, and nothing else. `machines` is what each node answered: `{ total, faults, machines }` by its name, of which `rows`
 * are drawn: those with a fault first, and the rest counted, to open them by tag, by node or by name.
 */
export function path(model, key, { rows, machines = new Map(), opened = new Set(), by = "node", filter = {} }) {
  const [kind, a, b] = readKey(key);
  let nodes = [], nets = [], title = "", item = null, ports = [];
  const all = (n) => n.ports.filter(usedPort);
  if (kind === "node") { const n = model.byName.get(a); if (!n) return null; [nodes, title, item, nets] = [[n], a, nodeItem(n), inOrder([...n.at.values()].map((k) => model.nets.get(k)))]; ports = all(n); }
  else if (kind === "port") {
    const p = model.ports.get(key);
    if (!p) return null;
    [nodes, title, item] = [[p.node], p.title, portItem(model, p)];
    nets = inOrder(carried(model, p).map((k) => model.nets.get(k)));
    ports = [p, ...(p.in ? [model.ports.get(p.in)] : []), ...p.members.map((k) => model.ports.get(k))].filter(Boolean);
  } else if (kind === "machine") {
    const m = machines.get(a)?.machines.find((x) => x.id === Number(b)), n = model.byName.get(a);
    if (!n) return null;
    [nodes, title, item] = [[n], m?.name ?? `Machine ${b}`, m && machineItem(m, model)];
    nets = inOrder([...new Set((m?.cards ?? []).map((c) => n.at.get(c.on)).filter(Boolean))].map((k) => model.nets.get(k)));
  } else if (kind === "tunnel") {
    const t = model.tunnels.get(key);
    if (!t) return null;
    nodes = [a, b].map((x) => model.byName.get(x)).filter(Boolean);
    [title, item, nets] = [`${a} and ${b}`, { key, state: "bad", faults: [{ text: t.text }], lines: [] }, inOrder(t.nets.map((k) => model.nets.get(k)))];
  } else if (kind === "kind") {
    nets = inOrder(model.nets.values()).filter((n) => n.kind === a);
    if (!nets.length) return null;
    nodes = model.nodes.filter((n) => nets.some((x) => x.on.some((o) => o.node === n)));
    title = KINDS.find(([k]) => k === a)?.[1] ?? a;
  } else if (kind === "machines") { title = "Machines"; nodes = model.nodes; }
  else {
    const n = model.nets.get(key);
    if (!n) return null;
    [nodes, title, item, nets] = [n.on.map((o) => o.node), n.name, netItem(n), [n]];
  }
  const some3 = sift(model, filter);
  if (Object.values(filter).some(Boolean) && ["kind", "machines", "node"].includes(kind)) [nets, nodes] = [nets.filter((n) => some3.nets.includes(n)), nodes.filter((n) => some3.nodes.includes(n) || kind === "node")];
  nodes = [...nodes].sort(byName);
  if (!ports.length && kind !== "kind" && kind !== "machines") {
    const over = nets.flatMap((n) => n.on).filter((o) => nodes.includes(o.node)).flatMap((o) => o.over ?? []);
    const add = (k) => { const p = model.ports.get(k); return p ? [p, ...p.members.flatMap(add)] : []; };
    ports = [...new Set(over)].flatMap(add);
  }
  ports = [...new Set(ports)];
  const show = new Map(), open = (k) => (opened.has(k) ? Infinity : rows);
  const N = kind === "machines" ? { items: [] } : shorten(nodes, open("nodes"), nodes.length <= rows, (n) => nodeItem(n, { closed: ports.length === 0 }), (rest) => {
    rest.forEach((n) => show.set(n.key, { to: "nodes" }));
    return [closed("nodes", "node", plural(rest.length, rest.length < nodes.length ? "more node" : "node"), [some(rest.map((n) => n.name))], [], "open")];
  });
  const shown = new Set(N.items.map((i) => i.key)), order = new Map(nodes.flatMap(portsInOrder).map((p, i) => [p.key, i]));
  // With one network and many nodes, its cards are said beside each node and not in one more box each.
  const boxes = nodes.length * 2 <= Math.max(6, rows / 2) || kind === "node" || kind === "port" || kind === "machine";
  const left = N.items.flatMap((i) => [i, ...(boxes ? ports.filter((p) => p.node.key === i.key).sort((x, y) => order.get(x.key) - order.get(y.key)).map((p) => portItem(model, p, { parent: ports.includes(model.ports.get(p.in)) ? p.in : i.key })) : [])]);
  if (!boxes) for (const i of left) { const mine = ports.filter((p) => p.node.key === i.key && !p.in); if (mine.length) i.lines = [`By ${some(mine.map((p) => p.title))}`, ...i.lines]; const bad = ports.filter((p) => p.node.key === i.key).flatMap((p) => p.problems.map((text) => ({ key: p.key, text: `${p.title}: ${text}` }))); i.faults = [...bad, ...i.faults.filter((f) => !bad.some((x) => x.key === f.key))]; if (bad.length) i.state = "bad"; }
  left.forEach((i) => shown.add(i.key));
  nets.forEach((n) => show.set(n.key, {}));
  const M = shorten(nets, open("nets"), nets.length <= rows, netItem, (rest) => {
    rest.forEach((n) => show.set(n.key, { to: "nets" }));
    return [closed("nets", "network", calls(rest, rest.length < nets.length), [some(rest.map((n) => n.name))], [], "open")];
  });
  if (!M.all) M.items.forEach((i) => i.key !== "nets" && show.set(i.key, {}));
  for (const k of shown) if (!show.has(k)) show.set(k, {});
  const about = ["port", "node", "network", "nat", "bridge"].includes(kind) ? key : null, listed = pick(model, machines, { rows: open("machines"), opened, by, filter, nets, about });
  const links = short(model, wires(model, nets, nodes), show), known = new Set(listed.items.map((i) => i.key));
  const last = [...ends(model, listed.machines, nets, known).map((l) => ({ ...l, from: show.get(l.from)?.to ?? l.from })), ...listed.items.filter((i) => i.group).flatMap((i) => i.nets.map((k) => ({ from: show.get(k)?.to ?? k, to: i.key, bad: false })))];
  const joined = new Map([...links, ...last].map((l) => [`${l.from} ${l.to}`, l]));
  const columns = [{ title: "Nodes and cards", items: left }, { title: "Networks", items: kind === "machines" ? [] : M.items }, { title: "Machines", items: listed.items }].filter((c) => c.items.length);
  return { title, item, columns, links: [...joined.values()], focus: key, machines: listed.machines };
}

/** NAT is of each node, and nobody counts it as one of their networks. */
const calls = (rest, more) => { const own = rest.filter((n) => n.kind !== "nat").length; return `${plural(own, more ? "more network" : "network")}${own < rest.length ? " and NAT" : ""}`; };
/** The machines that are drawn one by one, and the rest in groups. */
function pick(model, answers, { rows, opened, by, filter, nets, about }) {
  const order = (l) => place(model, l, nets), got = [...answers].flatMap(([node, a]) => a.machines.map((m) => ({ ...m, node }))).filter((m) => (!filter.tag || m.tags.includes(filter.tag)) && (!filter.node || m.node === filter.node) && (!filter.faulty || m.problems.length));
  const total = count([...answers.values()], (a) => a.total);
  const item = (m) => machineItem(m, model, about);
  // Those that are not here are only known by their count.
  const lost = Object.values(filter).some(Boolean) ? 0 : total - got.length;
  if (got.length + lost <= rows) return { items: order(got).map(item), machines: got };
  const bad = got.filter((m) => m.problems.length).slice(0, Math.max(3, rows - 4)), first = order(bad), rest = got.filter((m) => !bad.includes(m)), items = first.map(item), machines = [...first];
  const names = by === "tag" ? group(rest.flatMap((m) => (m.tags.length ? m.tags : [""]).map((t) => ({ t, m }))), (x) => x.t) : by === "network" ? group(rest.flatMap((m) => [...new Set(m.cards.map((c) => c.on))].map((t) => ({ t: model.nets.get(model.byName.get(m.node)?.at.get(t))?.name ?? "No network", m }))), (x) => x.t) : group(rest.map((m) => ({ t: m.node, m })), (x) => x.t);
  const missing = new Map([...answers].map(([node, a]) => [node, a.total - a.machines.length]));
  const label = (t) => (by === "tag" ? (t ? `Tag ${t}` : "Without a tag") : t);
  for (const [t, list] of [...names].sort(([x], [y]) => (x === "") - (y === "") || x.localeCompare(y, "en", { numeric: true }))) {
    const all = list.map((x) => x.m), id = `some/${by}/${t}`, plus = by === "node" ? missing.get(t) : 0, on = [...new Set(all.flatMap((m) => m.cards.map((c) => model.byName.get(m.node)?.at.get(c.on))))].filter((k) => nets.some((n) => n.key === k));
    const isOpen = opened.has(id), running = all.filter((m) => m.status !== "stopped").length;
    items.push({ key: id, kind: "vm", title: label(t), lines: [`${plural(all.length + plus, bad.length ? "more machine" : "machine")}${plus ? "" : `, ${running.toLocaleString("en")} on`}`], state: "ok", faults: [], group: true, act: "open", open: isOpen, nets: on });
    if (isOpen) {
      const shown = order(all).filter((m) => !machines.includes(m));
      items.push(...shown.map((m) => ({ ...item(m), parent: id })));
      machines.push(...shown);
      if (plus > 0) items.push({ key: `more/${t}`, kind: "vm", title: `${plus.toLocaleString("en")} more`, lines: ["Look for them by name"], state: "unknown", faults: [], group: true, act: "find", nets: [], parent: id });
    }
  }
  if (by !== "node" && lost > 0) items.push({ key: "more/all", kind: "vm", title: `${lost.toLocaleString("en")} more`, lines: ["Look for them by name"], state: "unknown", faults: [], group: true, act: "find", nets: [] });
  return { items, machines };
}

/** What is found by a name, an address or a number: first what is called exactly so. */
export function search(model, machines, text, most = 12) {
  const word = text.trim().toLowerCase();
  if (!word) return [];
  const all = [...model.nets.values()].map((n) => ({ key: n.key, kind: "network", name: n.name, hint: [n.vlan && `VLAN ${n.vlan}`, n.of ?? (n.on.length > 1 ? `${n.on.length} nodes` : n.on[0]?.node.name)].filter(Boolean).join(", "), find: [n.name, n.vlan && `vlan ${n.vlan}`, ...n.cidrs] }))
    .concat(model.nodes.map((n) => ({ key: n.key, kind: "node", name: n.name, hint: "Node", find: [n.name] })), [...model.ports.values()].map((p) => ({ key: p.key, kind: p.kind === "group" ? "cluster" : "port", name: p.title, hint: `Card of ${p.node.name}`, find: [p.title, p.name] })),
      machines.map((m) => ({ key: keyOf("machine", m.node, m.id), kind: m.kind, name: m.name, hint: model.nodes.length > 1 ? m.node : String(m.id), find: [m.name, String(m.id), ...m.find] })));
  const score = (x) => Math.min(...x.find.filter(Boolean).map((f) => { const t = String(f).toLowerCase(); return t === word ? 0 : t.startsWith(word) ? 1 : t.includes(word) ? 2 : 9; }));
  return all.map((x) => [score(x), x]).filter(([s]) => s < 9).sort(([a, x], [b, y]) => a - b || byName(x, y)).slice(0, most).map(([, x]) => x);
}
