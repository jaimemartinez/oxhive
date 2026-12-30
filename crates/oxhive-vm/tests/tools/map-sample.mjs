// Nodes, networks and machines that are made up, as each node tells them to the map, for the tests and for looking at it in a browser.
// The same size gives always the same ones. `fault` puts one more thing wrong, in the place that it is told.

const words = ["web", "db", "cache", "mail", "files", "build", "queue", "print", "wiki", "auth"], places = ["office", "shop", "lab", "guests", "voice", "cameras", "backup", "stores", "payroll", "tests"];

/** `{ nodes: [{ name, map, machines }] }`, where `machines` are all of that node, as `GET /networks/map/machines` gives them. */
export function sample({ nodes, networks, machines, fault = null, seed = 7 }) {
  let last = seed;
  const dice = (n) => { last = (last * 16807) % 2147483647; return last % n; };
  const nets = Array.from({ length: networks }, (_, i) => {
    const name = networks <= places.length ? places[i] : `${places[i % places.length]}-${Math.floor(i / places.length) + 1}`, kind = nodes === 1 ? ["vlan", "vlan", "local"][i % 3] : ["vlan", "vlan", "vlan", "shared", "local"][i % 5];
    return { name, kind, i, vlan: kind === "vlan" ? 100 + i : undefined, cidr: `10.${Math.floor(i / 250)}.${i % 250}.0/24`, home: kind === "local" ? i % nodes : null };
  });
  const names = Array.from({ length: nodes }, (_, i) => (nodes === 1 ? "home" : `node-${i + 1}`));
  const list = names.map((name) => ({ name, machines: [] }));
  for (let i = 0; i < machines; i++) {
    const node = i % nodes, may = nets.filter((n) => n.home === null || n.home === node), first = may[dice(may.length)], second = dice(6) === 0 ? may[dice(may.length)] : null;
    const id = 100 + i, on = dice(12) === 0 ? ["nat"] : [...new Set([first, second].filter(Boolean))].map((n) => `net:${n.name}`);
    list[node].machines.push({ id, kind: dice(5) === 0 ? "container" : "machine", name: machines < 10 ? words[i] : `${words[dice(words.length)]}-${id}`, status: dice(5) === 0 ? "stopped" : "running", tags: [["shop", "office", "test"][dice(3)]], protected: dice(4) === 0, problems: [],
      cards: on.map((o, c) => ({ on: o, mac: `52:54:00:${[id >> 8, id & 255, c].map((b) => b.toString(16).padStart(2, "0")).join(":")}`, ips: o === "nat" ? [] : [nets.find((n) => `net:${n.name}` === o).cidr.replace("0/24", String(2 + (i % 250)))] })) });
  }
  return { nodes: list.map((n, k) => {
    const mine = nets.filter((x) => x.home === null || x.home === k), bad = fault?.node === n.name ? fault : null;
    const pieces = [{ name: "eno1", kind: "card", link: true, speed: 1000, in: "bond0", working: true, node: "supports bond0" }, { name: "eno2", kind: "card", link: true, speed: 1000, in: "bond0" }, { name: "bond0", kind: "group", link: true, speed: 2000, label: "up", mode: "lacp", node: "carries the default route" },
      { name: "eno3", kind: "card", link: true, speed: 10000 }, { name: "eno4", kind: "card", link: false }];
    const faults = [], put = (f) => faults.push(f);
    if (bad?.what === "card") { const p = pieces.find((x) => x.name === bad.name); p.link = false; p.problems = ["It has no link: look at its cable"]; put({ what: "card", name: p.name, text: p.problems[0] }); }
    if (bad?.what === "tunnel") put({ what: "tunnel", name: bad.name, networks: mine.filter((x) => x.kind === "shared").map((x) => x.name), text: "It does not answer through the tunnel" });
    if (bad?.what === "network") put({ what: "network", name: bad.name, network: bad.name, text: "Create the switch oxb-x" });
    if (bad?.what === "machine") { const m = n.machines.find((x) => x.id === bad.id); m.problems = ["It runs, and its card is not connected to the network"]; put({ what: "machine", name: m.name, id: m.id, on: m.cards.map((c) => c.on), text: m.problems[0] }); }
    const ways = new Map();
    for (const m of n.machines) { const on = [...new Set(m.cards.map((c) => c.on))].sort(), key = on.join(" "), w = ways.get(key) ?? { on, machines: 0, running: 0 }; w.machines++; w.running += m.status !== "stopped"; if (m.protected) w.protected = (w.protected ?? 0) + 1; if (m.problems.length) w.faults = (w.faults ?? 0) + 1; ways.set(key, w); }
    const tags = (name) => { const t = {}; for (const m of n.machines) if (m.cards.some((c) => c.on === `net:${name}`)) for (const x of m.tags) t[x] = (t[x] ?? 0) + 1; return Object.keys(t).length ? { tags: t } : {}; };
    return { ...n, map: { state: "ok", out: ["bond0"], bridges: [], pieces, ways: [...ways.values()], faults, more_faults: 0,
      networks: mine.map((x) => ({ name: x.name, cidrs: [x.cidr], ...tags(x.name), ...(x.kind === "vlan" ? { kind: "vlan", vlan: x.vlan, over: x.i % 4 === 1 ? "eno3" : "bond0" } : x.kind === "shared" ? { kind: "shared", id: `s${x.i}`, nodes: nodes } : { kind: "local", over: undefined }), ...(bad?.what === "network" && bad.name === x.name ? { problems: ["Create the switch oxb-x"] } : {}) })) } };
  }) };
}
/** What a node answers to `GET /networks` and `GET /networks/shared`, for whoever may draw on them. `all` are the nodes of the sample. */
export function nets(node, all) {
  const { map, name } = node, kinds = { vlan: (x) => ({ vlan: { vlan: x.vlan ?? null, interfaces: { [name]: x.over === "bond0" ? "oxn-up" : x.over } } }), local: () => ({ local: { node: name } }) };
  const own = map.networks.filter((x) => kinds[x.kind]).map((x) => ({ name: x.name, kind: kinds[x.kind](x), cidrs: x.cidrs, mtu: null }));
  const users = (i) => own.filter((x) => x.kind.vlan?.interfaces[name] === i).map((x) => x.name);
  const intent = { nodes: [{ name, ip: "192.0.2.1", mtu: 1500 }], bonds: [], networks: own, groups: [{ name: "first", vms: node.machines.slice(0, 2).map((m) => `vm-${m.id}`) }], rules: [{ name: "web", from: { group: "first" }, to: "first", services: ["tcp/80"] }], exits: [], broken: [] };
  const interfaces = map.pieces.map((p) => ({ name: p.name, group: null, up: true, carrier: p.link, needed: p.node ?? null, keeper: p.name === "bond0" ? "the system" : null, tagged: !p.in, whole: !p.in && !p.node, users: p.in ? [p.in] : users(p.name), problems: [], facts: { speed: p.speed ?? 0, received: 0, sent: 0, errors: 0 } }));
  const mark = (n) => String(all.indexOf(n) + 1).padStart(64, "0"), shared = map.networks.filter((x) => x.kind === "shared");
  return { networks: { state: "ok", data: { node: name, revision: "1", intent, interfaces, ports: [], networks: own.map((x) => ({ name: x.name, here: true, problems: [] })), addresses: ["192.0.2.1"], pending: null, crossing: null, shared: shared.map((x) => ({ name: x.name, cidrs: x.cidrs })) } },
    shared: { me: mark(node), nodes: all.filter((n) => n !== node).map((n) => ({ fingerprint: mark(n), name: n.name })), networks: shared.map((x) => ({ id: x.id, revision: "1", accepted: true, member: true, conflicts: [], problems: [], definition: { name: x.name, cidr: x.cidrs[0], shares: 32, gateway: null, dns: [], names: false, ipv6: null, groups: [], rules: [], members: all.map((n) => ({ fingerprint: mark(n), name: n.name })) },
      members: all.map((n) => ({ fingerprint: mark(n), name: n.name, me: n === node, paired: true, accepted: true, heard: true, cards: [], contact: { connected: true, since: 1 } })) })) } };
}
/** An order of `POST /networks/drawing` done on a made-up node: `state` is what `nets` gave of it. */
export function apply(node, state, body) {
  const { map } = node, data = state.networks.data, steps = [];
  for (const g of body.guests ?? []) { const m = node.machines.find((x) => x.id === g.id); steps.push({ text: `Change the cards of ${m.name}`, state: "done", id: g.id }); m.cards = g.networks.map((c, i) => ({ on: c.network ? `net:${c.network}` : "nat", mac: m.cards[i]?.mac ?? `52:54:00:ff:00:0${i}`, ips: c.addresses ?? [] })); }
  if (body.networks) {
    steps.unshift({ text: "Change the networks of this node", state: "done" });
    data.intent = body.networks.intent;
    data.revision = String(Number(data.revision) + 1);
    const was = new Map(map.networks.map((x) => [x.name, x]));
    map.networks = [...data.intent.networks.map((x) => { const v = x.kind.vlan; return { ...was.get(x.name), name: x.name, cidrs: x.cidrs, kind: v ? "vlan" : "local", vlan: v?.vlan ?? undefined, over: v ? v.interfaces[node.name] : undefined }; }), ...map.networks.filter((x) => x.kind === "shared")];
    const bonds = data.intent.bonds.map((b) => `oxn-${b.name}`);
    map.pieces = map.pieces.filter((p) => !p.name.startsWith("oxn-") || bonds.includes(p.name)).map((p) => (p.in?.startsWith("oxn-") ? { ...p, in: undefined } : p));
    data.interfaces = data.interfaces.filter((i) => !i.group);
    for (const b of data.intent.bonds) {
      const name = `oxn-${b.name}`;
      if (!map.pieces.some((p) => p.name === name)) map.pieces.push({ name, kind: "group", link: true, label: b.name, mode: b.mode, speed: 1000 });
      for (const p of map.pieces) if (b.cards.includes(p.name)) p.in = name;
      data.interfaces.push({ name, group: b.name, up: true, carrier: true, needed: null, keeper: null, tagged: true, whole: true, users: [], problems: [], facts: {} });
    }
  }
  return steps;
}
/** What a node answers to `GET /networks/map/machines?…`. */
export function page(node, q) {
  const on = q.get("on")?.split(","), id = q.get("id"), tag = q.get("tag");
  const found = node.machines.filter((m) => (!on || m.cards.some((c) => on.includes(c.on))) && (!id || String(m.id) === id) && (!tag || m.tags.includes(tag)) && (!q.has("faults") || m.problems.length)).sort((a, b) => (a.problems.length === 0) - (b.problems.length === 0) || a.name.localeCompare(b.name));
  return { total: found.length, faults: found.filter((m) => m.problems.length).length, machines: found.slice(0, Math.min(200, Number(q.get("limit") ?? 200))) };
}
export const SIZES = { small: { nodes: 1, networks: 3, machines: 5 }, middle: { nodes: 8, networks: 40, machines: 300 }, large: { nodes: 32, networks: 200, machines: 2000 } };
