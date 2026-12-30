// The window of a new machine: a disc is chosen in it, as a person does, and what is sent to the node has to be what its system needs.
// node --experimental-vm-modules crates/oxhive-vm/tests/tools/new-machine.mjs [FOLDER]
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { openPage } from "./pretend.mjs";

const here = (p) => fileURLToPath(new URL(p, import.meta.url)), root = resolve(process.argv[2] ?? here("../../ui"));
// As the node gives it: what is not said is what most systems use.
const systems = JSON.parse(readFileSync(here("../../src/systems.json"), "utf8")).map((r) => ({ cores: 2, memory_mib: 2048, disk_gib: 32, bus: "virtio", card: "virtio", video: "virtio", pointer: "tablet", tools: true, sound: false, firmware: "uefi", secure_boot: false, tpm: false, system: "other", clock: "utc", later: false, ...r }));
const disc = (name, firmware = ["bios", "uefi"]) => ({ name, size: 1e9, arch: "x86_64", firmware });
const isos = [disc("debian-13.1.0-amd64-netinst.iso"), disc("Win11_24H2_English_x64.iso"), disc("debian-12.0.0-i386-netinst.iso", ["bios"]), disc("something.iso")];
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

/** What the node says of itself. */
const answersOf = (memory) => ({ "/me": { user: "ana", access: { role: "administrator", vms: [] }, rights: [{ group: null, on: { kind: "all" }, role: "administrator", permissions: [] }], rules: false }, "/vms": [], "/tasks": [], "/fleet": { nodes: [] }, "/containers": { state: "absent" }, "/modules": { state: "absent" }, "/alerts": { state: "absent" }, "/cluster": { state: "absent" }, "/networks": { state: "absent" }, "/isos": isos, "/systems": systems,
    "/storage": [{ disks: 0, free: 5e11, kind: "ext4", machines: [], name: null, path: "/x", problem: null, ready: true, total: 9e11, warnings: [] }],
    "/node": { android: { name: "LineageOS 24" }, arm: null, audit_failing: false, bridge_supported: true, confinement: "available", cores: 16, cpu_percent: 3, hostname: "node-1", memory_total: memory * 2 ** 30, memory_used: 1e9, nfs: null, os: "Linux", security: {}, uefi_supported: true, uptime: 60, version: "0.1.0" },
    "/nodes": { fingerprint: "a", listen: null, listening: { arrived: null, firewalls: [], fixed: false, port: null, problem: null }, moves: [], nodes: [] } });

/** What the window says of a machine for that processor, in a node that says that of itself. */
async function said(node, arch) {
  const answers = answersOf(64), wrong = [];
  answers["/node"] = { ...answers["/node"], ...node };
  const fetch = async (url) => {
    const body = answers[url.replace(/^\/api/, "").split("?")[0]], text = JSON.stringify(body ?? { error: "not pretended" });
    return { ok: Boolean(body), status: body ? 200 : 404, headers: new Headers({ "content-type": "application/json" }), text: async () => text };
  };
  const { app, body, load, stop } = await openPage(root, { fetch, wrong });
  try {
    for (let i = 0; i < 200 && !app.querySelector("button"); i++) await wait(10);
    load("create.js").newVm(load("nodes.js").fleet.own());
    const find = () => body.querySelector("form");
    for (let i = 0; i < 200 && !find()?.elements.source; i++) await wait(10);
    const form = find();
    form.elements.arch.value = arch; form.elements.arch.dispatchEvent(new Event("change"));
    await wait(30);
    return { wrong, text: form.textContent };
  } finally { stop(); }
}

async function make(memory, ...sources) {
  const wrong = [], sent = [];
  const answers = answersOf(memory);
  const fetch = async (url, o = {}) => {
    const path = url.replace(/^\/api/, "").split("?")[0], method = o.method ?? "GET";
    if (method !== "GET") sent.push([path, JSON.parse(o.body ?? "null")]);
    const body = method === "GET" ? answers[path] : {}, text = JSON.stringify(body ?? { error: "not pretended" });
    return { ok: Boolean(body), status: body ? 200 : 404, headers: new Headers({ "content-type": "application/json" }), text: async () => text };
  };
  const { app, body, load, stop } = await openPage(root, { fetch, wrong });
  try {
    for (let i = 0; i < 200 && !app.querySelector("button"); i++) await wait(10);
    load("create.js").newVm(load("nodes.js").fleet.own());
    const find = () => body.querySelector("form");
    for (let i = 0; i < 200 && !find()?.elements.source; i++) await wait(10);
    const form = find(), of = (k) => form.elements[k];
    if (!of("source")) return { wrong: ["the window did not open", ...wrong] };
    for (const s of sources.filter(Boolean)) { of("source").value = s; of("source").dispatchEvent(new Event("change")); }
    // As the browser, which does not let it go without what is required.
    if (!of("system").value) return { wrong, sent, error: "no system" };
    form.dispatchEvent(new Event("submit"));
    await wait(80);
    return { wrong, sent, error: form.querySelector(".error")?.textContent, made: sent.find(([p]) => p === "/vms")?.[1] };
  } finally { stop(); }
}

