// Is the map of the networks right? What depends on what (groups of cards, machines with two of them, tunnels), where each thing is drawn
// (nothing over another, the same twice), and that with thousands of machines it is still short, fast and says what fails.
// node crates/oxhive-vm/tests/tools/map.mjs [FOLDER]
import assert from "node:assert/strict";
import { gzipSync } from "node:zlib";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { SIZES, page, sample } from "./map-sample.mjs";

const root = resolve(process.argv[2] ?? fileURLToPath(new URL("../../ui", import.meta.url)));
const P = await import(pathToFileURL(join(root, "paths.js")).href), D = await import(pathToFileURL(join(root, "drawing.js")).href);
const EM = 16, ROWS = 11, ROOM = { width: 1000, em: EM, measure: (t, kind) => t.length * (kind === "title" ? 7 : 6.2), tall: 36 };
const build = (s) => P.build(s.nodes.map((n) => ({ name: n.name, state: "ok", map: n.map })));
const ask = (s, model, key) => new Map(P.wanted(model, key).map((w) => { const n = s.nodes.find((x) => x.name === w.node), all = P.wanted(model, key).length; return [w.node, page(n, new URLSearchParams({ limit: String(all > 4 ? 40 : 200), ...(w.on && { on: w.on.join(",") }), ...(w.id && { id: String(w.id) }) }))]; }));
const everyone = (s) => s.nodes.flatMap((n) => n.machines.map((m) => ({ ...m, node: n.name })));
const items = (scene) => scene.columns.flatMap((c) => c.items);
let done = 0;
const test = (name, fn) => { try { fn(); done++; } catch (e) { console.log(`WRONG: ${name}\n${e.stack.split("\n").slice(0, 12).join("\n")}`); process.exitCode = 1; } };

// ---- What depends on what ----

const card = (name, more) => ({ name, kind: "card", link: true, ...more });
const one = (map, name = "a") => ({ name, state: "ok", map: { state: "ok", out: ["bond0"], networks: [], ways: [], faults: [], bridges: [], ...map } });
const home = one({
  pieces: [card("eno1", { in: "bond0" }), card("eno2", { in: "bond0" }), card("bond0", { kind: "group", label: "up", mode: "lacp" }), card("eno3")],
  networks: [{ name: "lan", kind: "vlan", vlan: 20, over: "bond0" }, { name: "shop", kind: "vlan", vlan: 30, over: "eno3" }, { name: "inner", kind: "local" }, { name: "far", kind: "shared", id: "f", nodes: 2 }],
  ways: [{ on: ["net:lan"], machines: 10, running: 8 }, { on: ["net:lan", "net:shop"], machines: 3, running: 3 }, { on: ["net:inner", "net:lan"], machines: 2, running: 1 }, { on: ["nat"], machines: 4, running: 4 }, { on: ["net:inner"], machines: 5, running: 5 }, { on: ["net:far"], machines: 1, running: 1 }, { on: [], machines: 6, running: 0 }],
});
const other = one({ pieces: [card("bond0")], networks: [{ name: "far", kind: "shared", id: "f", nodes: 2 }, { name: "lan", kind: "vlan", vlan: 20, over: "bond0" }, { name: "inner", kind: "local" }], ways: [{ on: ["net:far"], machines: 7, running: 7, protected: 2 }, { on: ["net:lan"], machines: 1, running: 1 }] }, "b");
const numbers = (f) => [f.affected, f.other, f.inside, f.without];

test("one card of a group takes nothing away, and the last one does", () => {
  const m = P.build([home, other]);
  assert.deepEqual(numbers(P.fall(m, "port/a/eno1")), [0, 0, 0, 0]);
  assert.match(P.told(m, "port/a/eno1"), /Nobody is left without network: up goes on with eno2/);
  const broken = structuredClone(home);
  broken.map.pieces[1].link = false;
  const n = P.build([broken, other]);
  assert.deepEqual(numbers(P.fall(n, "port/a/eno1")), numbers(P.fall(m, "port/a/bond0")));
  assert.equal(P.told(n, "port/a/eno2"), "Nobody is left without network: up goes on with eno1.");
});
test("a group that has lost all its cables says who has lost what, and so does each card", () => {
  const broken = structuredClone(home);
  for (const p of broken.map.pieces.slice(0, 3)) p.link = false;
  const n = P.build([broken, other]), whole = P.build([home, other]);
  for (const k of ["port/a/bond0", "port/a/eno1", "port/a/eno2"]) {
    assert.deepEqual(numbers(P.fall(n, k)), numbers(P.fall(whole, "port/a/bond0")), k);
    assert.match(P.told(n, k), /machines have lost/, k);
  }
});

