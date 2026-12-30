// Saving the settings of a machine while somebody else changes them: what the page sends, what it asks and what it keeps.
// The real together.js against a node that answers what it is told to.
// node --experimental-vm-modules crates/oxhive-vm/tests/tools/together.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { SourceTextModule, SyntheticModule, createContext } from "node:vm";

const world = createContext({ structuredClone, document: { querySelector: () => open } });
let open = null;
const text = (x) => (Array.isArray(x) ? x.map(text).join(" ") : x && typeof x === "object" ? text(x.inside) : x === false || x == null ? "" : String(x));
let answers = [], sent = [], told = [], dialogs = [], choose = null;
const lib = {
  date: (s) => `at ${s}`, mib: (n) => `${n} MiB`, plural: (n, one) => `${n} ${one}${n === 1 ? "" : "s"}`, h: (tag, attrs, ...inside) => ({ tag, attrs, inside }),
  tell: (t) => told.push(t),
  run: async (path, { method, body }) => {
    sent.push({ path, method, body: structuredClone(body) });
    const a = answers.shift();
    if (a?.error) throw Object.assign(new Error(a.error), a.clashes ? { status: 409, data: a } : {});
    return a;
  },
  api: (...a) => lib.run(...a),
  openDialog: (title, content, submit, onsubmit, { onclose }) => {
    dialogs.push(`${title}: ${text(content)}`);
    const sides = choose.shift();
    queueMicrotask(async () => { if (sides) await onsubmit(new Map(sides.map((s, i) => [`side-${i}`, s]))); onclose(); });
  },
};
const page = new SourceTextModule(readFileSync(new URL("../../ui/together.js", import.meta.url), "utf8"), { context: world });
await page.link(() => new SyntheticModule(Object.keys(lib), function () { for (const [k, v] of Object.entries(lib)) this.setExport(k, v); }, { context: world }));
await page.evaluate();
const { inFront, saveContainer, saveRule, saveSettings, saveTags, saveFolders, unlessChanged, withSeen } = page.namespace;
// What comes out of the other context is of other classes.
const same = (a, b, why) => assert.deepEqual(JSON.parse(JSON.stringify(a)), b, why);

const base = { name: "web", cores: 1, memory_mib: 1024, networks: [{ slot: 0, mode: "user" }], tags: ["a"], note: "", resources: { importance: "normal" } };
const vm = (more) => ({ url: "/vms/100", status: "stopped", settings: base, next: null, revision: "1", ...more });
let done = 0;
async function check(name, { say, sides = [] }, work) {
  answers = say; sent = []; told = []; dialogs = []; choose = sides;
  try { await work(); assert.equal(answers.length, 0, "it did not ask as many times as it should"); done++; } catch (e) { console.error(`${name}: ${e.stack}`); process.exitCode = 1; }
}

await check("nobody else", { say: [{ task: 1 }] }, async () => {
  await saveSettings(vm(), { ...base, note: "x" });
  same(sent, [{ path: "/vms/100", method: "PUT", body: { ...base, note: "x", seen: base } }]);
  assert.deepEqual([told, dialogs], [[], []]);
});

await check("a node that knows nothing of it", { say: [{ task: 1 }] }, async () => {
  await saveSettings(vm({ revision: undefined }), { ...base, note: "x" }, { at: "now", query: "machine=z" });
  same(sent, [{ path: "/vms/100?at=now&machine=z", method: "PUT", body: { ...base, note: "x" } }]);
});

await check("what waits for its next start", { say: [] }, async () => {
  const on = vm({ status: "running", next: { ...base, cores: 4, note: "old" }, settings: { ...base, note: "new" } });
  same([inFront(on, true).cores, inFront(on, true).note, inFront(on, false).cores], [4, "new", 1]);
  assert.equal(inFront({ ...on, status: "stopped" }, true).cores, 1);
  assert.equal(withSeen(on, {}, true).seen.cores, 4);
});

const theirs = [{ field: "memory_mib", now: 2048, by: "eva", at: 5, yours: false }, { field: "tags", of: "b", now: "b" }];
await check("somebody else changed other things", { say: [{ task: 1, theirs }] }, async () => {
  await saveSettings(vm(), { ...base, note: "x" });
  assert.equal(told.length, 1);
  assert.match(told[0], /Memory: 2048 MiB \(eva, at 5\).*Tag b: added \(somebody else\)/);
});
await check("the same, of several machines at once", { say: [{ task: 1, theirs }] }, async () => {
  await saveSettings(vm(), { ...base, tags: ["a", "c"] }, { quiet: true });
  assert.deepEqual(told, []);
});

