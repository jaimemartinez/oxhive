// What the page decides by itself, without a server: the line that pairs two nodes, which machines are told as stopped by themselves,
// and which ones of two nodes have the same address.
// node crates/oxhive-vm/tests/tools/decides.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const source = (file) => readFileSync(new URL(`../../ui/${file}`, import.meta.url), "utf8");
/** Some functions of a module, that need nothing else of it. */
function taken(file, from, to, names, given = {}) {
  const text = source(file), a = text.indexOf(from), b = text.indexOf(to, a);
  assert.ok(a >= 0 && b > a, `${file} has changed: ${from}`);
  return new Function(...Object.keys(given), `${text.slice(a, b).replaceAll("export ", "")}; return { ${names} };`)(...Object.values(given));
}

const { readLine } = taken("migrate.js", "export function readLine", "/** Both nodes at once", "readLine"), key = "ab12".repeat(16), pairs = key.match(/../g).join(":");
const line = (name, address, fingerprint = key) => ({ fingerprint, address, name });
assert.deepEqual(readLine(`south south.example.com:8445 ${key}`), line("south", "south.example.com:8445"));
assert.deepEqual(readLine(`  south\n[2001:db8::7]:8445 \n ${pairs} `), line("south", "[2001:db8::7]:8445"));
// Of an older version, or without its address. The key may come cut in pieces by whatever it was sent with.
assert.deepEqual(readLine(key), line("", ""));
assert.deepEqual(readLine(`south ${key}`), line("south", ""));
assert.deepEqual(readLine(`south 192.0.2.7:8445 ${key.slice(0, 40)} ${key.slice(40)}`), line("south", "192.0.2.7:8445"));
for (const not of ["", "south south.example.com:8445", `south ${key}0`, `south ${key.slice(1)}`, `south ${key.replace("a", "g")}`]) assert.equal(readLine(not), null, not);

const now = Date.now() / 1000, { fallen } = taken("machines.js", "/** Somebody said in the alerts", "/** Its automatic start", "fallen", { waiting: (v) => v.waiting });
const machine = (more = {}, alerts) => ({ id: 7, status: "stopped", ended: "It failed", ended_by: { at: now - 90 }, home: { alerts: alerts && { state: "ok", data: { alerts: [], ended: [], ...alerts } } }, ...more });
const over = (k, ended) => ({ ended: [{ key: k, ended }] });
assert.ok(fallen(machine()));
assert.ok(fallen(machine({}, {})));
for (const more of [{ status: "running" }, { ended: null, ended_by: null }, { template: true }, { suspended: {} }, { waiting: true }, { restoring: {} }, { ended_by: { at: now - 90000 } }]) assert.ok(!fallen(machine(more)), JSON.stringify(more));
// Somebody said that it is meant to be off, or silenced it.
assert.ok(!fallen(machine({}, over("vm_stopped:7", now - 30))));
assert.ok(!fallen(machine({}, { alerts: [{ key: "vm_memory:7", silenced_until: now + 60 }] })));
// That was another time, or another machine.
assert.ok(fallen(machine({}, over("vm_stopped:7", now - 900))));
assert.ok(fallen(machine({}, over("vm_stopped:70", now - 30))));

// Two machines of two nodes with the address of their number, on a bridge and running. It is told once.
const { sameAddresses } = taken("signs.js", "export function sameAddresses", "function nodeSigns", "sameAddresses", { reached: (N) => N.state === "ok" });
const holds = (name, vms, state = "ok") => { const N = { name, base: name && `/at/${name}`, state }; N.vms = vms.map((v, i) => ({ id: 100 + i, key: `${name}/${100 + i}`, href: "#", status: "running", home: N, settings: { name: `m-${name}`, networks: [{ mode: "user" }, { mode: v.mode ?? "bridge" }] }, macs: ["52:54:00:00:00:64", v.mac ?? "52:54:00:10:00:64"], ...v })); return N; };
const told = (...all) => all.map((N) => sameAddresses(N, all).map((s) => s.title));
assert.deepEqual(told(holds("", [{}]), holds("south", [{}])), [[], ["m-south and m-, of , have the same hardware address"]]);
for (const more of [{ mode: "user" }, { mode: "named" }, { mac: "56:6f:00:00:00:01" }, { status: "stopped" }, { migration: {} }, { macs: undefined }]) assert.deepEqual(told(holds("", [{}]), holds("south", [more])), [[], []], JSON.stringify(more));
assert.deepEqual(told(holds("", [{}], "lost"), holds("south", [{}])), [[], []]);

// Two readings of a slow node, and the first one ends last: what is drawn is how the machine is now, and not how it was.
let ends = [], items = null;
const { snapshotsPanel } = taken("snapshots.js", "/** The panel in the page of a machine", "export const generalSnapshots", "snapshotsPanel", {
  SHOWN: 6, api: (path) => (path.endsWith("/snapshots") ? new Promise((r) => { ends.push(() => r([{ name: "before", created: 1 }])); }) : Promise.resolve(null)),
  can: () => true, reached: () => true, h: () => ({}), btn: () => ({}), redraw: () => {}, date: String, nameOf: (x) => x.name, snapshotText: () => "", menuButton: (f) => { items = f; },
});
globalThis.document = { activeElement: null };
const shots = snapshotsPanel({ base: "" }, 7), was = { settings: { name: "web" }, disks: [{}] };
shots.el.contains = () => false;
const first = shots.update({ ...was, status: "running" }, "running"), second = shots.update({ ...was, status: "stopped" }, "stopped");
ends[1](); await second;
ends[0](); await first;
assert.equal(items().find((i) => i.label === "Restore…").why, false);

// The mark of the system: that of each one of the list, and of a machine what was chosen, then what it says, also when it is off.
const kept = {}, marks = taken("marks.js", "const LETTERS", "export const markName", "calledSo, insideOf, MARKS, LETTERS", { saved: (k, i) => kept[k] ?? i, save: (k, v) => { kept[k] = v; } });
for (const { id } of JSON.parse(readFileSync(new URL("../../src/systems.json", import.meta.url), "utf8"))) assert.ok(id === "other" ? !marks.calledSo(id) : marks.MARKS[marks.calledSo(id)], id);
for (const m of Object.values(marks.MARKS)) assert.ok(m.name && (m.fill || m.line || marks.LETTERS[m.letter]), m.name);
for (const [name, mark] of [["Debian GNU/Linux 13 (trixie)", "debian"], ["Microsoft Windows Server 2025 Standard", "windows"], ["Red Hat Enterprise Linux 10", "redhat"], ["Arch Linux", "arch"], ["virtio-win-0.1.285.iso", undefined], ["darwin.iso", undefined], ["Win11_25H2.iso", "windows"], [null, undefined]]) assert.equal(marks.calledSo(name), mark, String(name));
const inside = (identity, settings, os) => marks.insideOf({ identity, settings, agent: os && { os } });
assert.equal(inside("a", { os: "windows-11" }, "Ubuntu 26.04"), "windows");
assert.equal(inside("a", { os: "linux" }, "Ubuntu 26.04"), "ubuntu");
assert.equal(inside("a", { os: "linux" }), "ubuntu", "it is off, and it is still the same one");
assert.deepEqual([inside("b", { os: "linux" }), inside("b", { system: "windows", iso: "debian-13.iso" }), inside("b", { iso: "debian-13.iso" }), inside("b", {})], ["linux", "windows", "debian", null]);

console.log("what the page decides by itself is right");
