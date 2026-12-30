// Is what somebody draws in the map right? What can be joined and why not, the words of it, what others change meanwhile, what is told to
// each node, and that going back leaves it as it was.
// node crates/oxhive-vm/tests/tools/sketch.mjs [FOLDER]
import assert from "node:assert/strict";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { SIZES, nets, sample } from "./map-sample.mjs";

const root = resolve(process.argv[2] ?? fileURLToPath(new URL("../../ui", import.meta.url)));
const K = await import(pathToFileURL(join(root, "sketch.js")).href), D = await import(pathToFileURL(join(root, "drawing.js")).href);
let done = 0;
const test = (name, fn) => { try { fn(); done++; } catch (e) { console.log(`WRONG: ${name}\n${e.stack.split("\n").slice(0, 14).join("\n")}`); process.exitCode = 1; } };
const copy = structuredClone;

const face = (name, more) => ({ name, group: null, up: true, carrier: true, needed: null, keeper: null, tagged: true, whole: true, users: [], problems: [], facts: {}, ...more });
const named = (network, more) => ({ mode: "named", network, addresses: [], any_address: false, dhcp_server: false, ...more });
const node = (name, more) => ({ name, own: name, mark: `mark-${name}`, up: true, manage: true, why: "", busy: false, revision: "1", interfaces: [face("eno1", { needed: "carries the way out", whole: false }), face("eno2"), face("eno3"), face("eno4")],
  intent: { nodes: [{ name, ip: "192.0.2.1" }], bonds: [], networks: [], groups: [], rules: [] }, view: { me: `mark-${name}`, nodes: ["a", "b"].filter((x) => x !== name).map((x) => ({ name: x, fingerprint: `mark-${x}` })), networks: [] }, guests: [], ...more });
const guest = (id, name, cards, more) => ({ id, name, box: id > 1_000_000, may: true, why: "", away: false, status: "running", tags: [], ips: {}, cards: cards.map((c, slot) => (id > 1_000_000 ? c : { slot, ...c })), ...more });
const lan = { name: "lan", kind: { vlan: { vlan: 20, interfaces: { a: "eno2" } } }, cidrs: ["10.0.0.0/24"], mtu: null }, inner = { name: "inner", kind: { local: { node: "a" } }, cidrs: ["10.1.0.0/24"], mtu: null, dhcp: {} };
const world = () => ({ nodes: [node("a", {
  intent: { nodes: [{ name: "a", ip: "192.0.2.1" }], bonds: [], networks: [copy(lan), copy(inner)], groups: [{ name: "web", vms: ["vm-100"] }], rules: [{ name: "r1", from: { group: "web" }, to: "web", services: ["tcp/80"] }, { name: "r2", from: { cidr: "10.0.0.0/8" }, to: "web", services: ["tcp/443"] }] },
  guests: [guest(100, "web", [named("lan")], { ips: { "net:lan": ["10.0.0.5"] } }), guest(101, "db", [{ mode: "user", forwards: [] }]), guest(1_000_001, "cache", [{ mode: "nat", ports: [] }]), guest(102, "locked", [named("lan")], { may: false, why: "Your role does not include this" })],
}), node("b", { intent: { nodes: [{ name: "b", ip: "192.0.2.2" }], bonds: [], networks: [], groups: [], rules: [] }, guests: [guest(200, "mail", [{ mode: "user", forwards: [] }])] })] });
const answers = (w) => w.nodes.map((n) => ({ name: n.name, state: "ok", map: { state: "ok", out: ["eno1"], bridges: [], faults: [], pieces: n.interfaces.map((i) => ({ name: i.name, kind: "card", link: i.carrier })), ways: [],
  networks: [...n.intent.networks.map((x) => ({ name: x.name, kind: x.kind.vlan ? "vlan" : "local", vlan: x.kind.vlan?.vlan ?? undefined, over: x.kind.vlan?.interfaces[n.own], cidrs: x.cidrs })), ...n.view.networks.filter((x) => x.accepted).map((x) => ({ name: x.definition.name, kind: "shared", id: x.id, nodes: 2, cidrs: [x.definition.cidr] }))] } }));