test("a group: who has another card, who stays with its node and who has nothing", () => {
  // Of lan 10 and 2 stay with those of their node, 3 have shop; NAT ends for 4, and what is between nodes stays inside for 1.
  const m = P.build([home, other]), f = P.fall(m, "port/a/bond0");
  assert.deepEqual(numbers(f), [20, 3, 13, 4]);
  assert.equal([...f.cut.keys()].length, 3);
  assert.match(P.told(m, "port/a/bond0"), /^20 machines lose .*\. 3 have another way out\. 13 reach only what is on the same node\. 4 are left without network\.$/);
});
test("a network that falls is out on all the nodes, and a way that was already cut is not another one", () => {
  const m = P.build([home, other]);
  assert.deepEqual(numbers(P.fall(m, "network/lan~20")), [16, 3, 2, 11]);
  const cut = structuredClone(home);
  cut.map.pieces[3].link = false;
  assert.deepEqual(numbers(P.fall(P.build([cut, other]), "network/lan~20")), [16, 0, 5, 11]);
  // And of the card that is already without link, who has lost it: the same as if it failed now.
  assert.deepEqual(numbers(P.fall(P.build([cut, other]), "port/a/eno3")), numbers(P.fall(m, "port/a/eno3")));
  assert.equal(P.told(P.build([cut, other]), "port/a/eno3"), "3 machines have lost shop. All of them have another way out. Nobody is left without network.");
  const c = P.build([cut, other]);
  assert.deepEqual(P.leftTo(c, c.byName.get("a"), [{ on: "net:shop" }], "port/a/eno3"), { state: "warn", text: "Reaches only its node" });
});
test("a node stops its machines, and says which start elsewhere", () => {
  const m = P.build([home, other]);
  assert.equal(P.told(m, "node/b"), "8 machines that are on would stop. 2 machines are started on another node by high availability, if there is room. Its networks go on in the other nodes.");
});
test("a tunnel only parts two nodes", () => {
  const a = structuredClone(home);
  a.map.faults = [{ what: "tunnel", name: "b", networks: ["far"], text: "It does not answer through the tunnel" }];
  const m = P.build([a, other]);
  assert.equal(P.told(m, "tunnel/a/b"), "What is on a and on b does not reach each other by far. On a that is 1 card and on b 7. The rest of each network goes on.");
  assert.equal(P.path(m, "tunnel/a/b", { rows: ROWS }).columns[1].items[0].title, "far");
  assert.equal([...m.nets.values()].filter((n) => n.name === "far").length, 1, "a network on two nodes is one");
  assert.equal([...m.nets.values()].filter((n) => n.name === "inner").length, 2, "two that are only inside their nodes are two");
});
test("what is not known is not said to fall", () => {
  const m = P.build([one({ pieces: [card("eno1")], out: [], bridges: [{ name: "vmbr0", over: null }], ways: [{ on: ["bridge:vmbr0"], machines: 2, running: 2 }] }), { name: "b", state: "old" }, { name: "c", state: "away", message: "No answer" }]);
  assert.deepEqual(numbers(P.fall(m, "port/a/eno1")), [0, 0, 0, 0]);
  assert.equal(P.told(m, "node/b"), "What it has is not known.");
  assert.match(items(P.summary(m, { rows: ROWS })).find((i) => i.title === "b").lines[0], /does not say it yet/);
  assert.equal(m.faults.length, 1);
});
test("whoever sees only some machines gets a map without cards, and nothing breaks", () => {
  const m = P.build([{ name: "a", state: "ok", map: { state: "ok", ways: [{ on: ["net:lan", "nat"], machines: 1, running: 1 }], networks: [{ name: "lan" }], faults: [], more_faults: 0 } }]);
  const s = P.summary(m, { rows: ROWS, machines: [{ id: 100, node: "a", kind: "machine", name: "mine", status: "running", tags: [], problems: [], cards: [{ on: "net:lan", mac: "", ips: [] }] }] });
  assert.deepEqual(items(s).map((i) => i.title), ["a", "NAT", "lan", "mine"]);
  assert.ok(D.arrange(s, ROOM));
});
test("strange names are safe in the addresses", () => {
  const key = P.keyOf("network", "a/b?c#d%");
  assert.deepEqual(P.readKey(key), ["network", "a/b?c#d%"]);
  assert.deepEqual(P.readKey("%"), []);
});

