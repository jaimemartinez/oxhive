// Containers: how to make one, its page, its row in the lists, and the images and volumes of a node.

import { api, ask, attempt, btn, bytes, date, facts, fail, field, h, icon, mib, openDialog, pct, plural, redraw, run, select, state, usedOf } from "./lib.js";
import { menuButton, meter, table } from "./widgets.js";
import { can, everywhere, less, lessHere } from "./users.js";
import { saveContainer, saveTags } from "./together.js";
import { usagePanel } from "./usage.js";
import { connectionsField, connectionsRow } from "./resources.js";
import { groupsNote } from "./networks.js";
import { autostartGroup, cardGroup, readAutostart, readTags, tagsField } from "./settings.js";
import { startRule } from "./machines.js";
import { inMap } from "./map.js";
import { mayTurn, offEntry, turnOn } from "./off.js";
import { backupMenu, checked, progress } from "./backups.js";

const NAME = { maxlength: 63, pattern: "[A-Za-z0-9][A-Za-z0-9.\\-]*", title: "Letters, digits, dot or hyphen", autocomplete: "off", spellcheck: "false" };
const url = (N, id) => `${N.base}/containers/${id}`;
const post = (path, body) => run(path, { method: "POST", ...(body && { body }) });
/** What a volume has inside, as its container sees it. Only while it runs, and if its module measures it. */
const roomOf = (c, name) => { const v = c?.usage?.volumes?.[name]; return v ? `${bytes(v.used)} of ${bytes(v.size)}` : null; };
const all = (N) => (N.containers?.state === "ok" ? N.containers.data : []);
const bytes64 = (b) => Uint8Array.from(atob(b), (c) => c.charCodeAt(0));
const to64 = (text) => btoa(Array.from(new TextEncoder().encode(text), (b) => String.fromCharCode(b)).join(""));
const cores = (cpu) => plural(cpu / 100, "core");
/** `docker.io/library/nginx:latest` is called nginx by everybody. */
const short = (name) => name.replace(/^docker\.io\/(library\/)?/, "").replace(/:latest$/, "").replace(/^system:/, "");
const going = (p) => meter(progress(p), true);
/** Of one that was restored while its original may still be on another node, until somebody connects it. */
function apart(c, at) {
  if (!c.apart) return null;
  const on = c.state !== "stopped";
  return h("li", {}, h("p", {}, `This container is not connected to its networks: ${c.apart}.`),
    can("administrator", "vm-configure", c.id) && h("div", { class: "tools" }, btn("Connect to its networks…", () => ask(`Connect ${c.settings.name}`, `If its original still runs on another node, that one can stop being found at its address. ${on ? "This container is stopped, and starts again on its networks" : "It has its networks the next time it starts"}.`, "Connect", () => post(`${at}/connect`)))));
}
/** The words of a command as they would be written in one line. */
const words = (list) => list.map((w) => (/^[\w./:=@%+,-]+$/.test(w) ? w : `"${w.replace(/(["\\])/g, "\\$1")}"`)).join(" ");
/** The other way round, as a shell would cut it but without running anything. */
function cut(line) {
  const out = [];
  let word = null, quote = "";
  for (let i = 0; i < line.length; i++) {
    const c = line[i];
    if (c === "\\" && quote !== "'" && i + 1 < line.length) word = (word ?? "") + line[++i];
    else if (quote) c === quote ? quote = "" : word += c;
    else if (c === "'" || c === '"') { quote = c; word ??= ""; }
    else if (/\s/.test(c)) { if (word !== null) out.push(word); word = null; }
    else word = (word ?? "") + c;
  }
  if (quote) throw new Error("A quote of the command is not closed");
  return word === null ? out : [...out, word];
}

// ---- State ----

/** Why it is not running, in words. */
export function endedText(c) {
  const e = c.ended;
  if (c.state !== "stopped" || !e || e.asked) return null;
  if (e.problem) return e.problem;
  if (e.out_of_memory) return `It ran out of memory: it may use ${mib(c.settings.memory_mib)}`;
  if (e.signal) return `It ended because of signal ${e.signal}`;
  if (e.code) return `It ended by itself with code ${e.code}. Its output usually says why`;
  return e.code === 0 ? null : "It ended, and how is not known: nobody was looking, or the process that stays with it had been replaced";
}
/** It goes on, but not all of its programs do. */
const shortText = (c) => {
  const n = c.state === "running" ? c.usage?.short : 0;
  return n ? `It ran out of memory: it may use ${mib(c.settings.memory_mib)}. ${n === 1 ? "One of its programs was" : `${n} of its programs were`} ended since it started, and what was being done was lost. Give it more memory` : null;
};
/** What is lost because the process that stays with it ended alone. The container is the same and goes on. */
function replacedText(c) {
  const r = c.state === "stopped" ? null : c.replaced;
  if (!r) return null;
  const lost = r.console_lost ? "What this system says in its console is lost until it starts again" : null;
  if (r.missing) return `Nobody keeps what it writes now, and if it writes much it stops and waits. The process that did it ended alone, and another one could not take its place: ${r.missing}. It is tried again by itself${lost ? `. ${lost}` : ""}`;
  return `The process that stays with it ended alone, and another one took its place at ${date(r.at)}. ${lost ?? "What it writes goes on being kept"}. When it ends, how it ended will not be known, until it starts again`;
}
/** It ended by itself and the node starts it again, each time after a longer wait. */
const comesBack = (c) => c.state === "stopped" && !c.busy && c.settings.restart && !!c.ended && !c.ended.asked && !c.missing.length;
const problem = (c) => (c.missing.length ? `Write again the value of ${c.missing.join(", ")}: a backup does not keep secrets` : endedText(c)) ?? (c.state === "paused" ? "It waits because the drive of the node is almost full. It goes on by itself when there is room" : null);
const label = (c) => (c.busy && c.state !== "running" ? state("busy", c.busy.charAt(0).toUpperCase() + c.busy.slice(1)) : c.state === "running" ? state("running", "Running") : c.state === "paused" ? state("paused", "Waiting for space") : problem(c) ? state("failed", "Stopped") : state("stopped", "Stopped"));
/** What it has there now, or will have. */
function held(c, n) {
  const now = c.held?.find((x) => x.network === n.network);
  return [
    [n.network, [now?.address ?? n.address ?? "The network gives it an address when it starts", h("small", { class: "num" }, n.mac ?? "")]],
    now?.address6 && ["", h("span", { class: "num" }, now.address6)], now?.name && ["", h("span", { title: "By this name the others of that network find it" }, now.name)],
  ].filter(Boolean);
}
const netName = (n) => (n.mode === "nat" ? "NAT" : n.network);

export const containerRows = (N) => all(N).map((c) => ({
  kind: "container", id: c.id, key: `${N.name}/c${c.id}`, name: c.settings.name, href: `${N.link}/containers/${c.id}`, status: c.state, problem: problem(c),
  cores: c.settings.cpu / 100, memory_mib: c.settings.memory_mib, memory_used: c.usage?.memory ?? null, cpu_percent: c.usage?.cpu_percent ?? null, disk_gib: c.settings.disk_gib,
  settings: { ...c.settings, tags: c.tags ?? [] }, network: [...new Set(c.settings.networks.map(netName))].join(", ") || "Not connected", address: c.address ?? c.held?.[0]?.address ?? null, started: c.started, tags: c.tags ?? [], home: N, container: c,
}));