const NET = { lan: "network/lan~20", inner: "network/inner%40a", web: "machine/a/100", db: "machine/a/101", cache: "machine/a/1000001", mail: "machine/b/200", eno1: "port/a/eno1", eno2: "port/a/eno2", eno3: "port/a/eno3", eno4: "port/a/eno4", a: "node/a", b: "node/b", nat: "nat/a" };
/** A person with the drawing in front. */
function hand(w = world(), d = K.blank()) {
  const me = { w, d, get model() { return K.drawn(w, me.d, answers(w)); } };
  const at = (k) => K.thing(w, me.model, NET[k] ?? k);
  me.can = (a, b, from) => K.join(w, me.d, me.model, at(a), at(b), from);
  me.join = (a, b, more, from) => { const x = me.can(a, b, from); assert.ok(x.apply, `${a} with ${b}: ${x.why}`); me.d = x.apply(more); return x.does; };
  me.part = (a, b) => { const x = K.part(w, me.d, me.model, at(a), at(b)); if (x.why) return x.why; me.d = x.apply(); return x.does; };
  me.remove = (a, more) => { const x = K.remove(w, me.d, me.model, at(a), more); if (x.why) return x.why; me.d = x.apply(); return x.does; };
  me.words = () => K.told(w, me.d).map((x) => [x.text, ...x.more].join(". "));
  me.key = (what) => [...me.model.nets.keys()].find((k) => k.startsWith(`network/${what}`));
  return me;
}

test("a machine goes from one network to another, and says what does not go with it", () => {
  const h = hand();
  assert.equal(h.join("web", "inner", undefined, "net:lan"), "Moves web from lan to inner");
  assert.deepEqual(h.words(), ["web moves from lan to inner. Its address 10.0.0.5 does not go with it"]);
  assert.deepEqual(h.d.nodes.a.cards[100].now, [{ slot: 0, ...named("inner") }]);
  h.join("web", "lan", undefined, "net:inner");
  assert.ok(K.nothing(h.d), "what is put back is not a change");
});

test("each thing that cannot be says why", () => {
  const h = hand();
  for (const [a, b, why] of [["web", "db", /both to the same one/], ["web", "eno2", /network goes out by the card/], ["web", "lan", /already on lan/], ["mail", "lan", /not on b, where mail is/], ["mail", "inner", /only inside a/], ["eno1", "eno2", /the node needs it/], ["nat", "eno2", /wherever the node goes out/], ["lan", "eno2", /already goes out/], ["inner", "b", /only inside a/], ["lan", "inner", /a machine that has a card on each/], ["machine/a/102", "inner", /role/], ["lan", "lan", /same piece/]]) assert.match(h.can(a, b).why ?? "", why, `${a} ${b}`);
  assert.equal(h.can("inner", "eno3").why, h.can("eno3", "inner").why, "from any of the two ends");
});

test("a network gets its way out, with its VLAN, and nobody gets that of another", () => {
  const h = hand();
  assert.throws(() => h.join("inner", "eno2", { vlan: 20 }), /lan already is VLAN 20/);
  assert.equal(h.can("inner", "eno2").ask.gives, true);
  h.join("inner", "eno2", { vlan: 30 });
  assert.deepEqual(h.d.nodes.a.want.networks[1].kind, { vlan: { vlan: 30, interfaces: { a: "eno2" } } });
  assert.match(h.words()[0], /inner on a goes by eno2, VLAN 30, and not only inside the node. The node stops giving its addresses/);
  assert.match(h.part(h.key("inner"), "eno2"), /stays only inside a/);
  assert.throws(() => h.join("inner", "eno1", { vlan: null }), /only go by it with a VLAN/);
});

test("the same network in another node keeps its VLAN", () => {
  const h = hand();
  h.join("lan", "port/b/eno3");
  assert.deepEqual(h.d.nodes.b.want.networks[0].kind, { vlan: { vlan: 20, interfaces: { b: "eno3" } } });
  assert.equal(h.model.nets.get(NET.lan).on.length, 2);
  h.join("mail", "lan", undefined, "nat");
  assert.equal(K.orders(h.w, h.d)[0].node, "b");
});

test("two cards make a group, with the networks that they had", () => {
  const h = hand();
  assert.deepEqual(h.can("eno2", "eno3").ask.cards, ["eno2", "eno3"]);
  h.join("eno2", "eno3", { name: "main", cards: ["eno2", "eno3"], mode: "lacp" });
  assert.equal(h.d.nodes.a.want.networks[0].kind.vlan.interfaces.a, "oxn-main");
  assert.match(h.can("lan", "eno3").why, /part of the group main/);
  h.join("eno4", "port/a/oxn-main");
  assert.deepEqual(h.d.nodes.a.want.bonds[0].cards, ["eno2", "eno3", "eno4"]);
  assert.equal(h.remove("port/a/oxn-main"), "Undoes the group main");
  assert.ok(K.nothing(h.d));
});