const now = { ...base, cores: 4, memory_mib: 2048, resources: { importance: "normal", cpu_limit: 100 }, networks: [{ slot: 0, mode: "bridge", bridge: "br0" }] };
const clash = { error: "Nothing was saved, because somebody else changed the same in the meantime: processor", now, joined: { ...now, note: "x" }, theirs: [theirs[0]], clashes: [
  { field: "cores", seen: 1, theirs: 4, mine: 2, by: "eva", at: 7, yours: false },
  { field: "cpu_limit", seen: null, theirs: 100, mine: 50 },
  { field: "networks", of: 0, seen: base.networks[0], theirs: now.networks[0], mine: null },
] };
await check("both changed the same", { say: [clash, { task: 1 }], sides: [["mine", "mine", "mine"]] }, async () => {
  await saveSettings(vm(), { ...base, cores: 2, note: "x", networks: [] }, { at: "now" });
  assert.match(dialogs[0], /Processor It was: 1 core .*Keep theirs 4 cores \(eva, at 7\).*Put mine 2 cores.*Network card 1.*Bridge br0.*Taken away.*Memory: 2048 MiB/s);
  same(sent[1], { path: "/vms/100?at=now", method: "PUT", body: { ...now, note: "x", cores: 2, networks: [], resources: { importance: "normal", cpu_limit: 50 }, seen: now } });
  assert.match(told[0], /Memory: 2048 MiB/);
});
await check("theirs stays", { say: [clash, { task: 1 }], sides: [["theirs", "theirs", "theirs"]] }, async () => {
  await saveSettings(vm(), { ...base, cores: 2, note: "x" });
  same(sent[1].body, { ...now, note: "x", seen: now });
});
await check("a card that they took away", { say: [{ ...clash, joined: { ...now, networks: [] }, clashes: [{ field: "networks", of: 0, seen: base.networks[0], theirs: null, mine: now.networks[0] }] }, { task: 1 }], sides: [["mine"]] }, async () => {
  await saveSettings(vm(), { ...base });
  same(sent[1].body.networks, now.networks);
});
const chosen = { ...base.networks[0], hardware_address: "00:50:56:12:34:56" }, was = { ...base.networks[0], mac: { of: 0, address: "" } };
await check("both chose the hardware address of a card", { say: [{ ...clash, joined: now, clashes: [{ field: "networks", of: 0, seen: was, theirs: { ...was, mac: { of: 100, address: "00:50:56:aa:aa:aa" } }, mine: chosen }] }, { task: 1 }], sides: [["mine"]] }, async () => {
  await saveSettings(vm(), { ...base, networks: [chosen] });
  assert.match(dialogs[0], /It was: .*hardware address given by Oxhive.*Keep theirs.*hardware address 00:50:56:aa:aa:aa.*Put mine.*hardware address 00:50:56:12:34:56/s);
  same(sent[1].body.networks, [chosen]);
});
await check("left for later", { say: [clash], sides: [null] }, async () => {
  await assert.rejects(saveSettings(vm(), { ...base, cores: 2 }), (e) => /What you wrote is still here/.test(e.message));
});
await check("it changes while it is saved", { say: [{ error: clash.error }, clash, { task: 1 }], sides: [["mine", "theirs", "theirs"]] }, async () => {
  await saveSettings(vm(), { ...base, cores: 2 });
  same([sent.length, sent[1].body.seen, sent[2].body.cores], [3, base, 2]);
});
await check("any other error", { say: [{ error: "There is no such disc" }] }, async () => {
  await assert.rejects(saveSettings(vm(), base), (e) => e.message === "There is no such disc");
});
await check("folders", { say: [{ error: clash.error, clashes: [{ field: "folders", of: "a", seen: { name: "a", write: false }, theirs: null, mine: { name: "a", write: true } }], theirs: [], now: [{ name: "b", write: false }], joined: [{ name: "b", write: false }] }, { task: 1 }], sides: [["mine"]] }, async () => {
  await saveFolders(vm(), [{ name: "a", write: true }], [{ name: "a", write: false }]);
  assert.match(dialogs[0], /Folder a.*Not shared.*it can write/s);
  same(sent.map((s) => s.body), [{ folders: [{ name: "a", write: true }], seen: [{ name: "a", write: false }] }, { folders: [{ name: "b", write: false }, { name: "a", write: true }], seen: [{ name: "b", write: false }] }]);
});
const box = { name: "web", cpu: 100, memory_mib: 64, disk_gib: 1, tasks: 100, command: [], env: [{ name: "KEY", value: null, secret: true }], mounts: [], networks: [{ mode: "nat", ports: [] }], autostart: null, restart: false };
await check("a container", { say: [{ error: "Nothing was saved", now: { ...box, cpu: 200 }, joined: { ...box, cpu: 200, env: [{ name: "MODE", value: "a", secret: false }] }, theirs: [], clashes: [
  { field: "cpu", seen: 100, theirs: 200, mine: 300 }, { field: "env", of: "MODE", seen: null, theirs: { name: "MODE", value: "a", secret: false }, mine: { name: "MODE", value: "b", secret: false } },
  { field: "networks", of: "NAT", seen: box.networks[0], theirs: null, mine: { mode: "nat", ports: [{ host: 80, guest: 8080 }] } },
] }, { task: 1 }], sides: [["theirs", "mine", "mine"]] }, async () => {
  await saveContainer("/containers/1", { settings: box, revision: "1" }, { ...box, cpu: 300 });
  assert.match(dialogs[0], /Processor.*2 cores.*3 cores.*Variable MODE It was: not there.*Card with NAT.*Taken away.*NAT, ports 80:8080/s);
  same([sent[0].body.seen, sent[1].body.cpu, sent[1].body.env, sent[1].body.networks], [box, 200, [{ name: "MODE", value: "b", secret: false }], [{ mode: "nat", ports: [] }]].map((x, i) => (i === 3 ? [{ mode: "nat", ports: [{ host: 80, guest: 8080 }] }] : x)));
});
await check("tags of a container", { say: [null, null] }, async () => {
  await saveTags("/containers/1", ["a"], ["b"], false); await saveTags("/containers/1", ["a"], ["b"], true);
  same(sent.map((s) => s.body), [{ tags: ["a"], seen: ["b"] }, { tags: ["a"] }]);
});
const when = { kind: "every", act: "stop", days: [1, 2], at: "20:00" }, rule = { id: "x", name: "Office", revision: "1", on: { machines: [{ id: 100, name: "web", here: true }] }, when, zone: "UTC", cut_minutes: null, then: { what: "start", machine: { id: 100, name: "web" }, destination: null, reason: false } };
await check("a rule", { say: [{ error: "Nothing was saved", now: { name: "Office" }, joined: { name: "Office", when: { ...when, days: [5] } }, theirs: [{ field: "on", of: 101, now: 101 }], clashes: [{ field: "when", seen: when, theirs: { ...when, days: [5] }, mine: { ...when, act: "restart" } }] }, null], sides: [["mine"]] }, async () => {
  await saveRule("/actions/x", rule, { name: "Office" }, [{ id: 100, settings: { name: "web" } }]);
  same(sent[0].body.seen, { name: "Office", on: { machines: [100] }, when, zone: "UTC", cut_minutes: null, then: { what: "start", machine: 100, destination: null, reason: false } });
  assert.match(dialogs[0], /Shut down at 20:00, Friday.*Restart at 20:00, Monday, Tuesday.*Machine 101: added/s);
  same(sent[1].body, { name: "Office", when: { ...when, act: "restart" }, seen: { name: "Office" } });
});
const late = { error: "Somebody changed this in the meantime: look at it again" };
await check("a rule that is replaced whole", { say: [late, { task: 2 }] }, async () => {
  open = {};
  const keep = unlessChanged("1", async () => "2"), go = () => keep((q) => lib.run(`/snapshot-rule${q}`, { method: "PUT", body: { rule: null } }));
  await assert.rejects(go, /Somebody changed it.*Nothing was saved.*What you wrote is still here/);
  await go();
  same(sent.map((s) => s.path), ["/snapshot-rule?revision=1", "/snapshot-rule?revision=2"]);
  open = null;
});
await check("whole, without a window, in a node that does not look, and another failure", { say: [late, { task: 1 }, { error: "No room" }] }, async () => {
  const put = (seen) => unlessChanged(seen, () => assert.fail("it looks again"))((q) => lib.run(`/x${q}`, { method: "PUT", body: {} }));
  await assert.rejects(() => unlessChanged("1", () => "2")((q) => lib.run(`/x${q}`, { method: "PUT", body: {} })), (e) => !e.message.includes("What you wrote"));
  await put(undefined);
  await assert.rejects(() => put("1"), /No room/);
  same(sent.map((s) => s.path), ["/x?revision=1", "/x", "/x?revision=1"]);
});
console.log(`${done} ways to save together, ${process.exitCode ? "some" : 0} wrong`);