/** What a person has to know of them, next to what there is to know of the machines. */
export function containerSigns(N) {
  const c = N.containers;
  if (c?.state === "error") return [{ key: "containers", level: "warn", title: "The state of the containers is not known", detail: `${c.message ?? "The module does not answer"}. Those that were running go on.`, act: { label: "Open services", href: `${N.link}/modules` } }];
  return containerRows(N).filter((r) => r.problem).map((r) => {
    const s = r.container, wanted = s.settings.restart || s.settings.autostart, what = r.status === "paused" ? "waits" : s.missing.length ? "cannot start" : "ended";
    return { key: `container:${r.key}`, level: what === "ended" && wanted ? "bad" : "warn", title: `Container ${r.name} ${what}`, detail: `${r.problem}.`, act: { label: "Open", href: r.href } };
  });
}

/** Why none can be made there, if so, and whether one can. */
const noContainer = (N) => lessHere("administrator", "vm-create") ?? (!everywhere() ? "You see only some machines, and this is for those who see the whole node" : N.containers?.state === "ok" ? undefined : "The module of the containers does not answer");
export const mayContain = (N) => !noContainer(N);
/** They are off there, and whoever looks may turn them on on the way. */
export const mayStart = (N) => N.containers?.state === "absent" && mayTurn(N);

const rowMenu = (r) => [{ label: "Open", icon: "open", run: () => { location.hash = r.href; } }, ...containerActions(r)];

/** The containers of some nodes, below their machines. Without any, nothing is seen. */
export function boxList(nodes) {
  const rows = () => nodes().flatMap(containerRows), fresh = (r) => rows().find((x) => x.key === r.key) ?? r, note = h("p", { class: "error", role: "status" });
  const using = (percent, text) => h("span", { class: "use fixed" }, h("span", {}, text), meter(percent)), off = (r) => r.status === "stopped";
  const list = table({
    label: "Containers", id: (r) => r.key, sort: "name", menu: (r) => rowMenu(fresh(r)), open: (r) => { location.hash = r.href; },
    columns: [
      { id: "name", label: "Name", value: (r) => r.name, sig: (r) => `${r.name} ${r.href}`, cell: (r) => h("a", { class: "name", href: r.href }, r.name) },
      { id: "status", label: "State", value: (r) => r.status, sig: (r) => `${r.status} ${r.problem} ${r.container.busy}`, cell: (r) => h("span", { title: r.problem }, label(r.container)) },
      { id: "image", label: "Image", hide: "narrow", value: (r) => short(r.container.image.name), cell: (r) => h("span", { class: "cut", title: r.container.image.name }, short(r.container.image.name)) },
      { id: "cpu", label: "Processor", hide: "medium", value: (r) => r.cpu_percent ?? -1, sig: (r) => `${r.cpu_percent && Math.round(r.cpu_percent)} ${r.cores}`, cell: (r) => (r.cpu_percent === null ? cores(r.cores * 100) : using(r.cpu_percent, `${pct(r.cpu_percent)} of ${cores(r.cores * 100)}`)) },
      { id: "memory", label: "Memory", hide: "narrow", value: (r) => r.memory_mib, sig: (r) => `${r.memory_used && r.memory_used >> 22} ${r.memory_mib}`, cell: (r) => (r.memory_used === null ? mib(r.memory_mib) : using((r.memory_used / (r.memory_mib * 2 ** 20)) * 100, usedOf(r.memory_used, r.memory_mib * 2 ** 20))) },
      { id: "address", label: "Address", hide: "wide", value: (r) => r.address ?? "", cell: (r) => h("span", { class: "num" }, r.address ?? "") },
      { id: "more", label: "", value: () => 0, sig: (r) => `${r.status} ${r.container.busy}`, cell: (r) => h("span", { class: "acts" }, off(r) && can("operator", "vm-power", r.container.id) && !r.container.missing.length && btn(icon("play"), () => attempt(post(`${url(r.home, r.id)}/power/start`)), "square quick", { "aria-label": `Start ${r.name}`, title: "Start" }), menuButton(() => rowMenu(fresh(r)), `Actions for ${r.name}`)) },
    ],
    empty: () => "",
  });
  const el = h("section", { "aria-label": "Containers", hidden: true }, h("div", { class: "bar" }, h("h2", {}, "Containers")), note, list.el);
  // Those of the node of the page come with the rest of it. Of the others, one that does not answer stays as it was.
  const look = (N) => { N.boxed = Date.now(); api(`${N.base}/containers`, { signal: AbortSignal.timeout(8000) }).then((c) => { N.containers = c; }).catch(() => {}); };
  return { el, update() {
    for (const N of nodes()) if (N.base && N.state === "ok" && Date.now() - (N.boxed ?? 0) > 10000) look(N);
    const all = rows(), broken = nodes().find((N) => N.containers?.state === "error");
    el.hidden = !all.length && !broken;
    // What it does not answer now is not that there are none.
    note.hidden = !broken;
    note.textContent = broken?.containers.message ?? "";
    list.el.hidden = !all.length;
    list.set(all);
  } };
}

/** Those that can be done, the one that destroys at the end. `why` is what keeps it from being done now. */
export function containerActions(row) {
  const c = row.container, N = row.home, at = url(N, c.id), on = c.state !== "stopped", why = c.busy ? `It is ${c.busy}` : undefined;
  const power = (action) => () => attempt(post(`${at}/power/${action}`));
  const lacks = (role, what) => less(role, what, c.id) ?? undefined, turn = lacks("operator", "vm-power"), copies = lacks("operator", "vm-backup"), edits = lacks("administrator", "vm-configure");
  return [
    !on && { label: "Start", icon: "play", why: turn ?? (c.missing.length ? "One of its secrets has no value: write it in its settings" : why), run: power("start") },
    c.state === "running" && { label: "Shut down", icon: "power", why: turn ?? (c.busy === "stopping" ? why : undefined), run: power("shutdown") },
    comesBack(c) && { label: "Leave it stopped", icon: "stop", why: turn, run: power("stop") },
    c.state === "running" && { label: "Restart", icon: "reset", why: turn ?? why, run: power("restart") },
    c.backup ? { label: "Cancel backup", icon: "stop", why: copies, run: () => attempt(api(`${at}/backups/cancel`, { method: "POST" })) } : { label: "Back up now", icon: "save", why: copies ?? why, run: () => attempt(post(`${at}/backups`)) },
    { label: "Settings…", icon: "edit", why: edits ?? why, run: () => attempt(editContainer(N, c)) },
    inMap(N, c.id),
    { label: "Copy…", icon: "plus", why: lessHere("administrator", "vm-clone") ?? why, run: () => copyBox(N, c) },
    // Never refused for what it is doing: one that starts again and again has to be stoppable at any moment.
    (on || c.busy === "starting") && { label: "Force stop…", icon: "stop", danger: true, why: turn, run: () => ask(`Force stop ${c.settings.name}`, "Its programs end at once: anything unsaved is lost.", "Force stop", () => post(`${at}/power/stop`)) },
    { label: "Delete…", icon: "trash", danger: true, why: lacks("administrator", "vm-delete") ?? (on ? "Shut it down first" : why), run: () => removeBox(N, c) },
  ].filter(Boolean);
}

function copyBox(N, c) {
  const lost = [c.settings.mounts.length && "its volumes", c.settings.networks.some((n) => n.ports?.length) && "its published ports", c.settings.networks.some((n) => n.address) && "its fixed address"].filter(Boolean);
  openDialog(`Copy ${c.settings.name}`, [field("Name", "name", { ...NAME, value: `${c.settings.name}-copy` }),
    h("p", { class: "muted" }, `The copy has the disk as it is now${lost.length ? `, but not ${lost.join(" nor ")}, which only one can have` : ""}.`)], "Copy", (f) => post(`${url(N, c.id)}/copy`, { name: f.get("name") }));
}