test("what somebody is on is not deleted without saying it", () => {
  const h = hand();
  assert.match(h.remove("lan"), /web and locked are on it/);
  assert.match(h.remove("lan", { all: true }), /role/);
  h.w.nodes[0].guests.pop();
  assert.equal(h.remove("lan", { all: true }), "Deletes lan");
  assert.deepEqual(h.words(), ["Delete lan on a", "Disconnect web from lan. Its address 10.0.0.5 does not go with it. It is left without network"]);
  assert.match(h.can("db", "lan").why, /goes away in this drawing/);
});

test("a new network between nodes is made by one and accepted by the other", () => {
  const h = hand();
  h.join("a", "b", { name: "both", cidr: "10.9.0.0/24", shares: 8 });
  h.join("mail", h.key("both"), undefined, "nat");
  h.join("web", h.key("both"), undefined, "net:lan");
  assert.ok(h.words().some((x) => /2 rules stop being used for it/.test(x)), h.words().join("\n"));
  const o = K.orders(h.w, h.d);
  assert.deepEqual(o.map((x) => x.node), ["a", "b"]);
  assert.deepEqual(o[0].body().between[0].network.members, ["mark-a", "mark-b"]);
  assert.equal(o[1].waits[0].from, "a");
  assert.deepEqual(o[1].body(new Map([["both", "x1"]])).between, [{ do: "accept", id: "x1", name: "both" }]);
  assert.match(h.part(h.key("both"), "a"), /web of a is on both/);
});

const agreed = (w, members) => { for (const n of w.nodes) if (members.includes(n.name)) n.view.networks.push({ id: "x1", revision: "7", accepted: true, member: true, conflicts: [], problems: [], definition: { name: "far", cidr: "10.8.0.0/24", shares: 4, gateway: null, dns: [], names: false, ipv6: null, groups: [], rules: [], members: members.map((m) => ({ fingerprint: `mark-${m}` })) }, members: [] }); return w; };
test("a node joins a network that exists, and leaves it", () => {
  const h = hand(agreed(world(), ["a"])), key = h.key("far");
  assert.equal(h.join("b", key), "Joins b to far");
  const o = K.orders(h.w, h.d);
  assert.deepEqual([o[0].node, o[0].body().between[0].change.members, o[1].body().between], ["a", ["mark-a", "mark-b"], [{ do: "accept", id: "x1", name: "far" }]]);
  assert.match(h.part(key, "b"), /Takes b out/);
  assert.ok(K.nothing(h.d));
  h.part(key, "a");
  assert.deepEqual(K.orders(h.w, h.d)[0].body().between, [{ do: "leave", id: "x1" }]);
});

test("what somebody else does meanwhile is not written over", () => {
  const h = hand();
  h.join("inner", "eno3", { vlan: 30 });
  h.join("web", h.key("inner"), undefined, "net:lan");
  const w = world(), n = w.nodes[0];
  n.revision = "2";
  n.intent.networks.push({ name: "new", kind: { local: { node: "a" } }, cidrs: ["10.7.0.0/24"], mtu: null });
  let r = K.rebase(w, h.d);
  assert.deepEqual([r.others, r.draft.clashes, r.draft.nodes.a.want.networks.map((x) => x.name), r.draft.nodes.a.revision], [["the networks of a"], [], ["lan", "inner", "new"].sort((a, b) => n.intent.networks.findIndex((x) => x.name === a) - n.intent.networks.findIndex((x) => x.name === b)), "2"]);
  assert.deepEqual(K.told(w, r.draft).length, 2, "theirs is not one of mine");
  // The same thing by both.
  n.revision = "3";
  n.intent.networks[1].cidrs = ["10.6.0.0/24"];
  n.guests[0].cards = [];
  r = K.rebase(w, r.draft);
  assert.deepEqual(r.draft.clashes.map((c) => c.text), ["inner", "the cards of web"]);
  const again = K.rebase(w, r.draft);
  assert.deepEqual([again.others, again.draft.clashes.length], [[], 2], "it goes on waiting, and is said once");
  const mine = K.settle(w, r.draft, r.draft.clashes[0], true), theirs = K.settle(w, r.draft, r.draft.clashes[0], false);
  assert.equal(mine.nodes.a.want.networks.find((x) => x.name === "inner").kind.vlan.vlan, 30);
  assert.deepEqual(theirs.nodes.a.want, null, "nothing of mine is left in the networks");
  assert.equal(K.rebase(w, mine).draft.clashes.length, 1);
  assert.ok(K.nothing(K.settle(w, theirs, r.draft.clashes[1], false)));
});

