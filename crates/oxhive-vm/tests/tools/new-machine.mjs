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

async function make(memory, ...sources) {
  const wrong = [], sent = [];
  const answers = { "/me": { user: "ana", access: { role: "administrator", vms: [] }, rights: [{ group: null, on: { kind: "all" }, role: "administrator", permissions: [] }], rules: false }, "/vms": [], "/tasks": [], "/fleet": { nodes: [] }, "/containers": { state: "absent" }, "/modules": { state: "absent" }, "/alerts": { state: "absent" }, "/cluster": { state: "absent" }, "/networks": { state: "absent" }, "/isos": isos, "/systems": systems,
    "/storage": [{ disks: 0, free: 5e11, kind: "ext4", machines: [], name: null, path: "/x", problem: null, ready: true, total: 9e11, warnings: [] }],
    "/node": { android: { name: "LineageOS 24" }, arm: null, audit_failing: false, bridge_supported: true, confinement: "available", cores: 16, cpu_percent: 3, hostname: "node-1", memory_total: memory * 2 ** 30, memory_used: 1e9, nfs: null, os: "Linux", security: {}, uefi_supported: true, uptime: 60, version: "0.1.0" },
    "/nodes": { fingerprint: "a", listen: null, listening: { arrived: null, firewalls: [], fixed: false, port: null, problem: null }, moves: [], nodes: [] } };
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
console.log(`${Object.keys(cases).length} new machines, ${bad} wrong`);
process.exit(bad ? 1 : 0);