function removeBox(N, c) {
  const kept = N.backups.items.filter((b) => b.vm === c.id && b.verified && !b.verified.damaged).sort((a, b) => b.created - a.created);
  openDialog(`Delete ${c.settings.name}`, [
    h("p", {}, "Its disk and its snapshots are deleted. This cannot be undone."),
    c.settings.mounts.length > 0 && h("p", {}, `Its ${c.settings.mounts.length === 1 ? "volume stays" : "volumes stay"}: ${c.settings.mounts.map((m) => m.volume).join(", ")}.`),
    h("p", { class: kept.length ? "muted" : "" }, kept.length ? `${plural(kept.length, "verified backup")} of it ${kept.length === 1 ? "stays" : "stay"}, the last one from ${date(kept[0].created)}.` : "It has no verified backup on this node: what is in its disk is lost."),
    field(`Type ${c.settings.name} to confirm`, "confirm", { autocomplete: "off" }),
  ], "Delete permanently", async (f) => {
    if (f.get("confirm") !== c.settings.name) throw new Error("The name does not match");
    await run(url(N, c.id), { method: "DELETE" });
    if (location.hash === `${N.link}/containers/${c.id}`) location.hash = N.base ? N.link : "#/";
  }, { danger: true });
}

// ---- Settings ----

/** Several of the same thing, with a button for one more and another to take each away. */
function several(title, more, items, build) {
  const list = h("div", { class: "several" });
  const add = (v) => { const row = h("div", { class: "row" }, build(v), btn("Remove", () => row.remove(), "plain", { "aria-label": `Remove from ${title.toLowerCase()}` })); list.append(row); return row; };
  items.forEach(add);
  return h("fieldset", {}, h("legend", {}, h("strong", {}, title)), list, h("div", {}, btn([icon("plus"), more], () => add().querySelector("input, select").focus(), "plain")));
}
const input = (name, label, props) => h("input", { name, "aria-label": label, placeholder: label, autocomplete: "off", spellcheck: "false", ...props });
const pick = (name, label, options, value) => { const s = h("select", { name, "aria-label": label }, options.map(([v, t]) => h("option", { value: v }, t))); s.value = value ?? options[0]?.[0]; return s; };
const rowsOf = (form, kind) => [...form.querySelectorAll(`[data-kind="${kind}"]`)].map((r) => (n) => r.querySelector(`[name="${n}"]`));

/** The name of the volume of each folder: that of the container and the end of the folder. Two folders that end the same
 * (/var/lib/gitea and /etc/gitea) take the whole of theirs, so that one can tell which is which. */
function volumeNames(name, paths) {
  const parts = paths.map((p) => p.split("/").filter(Boolean)), ends = parts.map((p) => p.at(-1)), used = new Set();
  return paths.map((path, i) => {
    const whole = ends.filter((e) => e === ends[i]).length > 1;
    const base = [name, ...(whole ? parts[i] : [ends[i]])].join("-").replace(/[^A-Za-z0-9.-]/g, "-");
    let made = base.slice(0, 60);
    for (let n = 2; used.has(made); n++) made = `${base.slice(0, 57)}-${n}`;
    used.add(made);
    return [path, made];
  });
}

const portRow = (p = { host: "", guest: "", protocol: "tcp", open: false }) => h("div", { class: "parts", "data-kind": "port" },
  input("host", "Port of the node", { type: "number", min: 1, max: 65535, required: true, value: p.host }), h("span", { class: "muted" }, "to"),
  input("guest", "Port in the container", { type: "number", min: 1, max: 65535, required: true, value: p.guest }),
  pick("protocol", "Protocol", [["tcp", "TCP"], ["udp", "UDP"]], p.protocol), pick("open", "Who reaches it", [["", "This node"], ["1", "Everybody"]], p.open ? "1" : ""));
const envRow = (e = { name: "", value: "", secret: false }) => h("div", { class: "parts", "data-kind": "env" },
  input("name", "Variable", { required: true, pattern: "[A-Za-z_][A-Za-z0-9_]*", title: "Letters, digits and underscore", value: e.name }),
  input("value", e.secret && e.known ? "Keeps its value" : "Value", { value: e.value ?? "", type: e.secret ? "password" : "text", autocomplete: "new-password" }),
  h("label", { class: "check" }, h("input", { type: "checkbox", name: "secret", checked: e.secret, onchange: (x) => { x.target.closest(".parts").querySelector("[name=value]").type = x.target.checked ? "password" : "text"; } }), "Secret"));
const mountRow = (volumes) => (m = { volume: "", path: "", read_only: false }) => h("div", { class: "parts", "data-kind": "mount" },
  pick("volume", "Volume", volumes.map((v) => [v, v]), m.volume || volumes[0]), h("span", { class: "muted" }, "at"), input("path", "Folder, such as /data", { required: true, pattern: "/.+", value: m.path }),
  h("label", { class: "check" }, h("input", { type: "checkbox", name: "read_only", checked: m.read_only }), "Read only"));

/** At most one with NAT, and one in each network. */
const MOST_CARDS = 4;
/** The network cards of one. `names` are the networks of the node. */
function netFields(cards, names) {
  const nat = everywhere("administrator", "network-use") || everywhere("administrator", "vm-create");
  const fresh = (list) => {
    const used = [...list.querySelectorAll("[name=net]")].map((s) => s.value);
    if (nat && !used.includes("nat")) return { mode: "nat", ports: [] };
    const free = names.find((n) => !used.includes(`n:${n}`));
    return free && { mode: "named", network: free };
  };
  return cardGroup(cards, (c) => cardFields(c, names), (c) => (c.mode === "nat" ? "" : c.mac), fresh, MOST_CARDS);
}
function cardFields(card, names) {
  const any = everywhere("administrator", "network-use") || everywhere("administrator", "vm-create"), nat = card.mode === "nat" || any;
  const away = card.mode === "named" && !names.includes(card.network) ? [[`n:${card.network}`, `Network ${card.network} (not available)`]] : [];
  const mode = select("Connection", "net", [...(nat ? [["nat", "NAT, reaches out from the address of the node"]] : []), ...away, ...names.map((n) => [`n:${n}`, `Network ${n}`])], card.mode === "nat" ? "nat" : `n:${card.network}`);
  const ports = several("Published ports", "Publish a port", card.ports ?? [], portRow);
  const address = h("div", {}, field("Address", "address", { required: false, value: card.address ?? "", placeholder: "Given by the network, if it gives them" }));
  // Only who changes every container fixes addresses. Another may keep the one there was.
  const fixes = everywhere("administrator", "vm-configure"), at = address.querySelector("input");
  at.readOnly = !fixes;
  const show = () => { const v = mode.querySelector("select").value; ports.hidden = v !== "nat"; at.disabled = address.hidden = !v.startsWith("n:") || (!fixes && !(card.address && v === `n:${card.network}`)); ports.querySelectorAll("input, select").forEach((i) => { i.disabled = ports.hidden; }); };
  mode.addEventListener("change", show);
  show();
  // What there is may stay, but another port is of the node.
  ports.inert = !any;
  return h("div", { class: "cards", "data-kind": "card" }, mode, address, ports, !any && nat && h("p", { class: "muted" }, "Changing its ports needs a role that may use every network."));
}
const readNet = (form) => [...form.querySelectorAll("[data-kind=card]")].map((el) => {
  const v = el.querySelector("[name=net]").value;
  if (v !== "nat") return { mode: "named", network: v.slice(2), address: el.querySelector("[name=address]").value.trim() || null };
  return { mode: "nat", ports: rowsOf(el, "port").map((r) => ({ host: Number(r("host").value), guest: Number(r("guest").value), protocol: r("protocol").value, open: r("open").value === "1" })) };
});
const readEnv = (form) => rowsOf(form, "env").map((r) => {
  const secret = r("secret").checked, value = r("value").value;
  // Without a value, a secret keeps the one it had.
  return { name: r("name").value, value: secret && !value ? null : value, secret };
});
async function networksOf(N) {
  const v = await api(`${N.base}/networks`).catch(() => null);
  const own = v?.data?.intent?.networks ?? [], shared = v?.data?.shared ?? [];
  return [...new Set([...own, ...shared].map((n) => n?.name).filter((n) => typeof n === "string"))];
}
const sizes = (s) => [
  field("Processor", "cpu", { type: "number", min: 0.1, max: 256, step: 0.1, value: s.cpu / 100 }, "cores"),
  field("Memory", "memory", { type: "number", min: 16, max: 1048576, value: s.memory_mib }, "MiB"),
  field("Disk", "disk", { type: "number", min: s.least ?? 1, max: 16384, value: s.disk_gib }, "GiB"),
];
const readSizes = (f) => ({ cpu: Math.round(Number(f.get("cpu")) * 100), memory_mib: Number(f.get("memory")), disk_gib: Number(f.get("disk")) });