/** The hardware address of a card, in the settings of a machine: what is seen, and what is sent when it is changed. */
async function address({ card = {}, next, known = true, role = "administrator" } = {}, act = () => {}, drop = false) {
  const wrong = [], sent = [], networks = [{ slot: 0, mode: "user", forwards: [], ...card }];
  const settings = { name: "web", cores: 1, memory_mib: 1024, iso: null, firmware: "bios", boot: "disk", networks, autostart: null, tags: [], note: "", screen: { card: "virtio", pointer: "tablet", tools: true, sound: false }, system: "other" };
  const answers = { ...answersOf(64) };
  answers["/me"] = { user: "ana", access: { role, vms: [] }, rights: [{ group: null, on: { kind: "all" }, role, permissions: [] }], rules: false };
  answers["/node"] = { ...answers["/node"], card_addresses: known || undefined };
  const fetch = async (url, o = {}) => {
    const path = url.replace(/^\/api/, "").split("?")[0], method = o.method ?? "GET";
    if (method !== "GET") sent.push(JSON.parse(o.body ?? "null"));
    const body = method === "GET" ? answers[path] : path.endsWith("check") ? { running: true, changes: [] } : {}, text = JSON.stringify(body ?? { error: "not pretended" });
    return { ok: Boolean(body), status: body ? 200 : 404, headers: new Headers({ "content-type": "application/json" }), text: async () => text };
  };
  const { app, body, load, stop } = await openPage(root, { fetch, wrong });
  try {
    for (let i = 0; i < 200 && !app.querySelector("button"); i++) await wait(10);
    const home = load("nodes.js").fleet.own(), page = load("settings.js");
    const vm = { id: 100, url: "/vms/100", home, status: next ? "running" : "stopped", settings, revision: "1", macs: [card.mac?.address ?? "52:54:00:00:00:64"], disks: [], devices: [], ...(next && { next: { ...settings, networks: [{ ...networks[0], mac: next }] }, next_macs: [next.address] }) };
    if (drop) { page.dropNext(vm); await wait(80); return { wrong, card: sent.at(-1)?.networks[0] }; }
    page.editVm(vm);
    const find = () => body.querySelector("form");
    for (let i = 0; i < 200 && !find()?.elements.hardware; i++) await wait(10);
    const form = find(), field = form?.elements.hardware;
    if (!field) return { wrong: ["the settings did not open", ...wrong] };
    const seen = { value: field.value, hidden: Boolean(field.closest(".cards").hidden) };
    act(field, (t) => { field.value = t; field.dispatchEvent(new Event("input")); });
    const text = field.closest(".cards").textContent;
    form.dispatchEvent(new Event("submit"));
    await wait(80);
    return { wrong, ...seen, text, card: sent.at(-1)?.networks?.[0], error: form.querySelector(".error")?.textContent };
  } finally { stop(); }
}

