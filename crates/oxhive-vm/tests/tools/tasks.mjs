// What the page says of the tasks: what each one is about, how far it is, how fast it goes and what is left, what waits, how it is stopped,
// and how one that failed is asked for again. With one node and with two, and with a node of before, which says less of them.
// node --experimental-vm-modules crates/oxhive-vm/tests/tools/tasks.mjs [FOLDER]
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { openPage } from "./pretend.mjs";

const root = resolve(process.argv[2] ?? fileURLToPath(new URL("../../ui", import.meta.url)));
const GIB = 2 ** 30, NOW = Math.floor(Date.now() / 1000), faults = [];
let tried = 0;
const must = (what, yes) => { tried++; if (!yes) faults.push(what); };
const has = (what, text, ...words) => { for (const w of words) must(`${what} does not say “${w}”, but: ${text.slice(0, 400)}`, text.includes(w)); };
const lacks = (what, text, ...words) => { for (const w of words) must(`${what} says “${w}”`, !text.includes(w)); };

const node = (hostname) => ({ arm: null, audit_failing: false, bridge_supported: true, confinement: "available", cores: 4, cpu_percent: 3, hostname, memory_total: 8e9, memory_used: 1e9, nfs: null, os: "Linux", security: {}, uefi_supported: true, uptime: 60, version: "0.1.0" });
const machine = (id, name, more) => ({ id, identity: `m${id}`, status: "running", agent: null, arriving: null, backup: null, changes: [], clone: null, confinement: { landlock: 7, level: "full", missing: [] }, cpu_percent: 1, disk_move: null, disks: [], ended: null, export: null, folder_trouble: [], guest: null, lost: null, macs: [], memory_used: GIB, migration: null, numbers: [], problem: null, protected: false, restoring: null, serials: [], share: null, started: NOW - 9000, suspended: null, template: false, waiting: false,
  settings: { boot: "disk", cores: 1, firmware: "bios", iso: null, memory_mib: 1024, name, networks: [], tags: [] }, ...more });
const task = (id, action, more) => ({ id, action, vm: null, user: "ana", started: NOW - 100, ended: null, state: "running", message: null, ...more });
const ended = (id, action, state, message, more) => task(id, action, { state, message, started: NOW - 900, ended: NOW - 800, ...more });
const copy = "1700000000-00112233aabbccdd";

/** Opens the page where `tasks()` gives what goes on, with the time that is said. */
async function open({ hash = "#/tasks", tasks, far = null, vms = [machine(100, "web")], role = "administrator" }) {
  const wrong = [], sent = [], time = { now: Date.now() };
  const me = { user: "ana", access: { role, vms: null }, rights: [{ group: null, on: { kind: "all" }, role, permissions: [] }], rules: false };
  const fetch = async (url, o = {}) => {
    const path = url.replace(/^\/api/, "").split("?")[0], method = o.method ?? "GET", one = /^(\/at\/f2)?\/tasks\/(\d+)$/.exec(path);
    if (method !== "GET") sent.push(`${method} ${path}`);
    const answers = { "/me": me, "/node": node("node-1"), "/vms": vms, "/tasks": tasks(), "/containers": { state: "absent" }, "/modules": { state: "absent" }, "/alerts": { state: "absent" }, "/cluster": { state: "absent" },
      "/fleet": { nodes: far ? [{ fingerprint: "f2", name: "node-2", managed: true, state: "ok", message: null, role: "administrator", age: 0, node: node("node-2"), vms: far.vms, tasks: far.tasks.map(({ cancel, place, ...t }) => t) }] : [] },
      "/nodes": { fingerprint: "a", listen: null, listening: { arrived: null, firewalls: [], fixed: false, port: null, problem: null }, moves: [], nodes: far ? [{ fingerprint: "f2", name: "node-2", address: "192.0.2.2:8700", manage: "administrator" }] : [] } };
    const body = method !== "GET" ? {} : one ? (one[1] ? far.tasks : tasks()).find((t) => t.id === Number(one[2])) : answers[path];
    return { ok: Boolean(body), status: body ? 200 : 404, headers: new Headers({ "content-type": "application/json" }), text: async () => JSON.stringify(body ?? { error: "It is not there" }) };
  };
  const page = await openPage(root, { fetch, wrong, hash, clock: () => time.now });
  const main = () => page.app.querySelector("main"), text = () => main()?.textContent ?? "";
  const next = async (ms = 0) => { time.now += ms; await page.again(60); };
  for (let i = 0; i < 200 && (!main() || main().classList.contains("loading")); i++) await new Promise((r) => setTimeout(r, 10));
  await next(); await next();
  const button = (words, from = main()) => [...from.querySelectorAll("button")].find((b) => (b.getAttribute("aria-label") || b.textContent) === words);
  return { ...page, main, text, next, button, sent, wrong, now: () => main().querySelector(".under-way")?.textContent ?? "", menu: () => [...page.app.querySelectorAll("nav a")].find((a) => a.dataset.path === "/tasks"), async press(b) { b.click(); await new Promise((r) => setTimeout(r, 30)); } };
}
const close = (p, what) => { p.stop(); if (p.wrong.length) faults.push(`${what}: ${p.wrong.join("; ")}`); };