// ---- The places ----

function sound(plan, name) {
  const all = plan.boxes;
  for (const a of all) {
    assert.ok(a.x >= 0 && a.x + a.w <= plan.width + 1 && a.y + a.h <= plan.height, `${name}: ${a.item.title} is out of the drawing`);
    for (const b of all) if (a !== b) assert.ok(a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y, `${name}: ${a.item.title} is over ${b.item.title}`);
    for (const w of a.words) assert.ok(w.y <= a.y + a.h && ROOM.measure(w.text, w.kind) <= a.w, `${name}: "${w.text}" does not fit`);
  }
  // A lane goes between columns, never behind a piece.
  for (const w of plan.wires) assert.ok(!all.some((b) => w.lane > b.x && w.lane < b.x + b.w), `${name}: a line goes behind a piece`);
}
/** The first look at each size, and at every piece that it leads to. */
function views(size, more) {
  const s = sample({ ...SIZES[size], ...more }), model = build(s);
  return { s, model, first: P.summary(model, { rows: ROWS, machines: size === "small" ? everyone(s) : null }) };
}
for (const size of Object.keys(SIZES)) test(`${size}: nothing over another, and the same twice`, () => {
  const { s, model, first } = views(size), keys = [...model.nets.keys()].slice(0, 12).concat([...model.ports.keys()].slice(0, 6), "node/" + s.nodes[0].name, `machine/${s.nodes[0].name}/100`, "machines", "kind/vlan");
  sound(D.arrange(first, ROOM), size);
  assert.deepEqual(D.arrange(views(size).first, ROOM), D.arrange(first, ROOM));
  for (const by of ["node", "tag", "network"]) for (const key of keys) {
    const scene = P.path(model, key, { rows: ROWS, machines: ask(s, model, key), by });
    assert.ok(scene && items(scene).length, `${key} shows nothing`);
    sound(D.arrange(scene, ROOM), `${size} ${key} ${by}`);
    assert.ok(new Set(items(scene).map((i) => i.key)).size === items(scene).length, `${key}: one piece twice`);
  }
});
test("the order does not depend on the order of the answers", () => {
  const s = sample(SIZES.middle), a = P.summary(build(s), { rows: ROWS });
  const b = P.summary(build({ nodes: [...s.nodes].reverse() }), { rows: ROWS });
  assert.deepEqual(items(a).map((i) => i.key), items(b).map((i) => i.key));
});
test("a small one is seen whole, and a large one is short", () => {
  const small = views("small").first;
  assert.ok(small.direct);
  assert.equal(small.columns[2].items.length, 5);
  assert.equal(small.columns[1].items.filter((i) => i.key.startsWith("network/")).length, 3);
  for (const size of ["middle", "large"]) {
    const { first } = views(size), plan = D.arrange(first, ROOM);
    assert.ok(!first.direct && items(first).length < 20 && plan.height < 700, `${size}: ${items(first).length} pieces, ${plan.height} px`);
  }
});
test("one more machine does not change its mind back and forth", () => {
  const at = (n, was) => P.fits(n, 10, was);
  assert.deepEqual([at(10, undefined), at(11, true), at(10, false), at(9, false), at(8, false), at(9, true)], [true, false, false, false, true, true]);
});
test("a narrow page has no drawing, and a list says the same", () => {
  assert.equal(D.arrange(views("small").first, { ...ROOM, width: 340 }), null);
});
test("each fault is in sight, or one press away from what holds it", () => {
  let last = 11;
  const dice = (n) => { last = (last * 48271) % 2147483647; return last % n; };
  for (const size of Object.keys(SIZES)) for (let i = 0; i < 40; i++) {
    const { nodes } = SIZES[size], plain = sample(SIZES[size]), k = dice(nodes), n = plain.nodes[k], net = n.map.networks[dice(n.map.networks.length)], what = ["card", "tunnel", "network", "machine"][nodes === 1 && i % 4 === 1 ? 0 : i % 4];
    const fault = { node: n.name, what, name: { card: ["eno1", "eno3"][dice(2)], tunnel: plain.nodes[(k + 1) % nodes].name, network: net.name }[what], id: n.machines[dice(n.machines.length)].id };
    const { s, model, first } = views(size, { fault }), text = model.faults[0].text, says = (sc) => items(sc).some((x) => x.faults.some((f) => f.text.includes(text)));
    assert.equal(model.faults.length, 1);
    assert.ok(says(first), `${size}: ${JSON.stringify(fault)} is not in sight`);
    const lead = items(first).flatMap((x) => x.faults).find((f) => f.key), key = lead?.key ?? model.faults[0].key, next = P.path(model, key, { rows: ROWS, machines: ask(s, model, key) });
    assert.ok(next && (says(next) || next.item?.faults.some((f) => f.text.includes(text))), `${size}: ${key} does not say it`);
  }
});
test("a network with 500 machines shows the ones with a fault, and counts the rest", () => {
  const s = sample({ nodes: 2, networks: 1, machines: 545, fault: { node: "node-2", what: "machine", id: 301 } }), model = build(s), key = [...model.nets.keys()].find((k) => k.startsWith("network/"));
  const scene = P.path(model, key, { rows: ROWS, machines: ask(s, model, key) }), last = scene.columns[2].items, total = model.nets.get(key).machines;
  assert.equal(last[0].key, "machine/node-2/301");
  const counted = last.slice(1).reduce((n, i) => n + Number(/^([\d,]+)/.exec(i.lines[0])[1].replace(",", "")), 1);
  assert.equal(counted, total);
  const open = P.path(model, key, { rows: ROWS, machines: ask(s, model, key), opened: new Set(["some/node/node-1"]) });
  assert.ok(open.columns[2].items.length > 150);
});
test("the filters leave only what they say", () => {
  const { model, s } = views("large"), f = P.sift(model, { vlan: "100" });
  assert.deepEqual(f.nets.map((n) => n.vlan), [100]);
  assert.equal(P.sift(model, { faulty: true }).nodes.length, 0);
  assert.equal(P.sift(model, { node: "node-3" }).nodes.length, 1);
  assert.ok(P.search(model, everyone(s).map((m) => ({ ...m, find: m.cards.flatMap((c) => c.ips) })), "office-3")[0].key.startsWith("network/office-3"));
  assert.equal(P.search(model, everyone(s).map((m) => ({ ...m, find: [] })), "100")[0].key, "machine/node-1/100");
});

