// A connection with another platform is still there after going to another page and coming back, until somebody disconnects or the node has
// closed it, and it is asked for one at a time and at most every two seconds, also while something arrives.
// node --experimental-vm-modules crates/oxhive-vm/tests/tools/origins.mjs [FOLDER]
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { openPage } from "./pretend.mjs";

const root = resolve(process.argv[2] ?? fileURLToPath(new URL("../../ui", import.meta.url)));
const there = { id: "abc", kind: "vsphere", host: "esxi.example.com", name: "VMware ESXi", more: [], machines: [{ key: "1", name: "web", place: null, running: false, cores: 2, memory_mib: 1024, why_not: null, note: null, arriving: { done: 1, total: 9, arrived: false, waiting: false } }] };
const answers = { "/me": { user: "ana", second_factor: false, access: { role: "administrator", vms: [] }, rights: [{ group: null, on: { kind: "all" }, role: "administrator", permissions: [] }], rules: false },
  "/vms": [], "/tasks": [], "/fleet": { nodes: [] }, "/modules": { state: "absent" }, "/alerts": { state: "absent" }, "/cluster": { state: "absent" }, "/storage": [], "/isos": [], "/imports": [], "/templates": [], "/networks": { state: "absent", skipped: true }, "/containers": { state: "absent" }, "/backups": { items: [], unreadable: [], policy: {} },
  "/node": { arm: null, audit_failing: false, bridge_supported: true, confinement: "available", cores: 4, cpu_percent: 3, hostname: "node-1", memory_total: 8e9, memory_used: 1e9, nfs: null, os: "Debian 13", security: {}, uefi_supported: true, uptime: 60, version: "0.1.0" },
  "/nodes": { fingerprint: "a", listen: null, listening: { arrived: null, firewalls: [], fixed: false, port: null, problem: null }, moves: [], nodes: [] } };

/** What the node says of the connection, how long it takes, and what was asked for. The time of the page goes as `skip` says. */
let state = 200, slow = 0, now = 0, most = 0, times = [], gone = 0, skip = 0;
const fetch = async (url, o = {}) => {
  const path = url.replace(/^\/api/, "").split("?")[0], method = o.method ?? "GET", said = (status, body) => ({ ok: status < 400, status, headers: new Headers({ "content-type": "application/json" }), text: async () => JSON.stringify(body) });
  if (path === "/origins") return said(200, there);
  if (path !== "/origins/abc") return answers[path] ? said(200, answers[path]) : said(404, { error: "It is not here" });
  if (method === "DELETE") { if (state === 200) gone++; return state === 200 ? said(204, null) : said(state, { error: "A machine is arriving from there" }); }
  times.push(Date.now() + skip);
  most = Math.max(most, ++now);
  await sleep(slow);
  now--;
  return state === 200 ? said(200, there) : said(state, { error: state === 404 ? "That connection has ended" : "It does not answer" });
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms)), wrong = [], bad = [];
const { app, body, go, again, stop } = await openPage(root, { fetch, wrong, hash: "#/imports", clock: () => Date.now() + skip });
const check = (ok, what) => { if (!ok) bad.push(what); }, says = (t) => app.textContent.includes(t);
const until = async (f) => { for (let i = 0; i < 300; i++) { if (f()) return true; await sleep(10); } return false; };
const press = async (what) => {
  let b;
  const front = () => [...body.querySelectorAll("dialog")].at(-1) ?? app;
  await until(() => (b = [...front().querySelectorAll("button"), ...app.querySelectorAll("button")].find((x) => !x.closest("[hidden]") && x.textContent === what)));
  if (!b) return check(false, `there is no “${what}”`);
  if (b.closest("form") && b.attrs.type !== "button") b.closest("form").dispatchEvent(new Event("submit", { cancelable: true })); else b.click();
};
const visit = async (hash) => { go(hash); await sleep(80); };
const connected = () => says("VMware ESXi on esxi.example.com") && [...app.querySelectorAll("button")].some((b) => b.textContent === "Disconnect" && !b.closest("[hidden]"));

await press("From another platform…");
await press("Connect");
check(await until(connected), "it does not connect");
await visit("#/");
check(!connected(), "the other page is not another one");
await visit("#/imports");
check(connected(), "after coming back the connection is not there");

// Many ask at once, and the node is slow.
[slow, times, most] = [60, [], 0];
for (let i = 0; i < 30; i++) { skip += 200; await again(20); }
check(times.length >= 2, "it is not asked again while something arrives");
check(most === 1, `${most} were asked for at the same time`);
check(times.every((t, i) => !i || t - times[i - 1] >= 1990), `it is asked too often: ${times.map((t, i) => (i ? t - times[i - 1] : 0)).join(", ")}`);
slow = 0;

// In use, or without an answer from there: it is not forgotten.
state = 409;
await press("Disconnect");
await sleep(50);
check(connected(), "it is forgotten although the node did not close it");
skip += 3000;
await again();
check(connected() && says("It does not answer"), "it does not say that what is seen is old");
state = 200;
skip += 3000;
await again();
check(connected() && !says("It does not answer"), "it goes on saying so");
await press("Disconnect");
check(await until(() => !connected()) && gone === 1, "it does not disconnect");
await visit("#/");
await visit("#/imports");
check(!connected(), "it comes back after disconnecting");

// The node has closed it by itself.
await press("From another platform…");
await press("Connect");
check(await until(connected), "it does not connect again");
state = 404;
skip += 3000;
await again();
check(!connected(), "one that the node has closed is still there");
stop();
const odd = wrong.filter((w) => !/That connection has ended/.test(w));
if (odd.length) bad.push(...odd.slice(0, 3));
bad.forEach((b) => console.error(b));
console.log(`The connection with another platform: ${bad.length} wrong`);
process.exit(bad.length ? 1 : 0);