// ---- What goes on ----
{
  let done = 10 * GIB, more = {};
  const bring = () => task(9, "bring a machine", { about: "shop", place: "From old, 192.0.2.9", progress: { done, total: 40 * GIB, doing: "Disk 1 of 2", waiting: false, stopping: false }, cancel: "POST /origins/old/coming/shop/cancel", ...more });
  const p = await open({ tasks: () => [bring(), task(8, "back up", { vm: 100, about: "web", user: "oxhive", progress: { done: 0, total: 0, doing: "Waiting for another copy to end", waiting: true, stopping: false } }),
    ended(7, "download image debian.iso", "ok", null, { place: "From images.example" }), ended(6, "start", "error", "Not enough memory: the machine has 1 GiB and there are 0 available", { vm: 100 }), ended(5, "delete", "ok", null, { vm: 300, about: "gone" }),
    ended(4, "export", "error", "Export cancelled", { vm: 100 }), ended(3, `delete backup 100-${copy}`, "ok", null, { about: "web" })] });
  has("what goes on", p.now(), "Bring shop", "From old, 192.0.2.9", "Disk 1 of 2", "25%", "10 of 40 GiB", "ana, since", "Back up web", "Waiting for another copy to end", "by itself");
  lacks("what has just been seen", p.now(), "/s", "left");
  must("the one that waits is not below", p.now().indexOf("Bring shop") < p.now().indexOf("Back up web"));
  must("the menu does not say how many go on", p.menu()?.textContent === "Tasks2, 2 going on");
  must("the title is not Tasks", p.main().querySelector("h1").textContent === "Tasks");
  const list = p.main().querySelector("table").textContent;
  has("what ended", list, "Download image debian.iso", "From images.example", "gone, deleted", "Cancelled", "Delete backup of ");
  lacks("what ended", list, copy, "Bring");
  // 100 MiB each second.
  for (let i = 0; i < 8; i++) { done += 250 * 2 ** 20; await p.next(2500); }
  has("after 20 seconds", p.now(), "100 MiB/s", "about 5 minutes left");
  done = GIB; await p.next(2500);
  lacks("another disk, that begins from nothing,", p.now(), "/s", "left");
  must("another may not cancel what has no way to be cancelled", !p.button("Cancel: Back up web"));
  await p.press(p.button("Cancel: Bring shop"));
  must(`Cancel asked for ${p.sent}`, p.sent.join() === "POST /origins/old/coming/shop/cancel");
  more = { progress: { done, total: 40 * GIB, doing: null, waiting: false, stopping: true } }; await p.next(2500);
  has("one that is being cancelled", p.now(), "It is being cancelled");
  must("it can be cancelled twice", !p.button("Cancel: Bring shop"));
  await p.press(p.button("Failed"));
  const only = p.main().querySelector("table").textContent;
  has("only what failed", only, "Not enough memory");
  lacks("only what failed", only, "Export cancelled", "debian.iso");
  close(p, "what goes on");
}