// ---- How long and how much ----

for (const size of Object.keys(SIZES)) test(`${size}: fast, and the summary is small`, () => {
  const { s, model } = views(size), key = [...model.nets.keys()][0], got = ask(s, model, key), all = everyone(s), time = (fn) => { for (let i = 0; i < 5; i++) fn(); const t = performance.now(); for (let i = 0; i < 10; i++) fn(); return (performance.now() - t) / 10; };
  const first = time(() => D.arrange(P.summary(build(s), { rows: ROWS, machines: size === "small" ? all : null }), ROOM)), path = time(() => D.arrange(P.path(model, key, { rows: ROWS, machines: got }), ROOM));
  const answer = s.nodes.map((n) => JSON.stringify(n.map).length), sent = s.nodes.reduce((a, n) => a + gzipSync(JSON.stringify(n.map)).length, 0), sum = answer.reduce((a, b) => a + b, 0), people = s.nodes.reduce((a, n) => a + JSON.stringify(n.machines).length, 0);
  console.log(`${size}: ${first.toFixed(1)} ms for the summary and ${path.toFixed(1)} ms for a path, without the browser; the summary is ${(Math.max(...answer) / 1024).toFixed(1)} KiB from the largest node and ${(sum / 1024).toFixed(0)} KiB from all, ${(sent / 1024).toFixed(0)} KiB as it is sent, and the machines would be ${(people / 1024).toFixed(0)} KiB more`);
  assert.ok(first < 60 && path < 60, `${first} ${path}`);
  assert.ok(Math.max(...answer) < 40 * 1024);
});
console.log(`${done} things tried of the map${process.exitCode ? ", and some are wrong" : ", all right"}`);