/** `chosen` is a card that is already asked to go to another network, with a note of what that means. */
export async function editContainer(N, c, chosen) {
  const s = c.settings, whole = everywhere() && everywhere("administrator", "vm-configure");
  const [names, volumes] = await Promise.all([networksOf(N), whole ? api(`${N.base}/containers/volumes`) : s.mounts.map((m) => ({ name: m.volume, of: c.id }))]);
  const free = volumes.filter((v) => v.of === null || v.of === c.id).map((v) => v.name);
  let form;
  const content = h("div", { class: "fields inner" },
    field("Name", "name", { ...NAME, value: s.name }), tagsField(c.tags ?? []), ...sizes({ ...s, least: s.disk_gib }),
    // A thread counts as one, as the kernel counts them.
    field("Processes", "tasks", { type: "number", min: 16, max: 32768, value: s.tasks }, undefined, "At most, with their threads."),
    // An earlier version on its node would refuse them.
    c.connections !== undefined && whole && [connectionsField(s.connection_limit),
      select("Protocols", "protocols", [...(small(c.image) ? [] : [["usual", "TCP, UDP and ping"]]), ["any", "Any, and programs of 32 bits"]], s.protocols ?? "any"), h("p", { class: "muted" }, "The fewer it can use, the less of the node is within its reach. Choose any for SCTP or for programs of 32 bits.")],
    netFields(s.networks, names),
    c.image.kind === "app" && field("Command", "command", { required: false, value: words(s.command), placeholder: words([...c.image.run.entrypoint, ...c.image.run.command]) || "What the image says" }),
    several("Variables", "Add a variable", s.env.map((e) => ({ ...e, known: !c.missing.includes(e.name) })), envRow),
    free.length || s.mounts.length ? several("Volumes", "Use a volume", s.mounts, mountRow(free)) : whole && h("p", { class: "muted" }, "To keep data apart from the container, create a volume in Container images."),
    autostartGroup(s.autostart),
    h("label", { class: "check" }, h("input", { type: "checkbox", name: "restart", checked: s.restart }), "Start again if it ends by itself"),
    c.state !== "stopped" && h("p", { class: "muted" }, "Processor, memory and the limits of processes and connections change at once. The rest, when it starts again."));
  openDialog(`Settings of ${s.name}`, content, "Save", async (f) => {
    form = content.closest("form");
    const tags = readTags(f);
    // First, because it says at once whether they may.
    if (JSON.stringify(tags) !== JSON.stringify(c.tags ?? [])) await saveTags(url(N, c.id), tags, c.tags ?? [], c.revision === undefined);
    await saveContainer(url(N, c.id), c, { ...s, name: f.get("name"), ...readSizes(f), tasks: Number(f.get("tasks")), networks: readNet(form), command: c.image.kind === "app" ? cut(f.get("command")) : [],
      env: readEnv(form), mounts: rowsOf(form, "mount").map((r) => ({ volume: r("volume").value, path: r("path").value, read_only: r("read_only").checked })),
      autostart: readAutostart(f), restart: Boolean(f.get("restart")),
      ...(f.has("protocols") && { protocols: s.protocols || f.get("protocols") === "usual" ? f.get("protocols") : undefined, connection_limit: Number(f.get("connection_limit")) || undefined }) });
  }, { wide: true });
  if (!chosen) return;
  const card = content.querySelectorAll(".cards > .card")[chosen.card], mode = card?.querySelector("[name=net]"), at = card?.querySelector("[name=address]");
  if (!mode) return;
  mode.value = `n:${chosen.network}`;
  mode.dispatchEvent(new Event("change", { bubbles: true }));
  // What it had is of the other network.
  if (at) at.value = "";
  mode.focus({ preventScroll: true });
  card.prepend(chosen.note);
  card.scrollIntoView({ block: "start" });
}

// ---- A new one ----

/** Shows how a download goes until `work` ends. */
async function following(N, box, work) {
  let over = false;
  const line = h("p", { class: "use", role: "status" }, "Asking for the image");
  box.replaceChildren(line);
  (async () => {
    while (!over) {
      const p = (await api(`${N.base}/containers/status`).catch(() => null))?.pulling;
      if (p && !over) redraw(line, [p.total ? `Downloading, ${bytes(p.done)} of ${bytes(p.total)}` : "Downloading", going(p)]);
      await new Promise((r) => setTimeout(r, 700));
    }
  })();
  try { return await work; } finally { over = true; box.replaceChildren(); }
}

/** With its platform, when it is not that of the node. */
const called = (i) => `${short(i.name)}${i.platform ? `, ${i.platform}` : ""}`;
/** Programs that are not of 64 bits open all that they use of the network with one call, which cannot be looked at. */
const small = (i) => i.platform === "linux/386";

const login = () => h("details", {}, h("summary", {}, "It needs a user"), h("div", { class: "fields inner" }, field("User", "user", { required: false, autocomplete: "off" }), field("Password", "password", { required: false, type: "password", autocomplete: "new-password" }),
  h("p", { class: "muted" }, "Used only for this download. It is not kept.")));

