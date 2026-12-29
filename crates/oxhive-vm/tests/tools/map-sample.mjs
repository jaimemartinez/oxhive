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
/** What a node answers to `GET /networks/map/machines?…`. */
export function page(node, q) {
  const on = q.get("on")?.split(","), id = q.get("id"), tag = q.get("tag");
  const found = node.machines.filter((m) => (!on || m.cards.some((c) => on.includes(c.on))) && (!id || String(m.id) === id) && (!tag || m.tags.includes(tag)) && (!q.has("faults") || m.problems.length)).sort((a, b) => (a.problems.length === 0) - (b.problems.length === 0) || a.name.localeCompare(b.name));
  return { total: found.length, faults: found.filter((m) => m.problems.length).length, machines: found.slice(0, Math.min(200, Number(q.get("limit") ?? 200))) };
}
export const SIZES = { small: { nodes: 1, networks: 3, machines: 5 }, middle: { nodes: 8, networks: 40, machines: 300 }, large: { nodes: 32, networks: 200, machines: 2000 } };