// ---- Nothing goes on, and the address of before ----
{
  const p = await open({ hash: "#/activity", tasks: () => [] });
  has("without anything", p.now(), "Nothing is going on");
  must("the address of before does not open it", p.main().querySelector("h1").textContent === "Tasks");
  must("the menu says something when nothing goes on", p.menu()?.textContent === "Tasks" && p.menu().getAttribute("aria-current") === "page");
  close(p, "nothing");
}

// ---- One by itself ----
{
  const failed = ended(6, "start", "error", "Not enough memory: the machine has 1 GiB and there are 0 available", { vm: 100, about: "web" });
  const p = await open({ hash: "#/tasks/6", tasks: () => [failed], vms: [machine(100, "web", { status: "stopped", started: null })] });
  has("the one that failed", p.text(), "Start web", "Failed", "Not enough memory", "Shut down another machine", "Took");
  must("it does not lead to its machine", [...p.main().querySelectorAll("a")].some((a) => a.getAttribute("href") === "#/vm/100"));
  await p.press(p.button("Try again"));
  must(`Try again asked for ${p.sent}`, p.sent.length === 1 && /^POST \/vms\/100\/.*start/.test(p.sent[0]));
  close(p, "the one that failed");

  const made = await open({ hash: "#/tasks/7", tasks: () => [ended(7, "bring a machine", "ok", null, { about: "web", place: "From old, 192.0.2.9", made: { id: 100, machine: "m100" } })] });
  has("the one that made a machine", made.text(), "Bring web", "Done", "It made", "From old, 192.0.2.9");
  must("it does not lead to the machine that it made", [...made.main().querySelectorAll("a")].some((a) => a.getAttribute("href") === "#/vm/100"));
  close(made, "the one that made a machine");

  const none = await open({ hash: "#/tasks/77", tasks: () => [] });
  has("one that is not there", none.text(), "It is not here any more");
  none.stop();
}

// ---- Two nodes, and one of before ----
{
  const theirs = [task(9, "bring a machine", { about: "far", place: "From old, 192.0.2.9", progress: { done: GIB, total: 4 * GIB, doing: null, waiting: false, stopping: false }, cancel: "POST /origins/old/coming/far/cancel" }), task(8, "back up", { vm: 100 })];
  const p = await open({ tasks: () => [task(9, "import nginx")], far: { vms: [machine(100, "other", { backup: { done: GIB, total: 2 * GIB } })], tasks: theirs } });
  has("two nodes", p.now(), "Bring far", "node-2, ana", "node-1, ana", "Import nginx", "Back up other", "50%");
  await p.next(9000); await p.next(100);
  has("what the other node says to whoever asks", p.now(), "From old, 192.0.2.9");
  await p.press(p.button("Cancel: Bring far"));
  await p.press(p.button("Cancel: Back up other"));
  must(`in the other node it asked for ${p.sent}`, p.sent.join() === "POST /at/f2/origins/old/coming/far/cancel,POST /at/f2/vms/100/backups/cancel");
  must("it does not lead to the task of the other node", [...p.main().querySelectorAll("a")].some((a) => a.getAttribute("href") === "#/node/node-2/tasks/9"));
  close(p, "two nodes");
  for (const cancel of ["DELETE /../../vms/100", "POST /../../vms/100/power/cancel", "POST /%2e%2E/%2e./vms/cancel", "DELETE /vms/100", "GET /tasks/cancel"]) {
    const odd = await open({ hash: "#/node/node-2/tasks/9", tasks: () => [], far: { vms: [], tasks: [{ ...theirs[0], cancel }] } });
    must(`what another node says is sent: ${cancel}`, odd.text().includes("Bring far") && !odd.button("Cancel: Bring far"));
    close(odd, "a node that says anything");
  }
  const one = await open({ hash: "#/node/node-2/tasks/9", tasks: () => [task(9, "import nginx")], far: { vms: [], tasks: theirs } });
  has("the task of the other node", one.text(), "Bring far", "node-2", "From old, 192.0.2.9", "25%");
  close(one, "the task of the other node");
}
for (const f of faults) console.error(f);
console.log(`${tried} things of the tasks, ${faults.length} wrong`);
process.exitCode = faults.length ? 1 : 0;
process.exit();