/** `then` gets the image once it is on the node. */
function chooseImage(N, title, submit, then, images = [], platforms = []) {
  const fetches = everywhere("administrator", "images-manage");
  if (!fetches && !images.length) { openDialog(title, h("p", {}, "There are no images on this node, and your role does not include downloading them."), "Close", () => {}); return; }
  let systems = null;
  const from = select("From", "from", [...(images.length ? [["here", "An image of this node"]] : []), ...(fetches ? [["system", "A system, such as Debian or Alpine"], ["app", "An application of a registry"]] : [])], images.length ? "here" : "system");
  const here = select("Image", "image", images.map((i) => [i.digest, `${called(i)}, ${bytes(i.size)}`]), images[0]?.digest);
  const system = h("div", { class: "fields inner" }, h("p", { class: "muted" }, "Asking which systems there are"));
  const app = h("div", { class: "fields inner" }, field("Name", "reference", { placeholder: "nginx, postgres:17 or ghcr.io/owner/app", autocomplete: "off", spellcheck: "false" }), h("p", { class: "muted" }, "Without the name of a registry it is looked for in Docker Hub."),
    platforms.length > 1 && select("Platform", "platform", platforms.map((p, i) => [i ? p.name : "", `${p.name}${i ? "" : ", that of this node"}${p.missing ? ", which it cannot run yet" : p.how === "translated" ? ", translated: about 10 times slower" : ""}`]), ""), platforms.some((p) => p.how === "translated" && !p.missing) && h("p", { class: "muted" }, "Translated is what its processor does: compiling was 9 times slower, a long sum 12, and starting many small programs 28. Drives and network go as always. If there is an image for this node, choose that one."), platforms.slice(1).filter((p) => p.missing).map((p) => h("p", { class: "muted" }, `${p.name}: ${p.missing}.`)), login());
  const doing = h("div");
  const load = async () => {
    if (systems) return;
    try {
      systems = await api(`${N.base}/containers/systems`);
      const liked = systems.find((s) => /debian\/trixie/.test(s.reference)) ?? systems[0];
      system.replaceChildren(select("System", "system", systems.map((s) => [s.reference, `${s.title}, ${bytes(s.size)}`]), liked?.reference), h("p", { class: "muted" }, "It starts with its own services and is used like a machine."));
    } catch (e) { systems = null; system.replaceChildren(h("p", { class: "error" }, e.message), h("div", {}, btn("Try again", load))); }
  };
  const show = () => {
    const v = from.querySelector("select").value;
    [here.hidden, system.hidden, app.hidden] = [v !== "here", v !== "system", v !== "app"];
    app.querySelectorAll("[name=reference], [name=platform]").forEach((e) => { e.disabled = v !== "app"; });
    if (v === "system") load();
  };
  from.addEventListener("change", show);
  show();
  let busy = false;
  openDialog(title, [from, here, system, app, doing], submit, async (f) => {
    const v = f.get("from");
    if (v === "here") { then(images.find((i) => i.digest === f.get("image"))); return; }
    const reference = v === "system" ? f.get("system") : f.get("reference").trim();
    if (!reference) throw new Error("Choose a system");
    busy = true;
    try {
      await following(N, doing, post(`${N.base}/containers/images`, { reference, ...(v === "app" && { user: f.get("user"), password: f.get("password"), ...(f.get("platform") && { platform: f.get("platform") }) }) }));
    } finally { busy = false; }
    const now = await api(`${N.base}/containers/images`);
    then(now.reduce((a, b) => (b.pulled > (a?.pulled ?? 0) ? b : a), null));
  });
  // Whoever closes it does not want it any more. What came down is kept, and the next time it goes on from there.
  doing.closest("dialog").addEventListener("close", () => { if (busy) attempt(api(`${N.base}/containers/images/cancel`, { method: "POST" })); });
}

export async function newContainer(N) {
  if (mayStart(N)) return turnOn(N, "containers", () => newContainer(N));
  try {
    const [s, images] = await Promise.all([api(`${N.base}/containers/status`), api(`${N.base}/containers/images`)]);
    if (s.problems.length) {
      openDialog("Containers cannot run on this node yet", h("ul", { class: "notes" }, s.problems.map((p) => h("li", {}, p))), "Close", () => {});
      return;
    }
    chooseImage(N, "New container", "Continue", (i) => attempt(settle(N, i, s.warnings)), images, s.platforms);
  } catch (e) { fail(e); }
}

/** The second step: what the image asks for is proposed, because it is what is forgotten and then lost. */
async function settle(N, image, warnings = []) {
  if (!image) throw new Error("The image is no longer on the node");
  const names = await networksOf(N), taken = new Set(all(N).map((c) => c.settings.name));
  let name = short(image.name).split("/").filter(Boolean)[image.kind === "system" ? 0 : short(image.name).split("/").length - 1].replace(/[:@].*$/, "").replace(/[^A-Za-z0-9.-]/g, "-") || "container";
  for (let n = 2, base = name; taken.has(name); n++) name = `${base}-${n}`;
  const used = new Set(all(N).flatMap((c) => c.settings.networks.flatMap((x) => (x.ports ?? []).map((p) => p.host))));
  const ports = image.run.ports.map((p) => { const [guest, protocol = "tcp"] = p.split("/"); let host = Number(guest) < 1024 ? Number(guest) + 8000 : Number(guest); while (used.has(host)) host++; used.add(host); return { host, guest: Number(guest), protocol, open: false }; });
  const app = image.kind === "app", keeps = everywhere("administrator", "storage-manage") && everywhere("administrator", "vm-configure");
  const doing = h("p", { class: "muted", role: "status" });
  const content = h("div", { class: "fields inner" },
    field("Name", "name", { ...NAME, value: name }), tagsField([]), ...sizes({ cpu: 100, memory_mib: 512, disk_gib: Math.max(4, Math.ceil((image.size * 4) / 2 ** 30)) }),
    // Before it is made: afterwards it would be known by losing it.
    warnings.map((w) => h("p", { class: "muted" }, w)),
    small(image) && h("p", { class: "muted" }, "Its programs are of 32 bits, so its container has Any in Protocols: it may use whatever protocol the kernel of this node has, and that is more of the node within its reach. If there is one of 64 bits, use that."),
    netFields([{ mode: "nat", ports }], names),
    keeps && image.run.volumes.length > 0 && h("fieldset", {}, h("legend", {}, h("strong", {}, "Data that should outlive it")), image.run.volumes.map((v) => h("label", { class: "check" }, h("input", { type: "checkbox", name: "keep", value: v, checked: true }), `Keep ${v} in a volume`)),
      field("Size of each", "volume", { type: "number", min: 1, max: 16384, value: 8 }, "GiB")),
    !keeps && image.run.volumes.length > 0 && h("p", { class: "muted" }, `Its data in ${image.run.volumes.join(", ")} is lost when the container is deleted: your role does not include volumes, which would keep it.`),
    app && field("Command", "command", { required: false, placeholder: words([...image.run.entrypoint, ...image.run.command]) || "The image does not say one" }),
    several("Variables", "Add a variable", [], envRow),
    autostartGroup({ order: 0, delay_secs: 0 }),
    app && h("label", { class: "check" }, h("input", { type: "checkbox", name: "restart", checked: true }), "Start again if it ends by itself"),
    h("label", { class: "check" }, h("input", { type: "checkbox", name: "now", checked: true }), "Start it now"), doing);
  const { dlg } = openDialog(`New container from ${called(image)}`, content, "Create", async (f) => {
    const form = content.closest("form"), name = f.get("name"), mounts = [], tags = readTags(f);
    const settings = { name, ...readSizes(f), networks: readNet(form), env: readEnv(form), command: app ? cut(f.get("command")) : [], mounts, autostart: readAutostart(f), restart: Boolean(f.get("restart")), ...(small(image) && { protocols: "any" }) };
    const made = [];
    doing.textContent = "Copying the image to its disk. This goes on if you close it.";
    doing.scrollIntoView({ block: "nearest" });
    try {
      for (const [path, volume] of volumeNames(name, f.getAll("keep"))) {
        await post(`${N.base}/containers/volumes`, { name: volume, size_gib: Number(f.get("volume")), tags });
        made.push(volume);
        mounts.push({ volume, path, read_only: false });
      }
      await post(`${N.base}/containers`, { settings, image: image.digest, tags });
    } catch (e) {
      // They are empty, and made a moment ago for this one.
      for (const v of made) await run(`${N.base}/containers/volumes/${v}`, { method: "DELETE" }).catch(() => {});
      throw e;
    } finally { doing.textContent = ""; }
    const c = (await api(`${N.base}/containers`)).data?.find((c) => c.settings.name === name);
    if (!c) return;
    if (dlg.isConnected) location.hash = `${N.link}/containers/${c.id}`;
    if (f.get("now")) attempt(post(`${url(N, c.id)}/power/start`));
  }, { wide: true });
}