test("what is done is no longer in the draft, and going back leaves it as it was", () => {
  const h = hand();
  h.join("inner", "eno3", { vlan: 30 });
  h.join("web", h.key("inner"), undefined, "net:lan");
  h.join("db", "lan", undefined, "nat");
  const w = world();
  w.nodes[0].revision = "2";
  w.nodes[0].intent = copy(h.d.nodes.a.want);
  w.nodes[0].guests[0].cards = [{ ...h.d.nodes.a.cards[100].now[0], mac: { of: 100 } }];
  const left = K.rebase(w, h.d);
  assert.deepEqual([K.told(w, left.draft).map((x) => x.text), left.others], [["db moves from NAT to lan"], []]);
  const b = K.back(w, h.d);
  assert.deepEqual(b.nodes.a.want, world().nodes[0].intent);
  assert.deepEqual(Object.keys(b.nodes.a.cards), ["100"]);
  assert.equal(b.nodes.a.cards[100].now[0].network, "lan");
});

test("the drawing has the unused cards, and marks what is new and what goes", () => {
  const h = hand();
  h.join("web", "inner", undefined, "net:lan");
  h.join("inner", "eno3", { vlan: 30 });
  const s = K.scene(h.w, h.d, h.model, { rows: 20 }), of = (k) => s.columns.flatMap((c) => c.items).find((i) => i.key === k);
  assert.ok(of("port/a/eno4"));
  assert.equal(of("network/inner~30").mark, "changed");
  const line = (a, b) => s.links.find((l) => l.from === a && l.to === b)?.mark;
  assert.deepEqual([line("network/lan~20", NET.web), line("network/inner~30", NET.web), line("port/a/eno3", "network/inner~30")], ["gone", "new", "new"]);
  assert.ok(D.arrange(s, { width: 1100, em: 16, measure: (t) => t.length * 6.5, tall: 36 }));
});

test("with many, what the draft touches is outside of the groups, and it is fast", () => {
  const x = sample(SIZES.large), w = { nodes: x.nodes.map((n) => { const a = nets(n, x.nodes); return { name: n.name, own: n.name, mark: a.shared.me, up: true, manage: true, busy: false, revision: "1", intent: a.networks.data.intent, interfaces: a.networks.data.interfaces, view: a.shared,
    guests: n.machines.map((m) => guest(m.id, m.name, m.cards.map((c) => (c.on === "nat" ? { mode: "user", forwards: [] } : named(c.on.slice(4)))), { tags: m.tags, status: m.status })) }; }) };
  const all = x.nodes.map((n) => ({ name: n.name, state: "ok", map: n.map }));
  let d = K.blank();
  const model = K.drawn(w, d, all), t = [...model.nets.values()].find((n) => n.kind === "local" && n.on[0].node.name === "node-1"), g = w.nodes[0].guests[3];
  const a = K.join(w, d, model, K.thing(w, model, `machine/node-1/${g.id}`), K.thing(w, model, t.key), K.onOf(g.cards[0]));
  d = a.apply();
  const began = performance.now();
  let s;
  for (let i = 0; i < 5; i++) s = K.scene(w, d, K.drawn(w, d, all), { rows: 14 });
  const each = (performance.now() - began) / 5, items = s.columns.flatMap((c) => c.items);
  assert.equal(K.told(w, d).length, 1, a.does);
  assert.ok(items.some((i) => i.key === `machine/node-1/${g.id}` && i.mark === "changed") && items.some((i) => i.key === t.key));
  assert.ok(items.length < 120, `${items.length} pieces`);
  assert.ok(each < 150, `${each} ms`);
  console.log(`large: ${items.length} pieces, ${each.toFixed(1)} ms from the answers to what is drawn`);
});

if (!process.exitCode) console.log(`${done} right`);