/** What counts of what was sent, in one object. */
const sum = ({ settings: s, disks: [d], android }) => ({ name: s.name, os: s.os, cores: s.cores, memory: s.memory_mib, firmware: s.firmware, safe: s.secure_boot && s.tpm, net: s.networks[0].model ?? "virtio", video: s.screen.card, system: s.system, disk: `${d.size_gib} ${d.bus}`, iso: s.iso, ...(android && { android: android.shape }) });
const plain = { cores: 2, memory: 2048, firmware: "uefi", safe: false, net: "virtio", video: "virtio", system: "other", disk: "32 virtio" };
const windows = { name: "windows-11", os: "windows-11", cores: 4, memory: 8192, firmware: "uefi", safe: true, net: "e1000e", video: "standard", system: "windows", disk: "80 sata", iso: isos[1].name };
const cases = {
  "Windows 11 in a node of 7 GiB, that has what it cannot do without": [`iso:${isos[1].name}`, { memory: 7 }, { ...windows, memory: 4096 }],
  "Debian in a node of 2 GiB": [`iso:${isos[0].name}`, { memory: 2 }, { memory: 1024 }],
  "Debian": [`iso:${isos[0].name}`, {}, { ...plain, name: "debian", os: "debian", iso: isos[0].name }],
  "Windows 11, which does not install without a TPM and Secure Boot": [`iso:${isos[1].name}`, {}, windows],
  "Debian of 32 bits, which starts only with BIOS": [`iso:${isos[2].name}`, {}, { name: "debian-32", os: "debian-32", firmware: "bios", iso: isos[2].name }],
  "a disc that does not say what it has": [`iso:${isos[3].name}`, {}, null],
  "Android, which is no disc": ["android", {}, { name: "android", os: undefined, cores: 4, memory: 4096, firmware: "uefi", net: "virtio", video: "virtio", disk: "16 virtio", iso: null, android: "tablet" }],
  "Android first, and then a disc": ["android", { then: `iso:${isos[1].name}` }, windows],
  "a disc first, and then Android": [`iso:${isos[1].name}`, { then: "android" }, { name: "android", os: undefined, safe: false, net: "virtio", disk: "16 virtio", iso: null, android: "tablet" }],
  "nothing for now": ["none", {}, { name: "debian", os: "debian", iso: null }],
};
let bad = 0;
for (const [name, [source, { then, memory = 64 }, wanted]] of Object.entries(cases)) {
  const r = await make(memory, source, then), got = r.made ? sum(r.made) : null, off = [...r.wrong];
  if (wanted && !got) off.push(`nothing was sent: ${r.error}`);
  if (!wanted && got) off.push("it was sent without knowing the system");
  if (wanted && got) for (const [k, v] of Object.entries(wanted)) if (got[k] !== v) off.push(`${k} is ${got[k]} and not ${v}`);
  if (off.length) { bad++; console.error(`${name}: ${off.join("\n    ")}`); }
}
const mac = { of: 100, address: "00:50:56:12:34:56" }, own = { of: 100, address: "56:6f:00:00:00:01" }, put = (t) => (_, write) => write(t);
const addresses = {
  "nothing chosen": [[], (r) => r.value === "" && !r.hidden && r.card && !("hardware_address" in r.card) && !/another card/.test(r.text)],
  "one is chosen": [[{}, put("00-50-56-AB-CD-EF")], (r) => r.card.hardware_address === "00:50:56:ab:cd:ef" && /lose the network settings/.test(r.text)],
  "one that was chosen": [[{ card: { mac } }], (r) => r.value === mac.address && !("hardware_address" in r.card)],
  "back to that of Oxhive": [[{ card: { mac } }, (f) => f.closest(".cards").querySelector("button").dispatchEvent(new Event("click"))], (r) => r.card.hardware_address === ""],
  "one that Oxhive gave at random": [[{ card: { mac: own } }], (r) => r.value === "" && !("hardware_address" in r.card)],
  "one that waits": [[{ next: mac }], (r) => r.value === mac.address],
  "an older node": [[{ known: false }], (r) => r.hidden && r.card && !("hardware_address" in r.card)],
  "who does not administer the node": [[{ role: "operator" }], (r) => r.hidden],
  "what waits is forgotten": [[{ next: mac }, undefined, true], (r) => r.card.hardware_address === "52:54:00:00:00:64"],
};
for (const [name, [with_, right]] of Object.entries(addresses)) {
  const r = await address(...with_);
  let ok = false;
  try { ok = Boolean(right(r)); } catch { /* It is told below. */ }
  if (!ok || r.wrong.length) { bad++; console.error(`address, ${name}: ${JSON.stringify(r)}`); }
}
const TRUST = "Do not run in it something that you do not trust", WALL = "one wall less", arm = { missing: null, translated: true }, pc = { own: "x86_64", missing: null };
const trusted = {
  "a node with KVM": [{ processor: { ...pc, translates: false }, arm }, "x86_64", false],
  "a node without KVM": [{ processor: { ...pc, translates: true }, arm }, "x86_64", true],
  "one for ARM in a node of Intel": [{ processor: { ...pc, translates: false }, arm }, "aarch64", true],
  "one of Intel in a node of ARM": [{ processor: { own: "aarch64", missing: null, translates: false }, arm: { missing: null, translated: false } }, "x86_64", true],
  "one for ARM in a node of ARM": [{ processor: { own: "aarch64", missing: null, translates: false }, arm: { missing: null, translated: false } }, "aarch64", false],
  "an older node, that does not say it": [{ processor: pc, arm }, "x86_64", false],
  "without confinement": [{ processor: { ...pc, translates: true }, arm, confinement: "off" }, "x86_64", true],
};
for (const [name, [node, arch, wanted]] of Object.entries(trusted)) {
  const { text, wrong } = await said(node, arch);
  if (wrong.length || text.includes(TRUST) !== wanted || text.includes(WALL) !== (wanted && node.confinement !== "off")) { bad++; console.error(`trust, ${name}: ${wrong} ${text.slice(0, 1500)}`); }
}
console.log(`${Object.keys(trusted).length} answers about what is translated`);
console.log(`${Object.keys(cases).length} new machines and ${Object.keys(addresses).length} addresses of a card, ${bad} wrong`);
process.exit(bad ? 1 : 0);