// ---- Its terminal and its output ----

/** The terminal is of the node: a cut or a reload of the network goes on where it was. */
function terminal(at) {
  const el = h("div", { class: "box-term" });
  let turn = 0, id = null, term = null, live = false, held = false;
  // What the keyboard of a phone does not have.
  const ctrl = btn("Ctrl", () => { hold(!held); term?.focus(); }, "", { "aria-pressed": "false" }), hold = (on) => { held = on; ctrl.setAttribute("aria-pressed", String(on)); };
  const type = (t) => {
    const c = held && t.length === 1 ? t.toUpperCase().charCodeAt(0) : 0;
    if (t && held) hold(false);
    if (c >= 64 && c < 96) t = String.fromCharCode(c - 64);
    if (id) { const to = id; queue(() => api(`${at}/terminal/${to}`, { method: "POST", body: { data: to64(t) } })); }
  };
  const key = (text, t, name) => btn(text, () => { type(t); term?.focus(); }, "", name ? { "aria-label": name } : {});
  const keys = h("div", { class: "strip only-touch", role: "toolbar", "aria-label": "Keys for the container" }, key("Esc", "\x1b"), key("Tab", "\t"), ctrl, key("←", "\x1b[D", "Left"), key("↓", "\x1b[B", "Down"), key("↑", "\x1b[A", "Up"), key("→", "\x1b[C", "Right"));
  // The keyboard stays open.
  for (const b of keys.children) b.addEventListener("pointerdown", (e) => e.preventDefault());
  let line = Promise.resolve();
  const queue = (work) => { line = line.then(work).catch(() => {}); };
  const say = (text, again) => el.replaceChildren(h("div", { class: "box-off" }, h("p", {}, text), again && btn(again, open)));
  async function open() {
    const mine = ++turn;
    el.classList.remove("relinking");
    say("Opening");
    try {
      const { createTerminal } = await import("./terminal.js");
      let size = [80, 24];
      term?.stop();
      term = createTerminal({
        // In order: two letters in two requests could arrive the other way round.
        send: type,
        resize: (cols, rows) => { size = [cols, rows]; if (id) { const to = id; queue(() => api(`${at}/terminal/${to}`, { method: "PUT", body: { cols, rows } })); } },
      });
      el.replaceChildren(term.el);
      const begin = async () => {
        const asked = size, got = (await api(`${at}/terminal`, { method: "POST", body: { cols: asked[0], rows: asked[1] } })).term;
        if (mine !== turn) { api(`${at}/terminal/${got}`, { method: "DELETE" }).catch(() => {}); return; }
        id = got;
        // It was measured while it was being opened.
        if (size !== asked) queue(() => api(`${at}/terminal/${got}`, { method: "PUT", body: { cols: size[0], rows: size[1] } }));
      };
      await begin();
      if (mine !== turn) return;
      term.focus();
      let from = 0, lost = 0;
      while (mine === turn) {
        let p;
        try { p = await api(`${at}/terminal/${id}?at=${from}`); lost = 0; el.classList.remove("relinking"); } catch (e) {
          if (mine !== turn) return;
          // The service of containers was closed meanwhile, and its terminals with it. What was read stays in sight.
          if (e.status === 404 && lost) {
            id = null;
            await begin();
            if (mine !== turn) return;
            [from, lost] = [0, 0];
            el.classList.remove("relinking");
            term.write(new TextEncoder().encode("\x1b[?1049l\x1b[?25h\x1b[0m\r\n\x1b[33mThe connection was lost, and what ran in this terminal ended. This is a new one.\x1b[0m\r\n"));
            continue;
          }
          if (e.status === 404 || e.status === 403 || ++lost > 120) throw e;
          el.classList.add("relinking");
          await new Promise((r) => setTimeout(r, 1000));
          continue;
        }
        if (mine !== turn) return;
        if (p.cut) term.reset();
        if (p.data) term.write(bytes64(p.data));
        from = p.next;
        if (p.ended) { id = null; say("The terminal was closed", "Open another"); return; }
      }
    } catch (e) { if (mine === turn) { id = null; say(e.message, "Try again"); } }
  }
  const close = () => { turn++; if (id) api(`${at}/terminal/${id}`, { method: "DELETE" }).catch(() => {}); id = null; term?.stop(); term = null; };
  return { el: h("div", {}, el, keys), stop: close, set(on, why) { keys.hidden = !on; if (on === live && el.hasChildNodes()) return; live = on; close(); on ? open() : say(why); } };
}

/** What it wrote. Only what is new is asked for. */
function output(at) {
  const pre = h("pre", { class: "box-log", tabindex: "0", "aria-label": "Output" }), el = h("div", {}, pre);
  let next = null, stopped = false, busy = false, decoder = new TextDecoder();
  const clean = (t) => t.replace(/\x1b(\[[0-9;?]*[ -/]*[@-~]|\][^\x07\x1b]*(\x07|\x1b\\)|[@-_])/g, "").replace(/\r+\n/g, "\n").replace(/[\x00-\x08\x0b-\x1f\x7f]/g, "");
  return {
    el, stop() { stopped = true; },
    async update() {
      if (busy || stopped) return;
      busy = true;
      try {
        const p = await api(`${at}/logs${next === null ? "" : `?after=${next}`}`);
        if (stopped) return;
        const down = pre.scrollHeight - pre.scrollTop - pre.clientHeight < 30;
        if (p.cut || next === null) { pre.replaceChildren(); decoder = new TextDecoder(); }
        next = p.next;
        if (p.data) pre.append(clean(decoder.decode(bytes64(p.data), { stream: true })));
        while (pre.childNodes.length > 400) pre.firstChild.remove();
        pre.classList.toggle("empty", !pre.textContent);
        if (down) pre.scrollTop = pre.scrollHeight;
      } finally { busy = false; }
    },
  };
}

// ---- Its page ----

