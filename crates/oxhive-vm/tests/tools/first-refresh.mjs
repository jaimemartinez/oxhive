// Does the page open for whoever has a role of one's own with only one permission? It opens the console with each one,
// against a pretended server that refuses exactly what the real one would, read from its source. Nothing may stay blank,
// and nothing that will be refused may be asked for: each refusal is written in the audit log.
// Then it gives and takes permissions while the page is open: it has to notice without anybody loading it again.
// It also refuses each part to somebody who may see it, as another version of the server could: only that part goes.
// node --experimental-vm-modules crates/oxhive-vm/tests/tools/first-refresh.mjs [FOLDER]
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { openPage } from "./pretend.mjs";

const here = (p) => fileURLToPath(new URL(p, import.meta.url));
const root = resolve(process.argv[2] ?? here("../../ui"));

// ---- What each permission opens ----

const access = readFileSync(here("../../src/access.rs"), "utf8"), users = readFileSync(here("../../src/users_api.rs"), "utf8");
const catalogue = access.slice(access.indexOf("pub const CATALOGUE"), access.indexOf("impl Permission {"));
const kebab = (s) => s.replace(/(?!^)[A-Z]/g, (c) => `-${c}`).toLowerCase();
const permissions = catalogue.split("About { permission: ").slice(1).map((a) => ({
  id: kebab(/^\w+/.exec(a)[0]), of: /of: Of::(\w+)/.exec(a)[1], text: /text: "([^"]*)"/.exec(a)[1], gets: [...a.matchAll(/\("GET", "([^"]+)"\)/g)].map((m) => m[1]),
}));
/** What a role ends up with when only this one is chosen: `set_role` adds what has to be seen. */
const role = (p) => permissions.filter((x) => x === p || (x.id === "node-view" && p.of === "Node" && p.id !== "vm-create") || (x.id === "vm-view" && !["network-use", "storage-use"].includes(p.id)));
const needs = new Map([...users.matchAll(/\("GET", "([^"]+)", ([^\n]+)\),\n/g)].map((m) => [m[1], m[2].replace("Need::", "")]));
if (permissions.length < 30 || !needs.has("/fleet")) throw new Error("the permissions of the server could not be read");
const RANK = ["viewer", "operator", "administrator"];

// ---- The server ----

const vm = { agent: null, arriving: null, backup: null, changes: [], clone: null, confinement: null, cpu_percent: 0, disk_move: null, disks: [], ended: null, folder_trouble: [], guest: null, id: 100, identity: "a", macs: [], memory_used: 0, migration: null, next: null, numbers: [], detached: [], problem: null, restored: null, restoring: null, settings: { boot: "disk", cores: 1, firmware: "bios", iso: null, memory_mib: 64, name: "web", networks: [], secure_boot: false, tpm: false }, share: null, started: null, status: "stopped", template: false };
const ANSWERS = {
  "/node": { arm: null, audit_failing: false, bridge_supported: true, confinement: "available", cores: 4, cpu_percent: 3, hostname: "pc", memory_total: 8e9, memory_used: 1e9, nfs: null, os: "Linux", security: {}, uefi_supported: true, uptime: 60, version: "0.1.0" },
  "/vms": [vm], "/tasks": [], "/containers": { state: "absent" }, "/cluster": { state: "absent" }, "/modules": { state: "absent" }, "/alerts": { state: "absent" }, "/fleet": { nodes: [] },
  "/nodes": { fingerprint: "a", listen: null, listening: { arrived: null, firewalls: [], fixed: false, port: null, problem: null }, moves: [], nodes: [] },
  "/storage": [{ disks: 0, free: 5e9, kind: "ext4", machines: [], name: null, path: "/x", problem: null, ready: true, total: 9e9, warnings: [] }],
  "/backups": { away: {}, held: {}, items: [], own_rules: {}, policy: { every_hours: null, keep: 7 }, replicas: {}, repositories: { copy: null, first: { state: "plain" } }, trials: {}, unknown: {}, unreadable: [] },
};

/** `denied` is a part to refuse; otherwise, what the only right of the person does not open. */
function server(who, asked) {
  const may = (path) => {
    const { role, own, denied } = who;
    if (path === "/me") return true;
    if (denied) return path !== denied;
    const need = needs.get(path);
    if (need === "Known") return true;
    const least = /\((\w+)\)/.exec(need ?? "")?.[1].toLowerCase();
    if (!least || /^(Session|Users)/.test(need)) return role === "administrator";
    if (RANK.indexOf(role) >= RANK.indexOf(least)) return true;
    return !need.startsWith("Here") && Boolean(own?.some((p) => p.gets.includes(path)));
  };
  return async (url) => {
    const { role, own, on = { kind: "all" } } = who, right = { group: null, on, role: role ?? "own", permissions: (own ?? permissions).map((p) => p.id) };
    const path = url.replace(/^\/api/, "").split("?")[0], ok = may(path);
    asked.push([path, ok]);
    const body = path === "/me" ? { user: "ana", access: { role: "viewer", vms: [] }, rights: [right], rules: false } : ok ? ANSWERS[path] : { error: "Your role does not allow this" };
    const status = !ok ? 403 : body === undefined ? 404 : 200, text = JSON.stringify(body ?? { error: "not pretended" });
    return { ok: status === 200, status, headers: new Headers({ "content-type": "application/json" }), text: async () => text };
  };
}

/** What was wrong when somebody opened the page. `later` changes what they may do, and looks at the page. */
async function open(who, later) {
  const wrong = [], asked = [];
  const { app, load, again, stop } = await openPage(root, { fetch: server(who, asked), wrong });
  const shown = () => { const m = app.querySelector("main"); return m && !m.classList.contains("loading") && m.querySelector("h1")?.textContent; };
  for (let i = 0; i < 100 && !shown(); i++) await new Promise((r) => setTimeout(r, 10));
  // What is asked for without waiting.
  await new Promise((r) => setTimeout(r, 60));
  if (later) {
    /** Whether its row has the button that starts the machine, and why it cannot be used if not. */
    const start = () => [...app.querySelectorAll("button")].some((x) => x.getAttribute("aria-label") === "Start web"), why = () => load("users.js").less("operator", "vm-power", 100);
    await later({ who, start, why, again, main: () => app.querySelector("main"), say: (t) => wrong.push(t) });
  }
  stop();
  if (!shown()) wrong.push("the page stays blank");
  const refused = asked.filter(([, ok]) => !ok).map(([p]) => p);
  if (!who.denied && refused.length) wrong.push(`it asks for what is refused: ${[...new Set(refused)].join(", ")}`);
  if (who.denied && !refused.length) wrong.push("it was never asked for");
  return { wrong: who.denied ? wrong.filter((w) => !w.includes("Your role does not allow this")) : wrong, title: shown() };
}

const alone = (...ids) => permissions.filter((p) => ids.includes(p.id));
const changes = [
  ["given a permission while it is open", { own: role(alone("node-view")[0]) }, async ({ who, start, why, again, say }) => {
    if (start() || why() !== "Your role does not include this: it needs “Start, stop and pause”, which Operator has") say(`it does not say what is missing: ${why()}`);
    who.own = role(alone("vm-power")[0]);
    await again();
    if (!start()) say("it does not notice that it was given");
  }],
  ["loses all but one while it is open", { role: "administrator" }, async ({ who, start, again, say }) => {
    if (!start()) say("it could not at first");
    Object.assign(who, { role: undefined, own: alone("vm-view") });
    await again();
    if (start()) say("it does not notice that it was taken away");
  }],
  ["a machine more of the same tag", { own: alone("vm-view", "vm-power"), on: { kind: "tag", tag: "shop", machines: [100] } }, async ({ who, main, again, say }) => {
    const was = main();
    who.on = { kind: "tag", tag: "shop", machines: [100, 101] };
    await again();
    if (main() !== was) say("the page begins again for a machine that is not on it");
    who.on = { kind: "tag", tag: "shop", machines: [101] };
    await again();
    if (main() !== was) say("the page begins again for a machine that is gone");
  }],
];

let bad = 0;
// The words of the page are those of the server.
const said = [...readFileSync(resolve(root, "users.js"), "utf8").split("export const NAMES = {")[1].split("\n};")[0].matchAll(/"([\w-]+)": "([^"]*)"/g)];
for (const [, id, text] of said) if (permissions.find((p) => p.id === id)?.text !== text) { bad++; console.error(`${id} is not called “${text}” in the server`); }
if (said.length < 10) throw new Error("the names of the permissions could not be read");
const people = [...permissions.map((p) => [`only ${p.id}`, { own: role(p) }]), ...RANK.map((role) => [`the ${role}`, { role }]),
  ...["/node", "/vms", "/tasks", "/containers", "/cluster", "/modules", "/nodes", "/alerts", "/fleet", "/backups", "/storage"].map((denied) => [`${denied} refused`, { role: "administrator", denied }])];
for (const [name, who, later] of [...people, ...changes]) {
  const { wrong, title } = await open(who, later);
  if (wrong.length) { bad++; console.error(`${name}: ${wrong.join("\n    ")}`); } else if (process.env.TELL) console.log(`${name}: ${title}`);
}
console.log(`${people.length} ways to open the page and ${changes.length} changes with it open, ${bad} wrong`);
process.exit(bad ? 1 : 0);