export function containerPage(N, id) {
  id = Number(id);
  const at = url(N, id), title = h("h1"), status = h("span"), tools = h("div", { class: "tools" }), why = h("ul", { class: "notes" });
  let own = null;
  const find = () => all(N).find((c) => c.id === id) ?? own, panel = (t, action) => h("header", {}, h("h2", {}, t), action);
  const lines = (pairs) => facts(pairs.filter(Boolean));
  const term = can("operator", "vm-terminal", id) ? terminal(at) : null, log = can("operator", "vm-console", id) ? output(at) : null;
  const use = usagePanel(`${at}/metrics`, () => {
    const c = find(), s = c?.settings;
    return { machine: true, on: c?.state === "running", cpu: c?.usage?.cpu_percent ?? null, coresText: `of ${cores(s?.cpu ?? 0)}`, memory: c?.usage?.memory ?? null, total: (s?.memory_mib ?? 0) * 2 ** 20, cards: s?.networks.length ?? 0 };
  });
  let tab = null, chosen = false, key = "";
  const names = [term && ["term", "Terminal"], log && ["log", "Output"]].filter(Boolean);
  const tabs = h("div", { class: "tabs", role: "tablist", "aria-label": "Terminal and output" }, names.map(([k, t]) => btn(t, () => { chosen = true; choose(k); }, "plain", { role: "tab" })));
  const view = h("section", { class: "box-view", hidden: !names.length }, tabs, term?.el, log?.el);
  function choose(k) {
    tab = k;
    names.forEach(([n], i) => tabs.children[i].setAttribute("aria-selected", String(n === k)));
    if (term) term.el.hidden = k !== "term";
    if (log) log.el.hidden = k !== "log";
    const c = find();
    if (k === "term") term.set(c?.state === "running", "The container is not running"); else attempt(log.update());
  }
  const about = h("section", { class: "panel" }), net = h("section", { class: "panel" }), data = h("section", { class: "panel" }), snaps = h("section", { class: "panel" }), copies = h("section", { class: "panel" });

  function draw(c) {
    const s = c.settings, a = containerActions({ container: c, home: N }), edit = a.find((x) => x.label === "Settings…");
    title.textContent = s.name;
    redraw(status, [label(c)]);
    const main = a.find((x) => x.label === "Start" || x.label === "Shut down");
    redraw(tools, [main && btn([icon(main.icon), main.label], main.run, main.label === "Start" ? "primary" : "", { why: main.why }), a.length > 0 && menuButton(() => containerActions({ container: find(), home: N }).filter((x) => x.label !== main?.label))]);
    const notes = [problem(c), replacedText(c), shortText(c), comesBack(c) && !c.ended.problem && "It is going to be started again by itself, each time after a longer wait. Leave it stopped if you do not want that", c.pending && "Some changes wait until it starts again"].filter(Boolean);
    // Whoever may change the firewall puts it back; the others at least know why nobody reaches it.
    const left = groupsNote(c, N.link);
    redraw(why, [...notes.map((n) => h("li", {}, n)), apart(c, at), left]);
    redraw(about, [panel("Container", edit && btn("Edit…", edit.run, "plain", { why: edit.why })), lines([
      ["Image", h("span", { title: c.image.digest }, called(c.image))], ["Processor", cores(s.cpu)], ["Memory", mib(s.memory_mib)],
      c.tags?.length > 0 && ["Tags", c.tags.join(", ")], ["Disk", c.usage?.disk_size ? `${bytes(c.usage.disk_used)} of ${s.disk_gib} GiB` : `${s.disk_gib} GiB`],
      s.command.length > 0 && ["Command", h("code", {}, words(s.command))], ["Processes", c.usage?.tasks == null ? `${s.tasks} at most` : `${c.usage.tasks} of ${s.tasks}`], ["Automatic start", s.autostart ? startRule(s.autostart) : "No"], c.image.kind === "app" && ["If it ends", s.restart ? "Starts again" : "Stays stopped"],
      connectionsRow(c.connections), c.connections !== undefined && ["Protocols", s.protocols === "usual" ? "TCP, UDP and ping" : "Any"],
      ...s.env.map((e) => [e.name, e.secret ? h("span", { class: "muted" }, c.missing.includes(e.name) ? "Missing" : "Secret") : e.value]),
    ])]);
    const where = N.base ? null : location.hostname;
    redraw(net, [panel("Network"), s.networks.length ? lines(s.networks.flatMap((n) => (n.mode === "nat" ? [["NAT", c.address ?? ""], ...(n.ports ?? []).map((p) => {
      const web = p.protocol === "tcp" && p.open && where && c.state === "running";
      return [`Port ${p.host}${p.protocol === "udp" ? " (UDP)" : ""}`, [web ? h("a", { href: `http://${where}:${p.host}/`, target: "_blank", rel: "noopener noreferrer" }, `to ${p.guest}`) : `to ${p.guest}`, h("small", {}, p.open ? "Everybody" : "Only this node")]];
    })] : held(c, n)))) : h("p", { class: "muted" }, "Not connected")]);
    data.hidden = !s.mounts.length;
    redraw(data, [panel("Volumes"), h("ul", {}, s.mounts.map((m) => h("li", {}, h("span", { class: "grow" }, m.volume, h("small", {}, `${m.path}${m.read_only ? ", read only" : ""}`)), c.usage && h("small", {}, roomOf(c, m.volume) ?? "Use not known"))))]);
    const no = less("operator", "vm-snapshot", id) ?? (c.busy ? `It is ${c.busy}` : undefined);
    const take = () => openDialog("Take snapshot", [field("Name", "name", { ...NAME, maxlength: 40, placeholder: "before-upgrade" }), h("p", { class: "muted" }, `Of its disk${s.mounts.length ? ", not of its volumes" : ""}. It may go on running.`)], "Take", (f) => post(`${at}/snapshots`, { name: f.get("name") }));
    const items = (x) => {
      const one = `${at}/snapshots/${encodeURIComponent(x.name)}`;
      return [{ label: "Restore…", icon: "reset", why: no ?? (c.state !== "stopped" ? "Shut it down first" : undefined), run: () => ask(`Restore ${x.name}`, `Its disk returns to that point and everything written since then is lost.${s.mounts.length ? " Its volumes stay as they are." : ""}`, "Restore", () => post(`${one}/rollback`)) },
        { label: "Delete…", icon: "trash", danger: true, why: no, run: () => ask(`Delete ${x.name}`, "Only the snapshot is deleted: the disk does not change.", "Delete", () => run(one, { method: "DELETE" })) }];
    };
    redraw(snaps, [panel("Snapshots", btn("Take…", take, "plain", { why: no })), c.snapshots.length ? h("ul", {}, c.snapshots.map((x) => h("li", { "data-key": x.name }, h("span", { class: "grow" }, x.name, h("small", {}, `${date(x.created)}, ${bytes(x.used)}`)), menuButton(() => items(x), `Actions for ${x.name}`)))) : h("p", { class: "muted" }, "None yet")]);
    const mine = N.backups.items.filter((b) => b.vm === id && (b.of ?? "own") === "own"), b = c.backup, back = a.find((x) => /back ?up/i.test(x.label));
    redraw(copies, [panel("Backups", back && btn(b ? "Cancel" : "Back up now", back.run, "plain", { why: back.why })), b ? h("p", { class: "use" }, b.total ? `${bytes(b.done)} of ${bytes(b.total)}` : "Preparing", going(b)) : "",
      mine.length ? h("ul", {}, mine.slice(0, 6).map((x) => h("li", { "data-key": x.id }, h("span", { class: "grow" }, date(x.created), h("small", {}, checked(x))), menuButton(() => backupMenu(x, N), `Actions for ${x.id}`)))) : b ? "" : h("p", { class: "muted" }, "None yet")]);
  }

  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("div", { class: "line" }, title, status), h("p", { class: "muted" }, `Container ${id}${N.base ? ` on ${N.name}` : ""}`)), tools), why,
      h("div", { class: "detail" }, h("div", {}, view, use.el), h("aside", {}, about, net, data, snaps, copies))],
    stop() { term?.stop(); log?.stop(); },
    async update() {
      let c = all(N).find((c) => c.id === id);
      if (!c) {
        // The list may be older than the container: only the node knows that it is not there.
        try { c = own = await api(at); } catch (e) {
          if (e.status !== 404) {
            // What was on the page may no longer be so. The container itself does not need the service to go on.
            key = "";
            status.replaceChildren(state("unknown", "Not known now"));
            tools.replaceChildren();
            why.replaceChildren(h("li", {}, `${e.message}. What is below is the last thing that was known`));
            return;
          }
          location.hash = N.base ? N.link : "#/";
          return;
        }
      }
      // One that ended by itself is opened to read why, and one just started, to use it.
      const inside = c.state === "running" && c.image.kind === "system";
      const best = term && (inside || !log) ? "term" : "log";
      if (names.length && (!tab || (inside && !chosen && tab !== best))) choose(best);
      const now = JSON.stringify([c.state, c.replaced, c.settings, c.tags, c.busy, c.ended, c.address, c.held, c.missing, c.pending, c.was_in, c.groups_unknown, c.snapshots, c.backup, c.usage?.short, c.usage && [c.usage.disk_used, ...Object.values(c.usage.volumes ?? {}).map((v) => v.used)].map((n) => Math.round(n / 2 ** 24)), N.backups.items.filter((b) => b.vm === id && (b.of ?? "own") === "own").map((x) => [x.id, x.verified, x.check, x.copy])]);
      if (now !== key) { key = now; draw(c); }
      if (tab === "term") term?.set(c.state === "running", "The container is not running");
      if (tab === "log") await log?.update().catch(() => {});
      use.update();
    },
  };
}

// ---- Images and volumes of a node ----

export function containerImagesPage(N) {
  const lacks = lessHere("administrator", "images-manage"), full = lessHere("administrator", "storage-manage"), fetches = !lacks, notes = h("ul", { class: "notes" }), now = h("div", { class: "bulk", role: "status", hidden: true });
  const nameOf = (id) => all(N).find((c) => c.id === id)?.settings.name ?? `Container ${id}`;
  let images = [], volumes = [];
  const load = async () => {
    [images, volumes] = await Promise.all([api(`${N.base}/containers/images`), api(`${N.base}/containers/volumes`)]);
    list.set(images);
    kept.set(volumes);
  };
  const remove = (i) => ask(`Delete ${called(i)}`, i.boxes.length ? "The containers made from it go on as they are: each has its own copy." : "It can be downloaded again.", "Delete", async () => { await run(`${N.base}/containers/images/${encodeURIComponent(i.digest)}`, { method: "DELETE" }); await load(); });
  const list = table({
    label: "Container images", id: (i) => i.digest, sort: "name",
    columns: [
      { id: "name", label: "Name", value: called, cell: (i) => h("span", { class: "name", title: i.digest }, called(i)) },
      { id: "kind", label: "Kind", hide: "narrow", value: (i) => (i.kind === "system" ? "System" : "Application") },
      { id: "used", label: "Containers", hide: "medium", value: (i) => i.boxes.map(nameOf).join(", ") },
      { id: "pulled", label: "Downloaded", hide: "medium", value: (i) => i.pulled, cell: (i) => date(i.pulled) },
      { id: "size", label: "Size", num: true, value: (i) => i.size, cell: (i) => bytes(i.size) },
      { id: "act", label: "", value: () => 0, cell: (i) => menuButton(() => [{ label: "New container…", icon: "plus", why: noContainer(N), run: () => attempt(settle(N, i)) }, { label: "Delete…", icon: "trash", danger: true, why: lacks, run: () => remove(i) }], `Actions for ${called(i)}`) },
    ],
    empty: () => h("p", {}, fetches ? "Download a system or an application to make containers from it." : "There are no images yet."),
  });
  const drop = (v) => openDialog(`Delete ${v.name}`, [h("p", {}, `Everything in it is deleted (${bytes(v.used)}). This cannot be undone.`), field(`Type ${v.name} to confirm`, "confirm", { autocomplete: "off" })], "Delete permanently", async (f) => {
    if (f.get("confirm") !== v.name) throw new Error("The name does not match");
    await run(`${N.base}/containers/volumes/${encodeURIComponent(v.name)}`, { method: "DELETE" });
    await load();
  }, { danger: true });
  const tagVolume = (v) => openDialog(`Tags of volume ${v.name}`, [tagsField(v.tags ?? []), h("p", { class: "muted" }, "In a project, its size counts as disk.")], "Save", async (f) => {
    await saveTags(`${N.base}/containers/volumes/${encodeURIComponent(v.name)}`, readTags(f), v.tags ?? [], v.revision === undefined);
    await load();
  });
  const grow = (v) => openDialog(`Grow volume ${v.name}`, [h("p", {}, "It grows while its container runs, and what is in it stays. It cannot be made smaller afterwards."),
    field("New size", "size", { type: "number", min: v.size_gib + 1, max: 16384, value: Math.min(16384, v.size_gib + 10) }, "GiB")], "Grow", async (f) => {
    await post(`${N.base}/containers/volumes/${encodeURIComponent(v.name)}/resize`, { size_gib: Number(f.get("size")) });
    await load();
  });
  const inside = (v) => roomOf(all(N).find((c) => c.id === v.of), v.name);
  const kept = table({
    label: "Volumes", id: (v) => v.name, sort: "name",
    columns: [
      { id: "name", label: "Name", value: (v) => v.name },
      { id: "of", label: "Container", value: (v) => (v.of === null ? "" : nameOf(v.of)), cell: (v) => (v.of === null ? h("span", { class: "muted" }, "None") : h("a", { href: `${N.link}/containers/${v.of}` }, nameOf(v.of))) },
      { id: "used", label: "Stored", num: true, value: (v) => v.used, cell: (v) => bytes(v.used) },
      { id: "inside", label: "Used", hide: "narrow", value: (v) => inside(v) ?? "", cell: (v) => inside(v) ?? h("span", { class: "muted", title: "It is measured while its container runs" }, "Not known") },
      { id: "tags", label: "Tags", hide: "narrow", value: (v) => (v.tags ?? []).join(", "), cell: (v) => (v.tags ?? []).join(", ") },
      { id: "size", label: "Size", num: true, value: (v) => v.size_gib, cell: (v) => `${v.size_gib} GiB` },
      { id: "act", label: "", value: () => 0, sig: (v) => `${v.of} ${v.size_gib}`, cell: (v) => menuButton(() => [{ label: "Tags…", icon: "edit", why: full, run: () => tagVolume(v) }, { label: "Grow…", icon: "plus", why: full ?? (v.size_gib < 16384 ? undefined : "It has the largest size there is"), run: () => grow(v) },
        { label: "Delete…", icon: "trash", danger: true, why: full ?? (v.of === null ? undefined : `It is of ${nameOf(v.of)}: take it away from it first, in its settings`), run: () => drop(v) }], `Actions for ${v.name}`) },
    ],
    empty: () => h("p", {}, "A volume keeps data apart from a container, so it outlives it."),
  });
  const add = () => openDialog("New volume", [field("Name", "name", NAME), field("Size", "size", { type: "number", min: 1, max: 16384, value: 8 }, "GiB"), tagsField([])], "Create", async (f) => { await post(`${N.base}/containers/volumes`, { name: f.get("name"), size_gib: Number(f.get("size")), tags: readTags(f) }); await load(); });
  let turns = 0;
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Container images"), h("p", { class: "muted" }, "What containers are made from, and the volumes that keep their data")),
      h("div", { class: "tools" }, btn("New volume…", add, "", { why: full }), btn([icon("plus"), "Download image…"], () => attempt((async () => chooseImage(N, "Download image", "Download", () => attempt(load()), [], (await api(`${N.base}/containers/status`)).platforms))()), "primary", { why: lacks }),
      mayTurn(N) && menuButton(() => [offEntry(N, "containers", () => { location.hash = N.home; })], "More of containers"))),
    notes, now, list.el, h("h2", { class: "box-title" }, "Volumes"), kept.el],
    async update() {
      const s = await api(`${N.base}/containers/status`);
      const say = [...s.problems, ...s.warnings];
      if (notes.dataset.key !== say.join()) { notes.dataset.key = say.join(); redraw(notes, say.map((w) => h("li", {}, w))); }
      const p = s.pulling, was = !now.hidden;
      now.hidden = !p;
      if (p) redraw(now, [h("span", {}, `Downloading ${short(p.reference)}, ${p.total ? `${pct((p.done / p.total) * 100)} of ${bytes(p.total)}` : bytes(p.done)}`), going(p), h("span", { class: "grow" }), fetches ? btn("Cancel", () => attempt(api(`${N.base}/containers/images/cancel`, { method: "POST" })), "plain") : ""]);
      if (was && !p || turns++ % 4 === 0) await load();
    },
  };
}
