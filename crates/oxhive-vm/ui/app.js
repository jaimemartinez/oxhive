// Oxhive console: inventory on the left, the selected object in the middle, tasks below.

import { api, ask, attempt, btn, bytes, clock, date, duration, fail, field, h, icon, mib, openDialog, pct, plural, run, select, state, statusClass, statusName, vmState, whenChanged, whenExpired } from "./lib.js";
import { chart, menuButton, meter, palette, showMenu, spark, table } from "./widgets.js";
import { createConsole } from "./console.js";
import { accountPage, allow, can, everywhere, loadMe, me, usersPage } from "./users.js";
import { alarming, alertsPage } from "./alerts.js";
import { migrateAction, moveLabel, movePanel, moveProgress, nodesPage } from "./migrate.js";
import { guestLines, importsPage, templateActions } from "./templates.js";
import { editSecurity, followFirmware, presetField, readSecurity, restoreNote, securityFields, securityLines, securityMark, snapshotNote } from "./security.js";

const root = document.getElementById("app");
/** Last data received; every view draws from here. */
const blank = () => ({ node: null, vms: [], tasks: [], history: null, backups: { items: [], unreadable: [], policy: {} }, cluster: { state: "absent" }, modules: { state: "absent" }, alerts: { state: "absent" }, nodes: { nodes: [], moves: [] } });
const S = blank();
const nameOf = (id) => S.vms.find((v) => v.id === id)?.settings.name;
const vmMemory = (v) => (v.memory_used / (v.settings.memory_mib * 2 ** 20)) * 100;
const go = (hash) => { location.hash = hash; };

// ---- Machine settings ----

const NAME = { pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore" };
const group = (title, ...content) => h("fieldset", {}, h("legend", {}, title), content);

const MAX_CARDS = 8;
/** One network card. Every card repeats the same field names, so `readCards` gets them in order. */
function cardFields(card, mac, bridges, remove) {
  const mode = select("Connection", "net", [["user", "NAT"], ...(bridges ? [["bridge", "Bridge"]] : [])], card.mode);
  const forwards = field("Published ports", "forwards", {
    required: false, placeholder: "2222:22, 8000:80", pattern: "\\s*(\\d+:\\d+\\s*(,\\s*\\d+:\\d+\\s*)*)?", title: "host:guest pairs separated by commas",
    value: (card.forwards ?? []).map((f) => `${f.host}:${f.guest}`).join(", "),
  });
  const bridge = field("Bridge name", "bridge", { required: false, value: card.bridge ?? "" });
  const choice = mode.querySelector("select");
  const sync = () => { forwards.hidden = choice.value !== "user"; bridge.hidden = choice.value !== "bridge"; };
  choice.addEventListener("change", sync);
  sync();
  const title = h("span", { class: "grow" });
  const el = h("div", { class: "card", role: "group" }, h("div", { class: "line" }, title, h("span", { class: "muted num" }, mac ?? "New address"), btn("Remove", () => remove(el), "plain")),
    h("input", { type: "hidden", name: "slot", value: card.slot ?? "" }), mode, forwards, bridge);
  el.rename = (n) => { title.textContent = `Card ${n}`; el.setAttribute("aria-label", `Network card ${n}`); };
  return el;
}

function networkGroup(cards, macs, bridges) {
  const list = h("div", { class: "cards" }), none = h("p", { class: "muted" }, "Not connected");
  const add = btn("Add card", () => { list.append(make({ mode: "user" })); count(); list.lastChild.querySelector("select").focus(); });
  const make = (card, mac) => cardFields(card, mac, bridges, (el) => { el.remove(); count(); add.focus(); });
  function count() {
    [...list.children].forEach((el, i) => el.rename(i + 1));
    none.hidden = list.children.length > 0;
    add.disabled = list.children.length >= MAX_CARDS;
  }
  list.append(...cards.map((c, i) => make(c, macs[i])));
  count();
  return group("Network", list, none, h("div", {}, add));
}

const readCards = (f) => f.getAll("net").map((mode, i) => {
  const card = { slot: f.getAll("slot")[i] === "" ? null : Number(f.getAll("slot")[i]), mode };
  if (mode === "bridge") return { ...card, bridge: f.getAll("bridge")[i].trim() };
  const forwards = f.getAll("forwards")[i].split(",").map((p) => p.trim()).filter(Boolean).map((p) => {
    const [host, guest] = p.split(":").map(Number);
    return { host, guest };
  });
  return { ...card, forwards };
});

function autostartGroup(rule) {
  const on = select("Start", "autostart", [["", "By hand"], ["on", "Together with the node"]], rule ? "on" : "");
  const more = [
    field("Order", "order", { type: "number", min: 0, max: 9999, value: rule?.order ?? 0 }, "lowest first"),
    field("Then wait", "delay", { type: "number", min: 0, max: 3600, value: rule?.delay_secs ?? 0 }, "seconds"),
  ];
  const choice = on.querySelector("select");
  const sync = () => more.forEach((el) => {
    el.hidden = !choice.value;
    // A hidden field with a bad value would block the form without saying why.
    el.querySelector("input").disabled = el.hidden;
  });
  choice.addEventListener("change", sync);
  sync();
  return group("Automatic start", on, more);
}
const readAutostart = (f) => (f.get("autostart") ? { order: Number(f.get("order")), delay_secs: Number(f.get("delay")) } : null);

async function settingsFields(vm, disk) {
  const [isos, node] = await Promise.all([api("/isos"), api("/node")]);
  const s = vm?.settings;
  return followFirmware([
    group("Machine",
      disk && presetField(node),
      field("Name", "name", { maxlength: 63, ...NAME, value: s?.name ?? "", autocomplete: "off" }),
      field("Processor", "cores", { type: "number", min: 1, max: 128, value: s?.cores ?? 2 }, `cores, of ${node.cores}`),
      field("Memory", "memory", { type: "number", min: 64, max: 1048576, value: s?.memory_mib ?? 2048 }, `MiB, of ${bytes(node.memory_total)}`)),
    disk && group("Disk", diskFields(32)),
    group("Startup",
      select("ISO image", "iso", [["", "None"], ...isos.map((i) => [i.name, i.name])], s?.iso ?? ""),
      select("Boot first from", "boot", [["disk", "Disk"], ["cdrom", "ISO image"]], s?.boot ?? "disk"),
      select("Firmware", "firmware", [...(node.uefi_supported ? [["uefi", "UEFI"]] : []), ["bios", "Legacy BIOS"]], s?.firmware ?? (node.uefi_supported ? "uefi" : "bios")),
      node.uefi_supported && [securityMark(vm?.security_fixed), securityFields(s, node.security, vm?.security_fixed)]),
    networkGroup(s?.networks ?? [{ mode: "user" }], vm?.macs ?? [], node.bridge_supported),
    autostartGroup(s?.autostart),
  ]);
}

function readSettings(f, old) {
  return {
    name: f.get("name"), cores: Number(f.get("cores")), memory_mib: Number(f.get("memory")),
    iso: f.get("iso") || null, boot: f.get("boot"), firmware: f.get("firmware"),
    networks: readCards(f), autostart: readAutostart(f), ...readSecurity(f, old),
  };
}

const diskFields = (size) => [
  field("Size", "size", { type: "number", min: 1, max: 16384, value: size }, "GiB"),
  select("Bus", "bus", [["virtio", "VirtIO, fastest"], ["sata", "SATA, most compatible"]], "virtio")];
const readDisk = (f) => ({ size_gib: Number(f.get("size")), bus: f.get("bus") });
const post = (path, body) => run(path, { method: "POST", body });

const newVm = () => attempt((async () => openDialog("New machine", await settingsFields(null, true), "Create", (f) =>
  post("/vms", { settings: readSettings(f), disks: [readDisk(f)] }), { wide: true }))());
const saveVm = (vm, settings) => run(`/vms/${vm.id}`, { method: "PUT", body: settings });
/** While it runs, only its automatic start can be changed. */
const editVm = (vm) => (vm.status === "stopped"
  ? attempt((async () => openDialog(`Settings of ${vm.settings.name}`, await settingsFields(vm), "Save", (f) => saveVm(vm, readSettings(f, vm.settings)), { wide: true }))())
  : openDialog(`Settings of ${vm.settings.name}`, [h("p", { class: "muted" }, "Shut the machine down to change the rest."), autostartGroup(vm.settings.autostart)],
    "Save", (f) => saveVm(vm, { ...vm.settings, autostart: readAutostart(f) })));

const deleteVm = (vm) => openDialog(`Delete ${vm.settings.name}`, [
  h("p", {}, "The machine, all its disks and its snapshots will be deleted. This cannot be undone."),
  field(`Type ${vm.settings.name} to confirm`, "confirm", { autocomplete: "off" }),
], "Delete permanently", async (f) => {
  if (f.get("confirm") !== vm.settings.name) throw new Error("The name does not match");
  await run(`/vms/${vm.id}`, { method: "DELETE" });
  if (location.hash === `#/vm/${vm.id}`) go("#/");
}, { danger: true });

// ---- Backups ----

const backUp = (vm) => attempt(post(`/vms/${vm.id}/backups`));
const progress = (b) => (b.total ? Math.min(99, (b.done / b.total) * 100) : 0);
const checked = (b) => (!b.verified ? state("stopped", "Not verified") : b.verified.damaged ? state("failed", "Damaged") : state("running", "Verified"));
const restore = (b) => openDialog(`Restore ${b.name}`, [
  h("p", {}, `A new machine is created as it was on ${date(b.created)}. No existing machine is changed.`),
  field("Machine ID", "id", { type: "number", min: 100, max: 999999, required: false, placeholder: "Automatic" }),
  select("Network address", "address", [["", "The one it had"], ["new", "A new one"]], ""),
  h("p", { class: "muted" }, "Many systems lose their network with a new address. With the same one, the copy and the original cannot run at once on a bridge."),
  restoreNote(b),
], "Restore", (f) => post(`/backups/${b.id}/restore`, { id: f.get("id") ? Number(f.get("id")) : null, new_address: f.get("address") === "new" }));
const backupMenu = (b) => [
  { label: "Restore…", icon: "reset", enabled: everywhere("operator"), run: () => restore(b) },
  { label: "Verify again", icon: "search", enabled: can("operator"), run: () => attempt(post(`/backups/${b.id}/verify`)) },
  { label: "Delete…", icon: "trash", danger: true, enabled: can("administrator"), run: () => ask("Delete backup", `The copy of ${b.name} from ${date(b.created)} is deleted for good. Other backups are not affected.`, "Delete", () => run(`/backups/${b.id}`, { method: "DELETE" })) },
];

function backupsPage() {
  const detail = h("p", { class: "muted" }), notes = h("ul", { class: "notes" }), rule = h("span", { class: "grow" });
  const every = (n) => (n === 24 ? "every day" : n % 24 === 0 ? `every ${n / 24} days` : `every ${plural(n, "hour")}`);
  const edit = () => openDialog("Automatic backups", [
    select("Back up", "every", [["", "Never"], [6, "Every 6 hours"], [12, "Every 12 hours"], [24, "Every day"], [168, "Every week"]].concat([null, 6, 12, 24, 168].includes(S.backups.policy.every_hours) ? [] : [[S.backups.policy.every_hours, every(S.backups.policy.every_hours)]]), S.backups.policy.every_hours ?? ""),
    field("Keep", "keep", { type: "number", min: 1, max: 1000, value: S.backups.policy.keep }, "copies of each machine"),
    h("p", { class: "muted" }, "Applies to every machine. Only verified copies count, and the ones you make by hand are never deleted automatically."),
  ], "Save", (f) => run("/backups/policy", { method: "PUT", body: { every_hours: f.get("every") ? Number(f.get("every")) : null, keep: Number(f.get("keep")) } }));
  const list = table({
    label: "Backups", id: (b) => b.id, menu: backupMenu,
    columns: [
      { id: "name", label: "Machine", value: (b) => b.name, sig: (b) => `${nameOf(b.vm)}`, cell: (b) => (nameOf(b.vm) ? h("a", { href: `#/vm/${b.vm}` }, b.name) : `${b.name} (deleted)`) },
      { id: "created", label: "Made", value: (b) => b.created, cell: (b) => date(b.created) },
      { id: "state", label: "State", value: (b) => (!b.verified ? 1 : b.verified.damaged ? 2 : 0), cell: checked },
      { id: "kind", label: "Kind", hide: "medium", value: (b) => (b.automatic ? "Automatic" : "Manual") },
      { id: "size", label: "Disks", num: true, hide: "medium", value: (b) => b.size, cell: (b) => bytes(b.size) },
      { id: "read", label: "Data", num: true, hide: "narrow", value: (b) => b.read, cell: (b) => bytes(b.read) },
      { id: "added", label: "Space added", num: true, hide: "narrow", value: (b) => b.added, cell: (b) => (b.added === null ? "" : bytes(b.added)) },
      { id: "more", label: "", value: () => 0, cell: (b) => menuButton(() => backupMenu(b), `Actions for ${b.id}`) },
    ],
    empty: () => h("p", {}, "There are no backups yet. Open a machine to make its first one."),
  });
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Backups"), detail)), notes,
      h("div", { class: "bar" }, h("h2", {}, "Automatic"), rule, everywhere("administrator") && btn("Change", edit, "plain")), list.el],
    update() {
      const b = S.backups;
      detail.textContent = b.error ? "Not available" : b.location ? `Stored in ${b.location}` : "Of the machines you can use";
      const warnings = b.error ? [b.error] : [
        ...(b.beside_machines ? ["The backups are in the same folder as the machines, so a broken drive would take both. Choose another drive with --backup-dir."] : []),
        ...b.unreadable.map((id) => `The record of backup ${id} cannot be read. Nothing is cleaned up until it is deleted.`)];
      if (notes.dataset.key !== warnings.join()) { notes.dataset.key = warnings.join(); notes.replaceChildren(...warnings.map((w) => h("li", {}, w))); }
      rule.textContent = b.policy.every_hours ? `Every machine, ${every(b.policy.every_hours)}, keeping ${b.policy.keep}` : "Off";
      list.set(b.items);
    },
  };
}

// ---- What can be done with a machine: the same list feeds buttons, menus and search ----

const power = (vm, action) => post(`/vms/${vm.id}/power/${action}`);
const forceStop = (vms) => ask(`Force stop ${vms.length === 1 ? vms[0].settings.name : plural(vms.length, "machine")}`,
  "This is like cutting the power: anything unsaved is lost.", "Force stop", () => each(vms, "stop"));
/** Runs on all of them even if one fails, and then reports every failure. */
async function each(vms, action) {
  const done = await Promise.allSettled(vms.map((v) => power(v, action)));
  const bad = done.map((r, i) => r.reason && `${vms[i].settings.name}: ${r.reason.message}`).filter(Boolean);
  if (bad.length) throw new Error(bad.join(". "));
}

/** The guest was asked to shut down and has not finished. */
const leaving = (vm) => vm.status !== "stopped" && S.tasks.some((t) => t.vm === vm.id && t.state === "running" && t.action === "shut down");
/** Its automatic start has not come yet, or failed and will be tried again. */
const waiting = (vm) => vm.waiting && vm.status === "stopped";
const vmLabel = (vm) => moveLabel(vm) ?? (vm.template ? state("stopped", "Template") : waiting(vm) ? state("busy", "Waiting to start") : leaving(vm) ? state("busy", "Shutting down") : vmState(vm.status));

function actions(vm) {
  const live = vm.status !== "stopped", off = !live && !vm.template, paused = vm.status === "paused";
  return allow({
    start: paused ? { label: "Resume", icon: "play", run: () => attempt(power(vm, "resume")) }
      : { label: "Start", icon: "play", enabled: off, run: () => attempt(power(vm, "start")) },
    shutdown: { label: "Shut down", icon: "power", enabled: live && !paused && !leaving(vm), run: () => attempt(power(vm, "shutdown")) },
    pause: { label: "Pause", icon: "pause", enabled: vm.status === "running", run: () => attempt(power(vm, "pause")) },
    reset: { label: "Reset", icon: "reset", enabled: live, run: () => attempt(power(vm, "reset")) },
    stop: waiting(vm) ? { label: "Cancel automatic start", icon: "stop", run: () => attempt(power(vm, "stop")) }
      : { label: "Force stop…", icon: "stop", enabled: live, danger: true, run: () => forceStop([vm]) },
    backup: vm.backup ? { label: "Cancel backup", icon: "stop", run: () => attempt(api(`/vms/${vm.id}/backups/cancel`, { method: "POST" })) }
      : { label: "Back up now", icon: "save", enabled: vm.disks.length > 0, run: () => backUp(vm) },
    ...(everywhere("administrator") && { migrate: migrateAction(vm) }),
    edit: { label: "Settings…", icon: "edit", enabled: !vm.template, run: () => editVm(vm) },
    ...(vm.security_fixed && vm.settings.firmware === "uefi" && { security: { label: "Firmware security…", icon: "edit", enabled: off && !vm.backup && !vm.clone, run: () => editSecurity(vm, S.node) } }),
    ...templateActions(vm),
    remove: { label: "Delete…", icon: "trash", enabled: !live, danger: true, run: () => deleteVm(vm) },
  });
}
function vmMenu(vm) {
  const a = actions(vm);
  return [{ label: "Open", icon: "open", run: () => go(`#/vm/${vm.id}`) }, null, a.start, a.shutdown, a.pause, a.reset, a.stop, null, a.clone, a.linked, a.template, null, a.backup, a.migrate, a.guest, a.edit, a.security, a.remove].filter((x) => x !== undefined);
}

// ---- Pages. Each one returns { el, update, stop } ----

const header = (title, detail, ...tools) => h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, title), detail), h("div", { class: "tools" }, tools));
const usage = (percent, text) => [h("span", {}, text), meter(percent)];

function nodePage() {
  const title = h("h1"), detail = h("p", { class: "muted" });
  const cpu = chart("Processor"), memory = chart("Memory");
  const selected = new Set();
  const filter = h("input", { type: "search", placeholder: "Filter", "aria-label": "Filter machines", oninput: () => draw() });
  const bulk = h("div", { class: "bulk", hidden: true });
  const count = h("span", { class: "muted" });
  const chosen = () => S.vms.filter((v) => selected.has(v.id));
  const recent = (v) => S.history?.vms[v.id]?.cpu ?? [];

  const list = table({
    label: "Machines", id: (v) => v.id, sort: "id", selected, onselect: tools, menu: vmMenu, open: (v) => go(`#/vm/${v.id}`),
    columns: [
      { id: "name", label: "Name", value: (v) => v.settings.name, cell: (v) => h("a", { href: `#/vm/${v.id}` }, v.settings.name) },
      { id: "id", label: "ID", num: true, value: (v) => v.id },
      { id: "status", label: "State", value: (v) => statusName(v.status), sig: (v) => `${v.status} ${v.template} ${waiting(v)} ${leaving(v)} ${Boolean(v.clone)} ${v.migration?.stage} ${v.migration?.decide} ${moveProgress(v)} ${v.backup ?? v.clone ? Math.round(progress(v.backup ?? v.clone)) : ""}`, cell: (v) => (v.backup ?? v.clone ? [vmLabel(v), h("span", { class: "muted" }, ` ${v.backup ? "backing up" : "copying"} ${pct(progress(v.backup ?? v.clone))}`)] : [vmLabel(v), h("span", { class: "muted" }, ` ${moveProgress(v)}`)]) },
      { id: "cpu", label: "Processor", value: (v) => (v.status === "stopped" ? -1 : v.cpu_percent), hide: "narrow", sig: (v) => (v.status === "stopped" ? "" : `${recent(v)}`),
        cell: (v) => (v.status === "stopped" ? "" : h("span", { class: "use" }, spark(recent(v)), h("span", {}, pct(v.cpu_percent)))) },
      { id: "cores", label: "Cores", num: true, hide: "medium", value: (v) => v.settings.cores },
      { id: "memory", label: "Memory", hide: "narrow", value: (v) => v.settings.memory_mib, sig: (v) => `${v.status === "stopped"} ${Math.round(vmMemory(v))} ${v.settings.memory_mib}`,
        cell: (v) => h("span", { class: "use" }, v.status === "stopped" ? h("span", {}, mib(v.settings.memory_mib)) : usage(vmMemory(v), `${bytes(v.memory_used)} of ${mib(v.settings.memory_mib)}`)) },
      { id: "disk", label: "Disk", num: true, hide: "medium", value: (v) => v.disks.reduce((n, d) => n + d.size_gib, 0), cell: (v) => (v.disks.length ? `${v.disks.reduce((n, d) => n + d.size_gib, 0)} GiB` : "–") },
      { id: "network", label: "Network", hide: "wide", value: (v) => networks(v.settings) },
      { id: "uptime", label: "Uptime", num: true, hide: "medium", value: (v) => (v.started ? Date.now() / 1000 - v.started : 0), sig: (v) => (v.started ? Math.floor((Date.now() / 1000 - v.started) / 60) : ""), cell: (v) => (v.started ? minutes(v.started) : "") },
      { id: "more", label: "", value: () => 0, cell: (v) => menuButton(() => vmMenu(S.vms.find((x) => x.id === v.id) ?? v), `Actions for ${v.settings.name}`) },
    ],
    empty: () => S.vms.length ? h("p", {}, "No machine matches the filter.")
      : [h("p", {}, "There are no machines on this node yet."), everywhere("administrator") && btn("New machine", newVm)].filter(Boolean),
  });

  function tools() {
    const vms = chosen();
    bulk.hidden = !vms.length;
    const some = (test) => vms.filter(test);
    const act = (label, targets, fn) => btn(label, () => fn(targets), "", { disabled: !targets.length || !can("operator") });
    bulk.replaceChildren(h("span", {}, `${vms.length} selected`),
      act("Start", some((v) => v.status === "stopped" && !v.template), (t) => attempt(each(t, "start"))),
      act("Shut down", some((v) => v.status === "running"), (t) => attempt(each(t, "shutdown"))),
      act("Force stop", some((v) => v.status !== "stopped"), forceStop),
      btn("Clear", () => { selected.clear(); draw(); }, "plain"));
  }
  let key = "";
  function draw() {
    const words = filter.value.toLowerCase().split(/\s+/).filter(Boolean);
    const vms = S.vms.filter((v) => words.every((w) => `${v.id} ${v.settings.name} ${statusName(v.status)} ${networks(v.settings)}`.toLowerCase().includes(w)));
    for (const id of selected) if (!vms.some((v) => v.id === id)) selected.delete(id);
    count.textContent = vms.length === S.vms.length ? plural(vms.length, "machine") : `${vms.length} of ${S.vms.length}`;
    list.set(vms);
    const now = JSON.stringify(chosen().map((v) => [v.id, v.status]));
    if (now !== key) { key = now; tools(); }
  }
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, title, detail), h("div", { class: "tools" }, everywhere("administrator") && btn([icon("plus"), "New machine"], newVm, "primary"))),
      h("div", { class: "charts", hidden: !everywhere() }, cpu.el, memory.el),
      h("div", { class: "bar" }, h("h2", {}, "Machines"), count, h("span", { class: "grow" }), filter), bulk, list.el],
    update() {
      const n = S.node, past = S.history;
      title.textContent = n.hostname ?? "This node";
      detail.textContent = `${n.os ?? ""}, up ${duration(n.uptime)}, Oxhive ${n.version}`;
      // Limited users do not get the load of the node.
      if (everywhere()) cpu.set(past.node.cpu, past.interval, n.cpu_percent, `of ${plural(n.cores, "core")}`);
      if (everywhere()) memory.set(past.node.memory, past.interval, (n.memory_used / n.memory_total) * 100, `${bytes(n.memory_used)} of ${bytes(n.memory_total)}`);
      draw();
    },
  };
}

const minutes = (started) => { const s = Date.now() / 1000 - started; return s < 60 ? "< 1m" : duration(s).replace(/ \d+s$/, ""); };
const network = (n) => (n.mode === "bridge" ? `Bridge ${n.bridge}` : "NAT");
const networks = (s) => [...new Set(s.networks.map(network))].join(", ") || "Not connected";
const startRule = (a) => `Order ${a.order}${a.delay_secs ? `, then a ${duration(a.delay_secs)} wait` : ""}`;

function vmPage(id) {
  const title = h("h1"), status = h("span"), tools = h("div", { class: "tools" });
  const con = can("operator") ? createConsole(id) : { el: h("section", { class: "console" }, h("div", { class: "screen" }, "Your role does not include the console")), setRunning() {}, stop() {} };
  const cpu = chart("Processor"), memory = chart("Memory");
  const copies = h("section", { class: "panel" });
  let copiesKey = "";
  const move = movePanel();
  const hardware = h("section", { class: "panel" }), disks = h("section", { class: "panel" }), snaps = h("section", { class: "panel" });
  let last = "", snapKey = "", list = [], links = null, linkKey = "";
  const find = () => S.vms.find((v) => v.id === id);
  const panel = (title, action) => h("header", {}, h("h2", {}, title), action);
  const lines = (pairs) => h("dl", {}, pairs.map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v))));

  function draw(vm) {
    const s = vm.settings, off = vm.status === "stopped" && !vm.template, a = actions(vm);
    const main = vm.template ? a.linked : off || vm.status === "paused" ? a.start : leaving(vm) ? a.stop : a.shutdown;
    const button = (x, kind = "") => btn([icon(x.icon), x.label], x.run, kind, { disabled: x.enabled === false });
    title.textContent = s.name;
    status.replaceChildren(vmLabel(vm));
    tools.replaceChildren(button(main, off || vm.status === "paused" ? "primary" : ""), menuButton(() => vmMenu(find() ?? vm).slice(2)));
    hardware.replaceChildren(panel("Hardware", btn("Edit", () => editVm(vm), "plain", { disabled: vm.template || !can("administrator"), title: vm.template ? "Turn it back into a machine to edit it" : null })), lines([
      ["Processor", plural(s.cores, "core")], ["Memory", mib(s.memory_mib)], ["Firmware", s.firmware === "uefi" ? "UEFI" : "Legacy BIOS"], ...securityLines(vm),
      ["ISO image", s.iso ?? "None"], ["Boots from", s.boot === "disk" ? "Disk" : "ISO image"], ["Automatic start", s.autostart ? startRule(s.autostart) : "No"],
      ...(s.networks.length ? [] : [["Network", networks(s)]]),
      ...s.networks.flatMap((c, i) => [
        [s.networks.length > 1 ? `Network card ${i + 1}` : "Network", [network(c), h("small", { class: "num" }, vm.macs[i])]],
        ...(c.forwards ?? []).map((f) => [`Port ${f.host}`, `to ${f.guest} in the machine`])]),
      ...guestLines(vm, links, nameOf),
    ]));
    const add = () => openDialog("Add disk", diskFields(16), "Add", (f) => post(`/vms/${id}/disks`, readDisk(f)));
    const grow = (d, i) => openDialog(`Grow disk ${i}`, [h("p", {}, "Afterwards, grow the partition from inside the machine."),
      field("New size", "size", { type: "number", min: d.size_gib + 1, max: 16384, value: d.size_gib + 10 }, "GiB")], "Grow",
    (f) => post(`/vms/${id}/disks/${i}/resize`, { size_gib: Number(f.get("size")) }));
    disks.replaceChildren(panel("Disks", btn("Add", add, "plain", { disabled: !off || vm.disks.length >= 5 || !can("administrator"), title: off ? null : vm.template ? "Turn it back into a machine to change its disks" : "Shut the machine down to change its disks" })),
      vm.disks.length ? h("ul", {}, vm.disks.map((d, i) => h("li", {}, h("span", { class: "grow" }, `Disk ${i}`, h("small", {}, d.bus === "sata" ? "SATA" : "VirtIO")), h("span", { class: "num" }, `${d.size_gib} GiB`),
        btn("Grow", () => grow(d, i), "plain", { disabled: !off || !can("administrator") })))) : h("p", { class: "muted" }, "No disks"));
  }

  function drawCopies(vm) {
    const mine = S.backups.items.filter((b) => b.vm === id), b = vm.backup;
    const key = JSON.stringify([b, mine.map((x) => [x.id, x.verified]), vm.disks.length]);
    if (key === copiesKey) return;
    const focused = copies.contains(document.activeElement);
    copiesKey = key;
    const x = actions(vm).backup;
    copies.replaceChildren(panel("Backups", btn(b ? "Cancel" : "Back up now", x.run, "plain", { disabled: x.enabled === false })),
      ...(b ? [h("p", { class: "use" }, ...usage(progress(b), b.total ? `${bytes(b.done)} of ${bytes(b.total)}` : "Preparing"))] : []),
      mine.length ? h("ul", {}, mine.slice(0, 6).map((c) => h("li", {}, h("span", { class: "grow" }, date(c.created), h("small", {}, checked(c))), menuButton(() => backupMenu(c), `Actions for ${c.id}`))))
        : b ? "" : h("p", { class: "muted" }, "None yet"),
      mine.length > 6 ? h("p", {}, h("a", { href: "#/backups" }, `All ${mine.length}`)) : "");
    if (focused) copies.querySelector("button")?.focus();
  }

  function drawSnaps(vm) {
    const off = vm.status === "stopped" && !vm.template;
    const add = () => openDialog("Take snapshot", field("Name", "name", { maxlength: 40, ...NAME, placeholder: "before-upgrade", autocomplete: "off" }), "Take", (f) => post(`/vms/${id}/snapshots`, { name: f.get("name") }));
    const items = (x) => {
      const url = `/vms/${id}/snapshots/${encodeURIComponent(x.name)}`;
      return [
        { label: off || vm.template ? "Restore…" : "Restore (shut down first)", icon: "reset", enabled: off && can("operator"), run: () => ask(`Restore ${x.name}`, `The disks return to that point and everything written since then is lost.${snapshotNote(vm)}`, "Restore", () => post(`${url}/rollback`)) },
        { label: "Delete…", icon: "trash", danger: true, enabled: !vm.template && can("operator"), run: () => ask(`Delete ${x.name}`, "Only the snapshot is deleted: the current disks do not change.", "Delete", () => run(url, { method: "DELETE" })) },
      ];
    };
    snaps.replaceChildren(panel("Snapshots", btn("Take", add, "plain", { disabled: !vm.disks.length || vm.template || !can("operator") })),
      list.length ? h("ul", {}, list.map((x) => h("li", {}, h("span", { class: "grow" }, x.name, h("small", {}, date(x.created))), menuButton(() => items(x), `Actions for ${x.name}`))))
        : h("p", { class: "muted" }, "None yet"));
  }

  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("div", { class: "line" }, title, status), h("p", { class: "muted" }, `Machine ${id}`)), tools),
      h("div", { class: "detail" }, con.el, h("aside", {}, move.el, cpu.el, memory.el, hardware, disks, snaps, copies))],
    stop: con.stop,
    async update() {
      const vm = find();
      if (!vm) { go("#/"); return; }
      const off = vm.status === "stopped", past = S.history?.vms[id] ?? { cpu: [], memory: [] };
      con.setRunning(!off);
      cpu.set(past.cpu, S.history.interval, off ? null : vm.cpu_percent, `of ${plural(vm.settings.cores, "core")}`);
      memory.set(past.memory, S.history.interval, off ? null : vmMemory(vm), off ? mib(vm.settings.memory_mib) : `${bytes(vm.memory_used)} of ${mib(vm.settings.memory_mib)}`);
      // Interactive parts are redrawn only if something changed, so focus is not lost.
      // The machines there are decide the links.
      const among = `${S.vms.map((v) => v.id)}`;
      if (among !== linkKey) { linkKey = among; links = await api(`/vms/${id}/links`).catch(() => { linkKey = ""; return links; }); }
      const key = JSON.stringify([vm.status, vm.settings, vm.macs, vm.disks, waiting(vm), leaving(vm), vm.template, vm.guest, Boolean(vm.clone), links, vm.tpm_lost, vm.migration?.stage, vm.migration?.decide, vm.security_fixed]);
      if (key !== last) { last = key; draw(vm); }
      drawCopies(vm);
      move.update(vm);
      const tasks = S.tasks.filter((t) => t.vm === id && t.state !== "running").length ? S.tasks.find((t) => t.vm === id && t.state !== "running").id : 0;
      const now = `${key} ${tasks}`;
      if (now === snapKey) return;
      snapKey = now;
      list = vm.disks.length ? await api(`/vms/${id}/snapshots`).catch(() => { snapKey = ""; return list; }) : [];
      drawSnaps(vm);
    },
  };
}

function isosPage() {
  const input = h("input", { type: "file", accept: ".iso", hidden: true, onchange: () => { if (input.files[0]) upload(input.files[0]); input.value = ""; } });
  const progress = h("div", { class: "bulk", role: "status", hidden: true });
  const pick = btn([icon("plus"), "Upload ISO"], () => input.click(), "primary", { hidden: !everywhere("administrator") });
  let isos = [];
  const used = (name) => S.vms.filter((v) => v.settings.iso === name).map((v) => v.settings.name).join(", ");
  const remove = (i) => ask(`Delete ${i.name}`, "The file is deleted from this node.", "Delete", async () => { await api(`/isos/${encodeURIComponent(i.name)}`, { method: "DELETE" }); await load(); });
  const list = table({
    label: "ISO images", id: (i) => i.name, sort: "name",
    columns: [
      { id: "name", label: "Name", value: (i) => i.name },
      { id: "used", label: "Used by", hide: "narrow", value: (i) => used(i.name) },
      { id: "size", label: "Size", num: true, value: (i) => i.size, cell: (i) => bytes(i.size) },
      { id: "act", label: "", value: () => 0, cell: (i) => everywhere("administrator") && btn("Delete", () => remove(i), "plain") },
    ],
    empty: () => h("p", {}, everywhere("administrator") ? "Upload the ISO of the system you want to install, or drop it here." : "There are no ISO images yet."),
  });
  const load = async () => { isos = await api("/isos"); list.set(isos); };

  // XMLHttpRequest because fetch does not report upload progress.
  function upload(file) {
    const name = file.name.replace(/[^A-Za-z0-9._-]+/g, "_").replace(/^[^A-Za-z0-9]+/, "");
    const x = new XMLHttpRequest();
    const text = h("span", {}, `Uploading ${name}`), cancel = btn("Cancel", () => x.abort(), "plain");
    const bar = h("span");
    x.open("PUT", `/api/isos/${encodeURIComponent(name)}`);
    x.setRequestHeader("x-oxhive", "1");
    x.upload.onprogress = (e) => { const p = (e.loaded / e.total) * 100; text.textContent = `Uploading ${name}, ${pct(p)} of ${bytes(e.total)}`; bar.replaceChildren(meter(p)); };
    x.onloadend = () => {
      pick.disabled = false;
      progress.hidden = true;
      if (x.status !== 201 && x.status !== 0) {
        let m = "the upload was interrupted";
        try { m = JSON.parse(x.responseText).error; } catch { /* no response */ }
        fail(new Error(`${name}: ${m}`));
      }
      attempt(load());
    };
    x.onerror = () => fail(new Error(`${name}: the upload was interrupted`));
    pick.disabled = true;
    progress.hidden = false;
    progress.replaceChildren(text, bar, h("span", { class: "grow" }), cancel);
    x.send(file);
  }
  const zone = h("div", { class: "zone", ondragover: (e) => e.preventDefault(), ondrop: (e) => {
    e.preventDefault();
    const f = e.dataTransfer.files[0];
    if (f && !pick.disabled && !pick.hidden) f.name.toLowerCase().endsWith(".iso") ? upload(f) : fail(new Error(`${f.name} is not an ISO image`));
  } }, progress, list.el);
  let first = true;
  return {
    el: [header("ISO images", h("p", { class: "muted" }, "Installation discs stored on this node"), input, pick), zone],
    async update() { if (first) { first = false; await load(); } else list.set(isos); },
  };
}

const missing = (title, text, command) => h("div", { class: "missing" }, h("h2", {}, title), h("p", {}, text), command && h("pre", {}, command));

function clusterPage() {
  const title = h("p", { class: "muted" }), notes = h("ul", { class: "notes" }), out = h("div");
  let shown = "";
  const nameOfNode = (id) => S.cluster.data?.nodes.find((n) => n.id === id)?.name ?? String(id);
  const maintain = (n) => {
    const change = () => run(`/cluster/nodes/${n.id}/maintenance`, { method: "PUT", body: { active: !n.maintenance } });
    n.maintenance ? attempt(change()) : ask(`Put ${n.name} in maintenance`, "It receives no new machines. The ones it is running stay where they are.", "Start maintenance", change);
  };
  const nodes = table({
    label: "Nodes", id: (n) => n.id, sort: "name",
    columns: [
      { id: "name", label: "Node", value: (n) => n.name },
      { id: "role", label: "Role", value: (n) => (n.id === S.cluster.data.leader ? "Leader" : n.voter ? "Voter" : "Does not vote yet") },
      { id: "state", label: "Maintenance", value: (n) => (n.maintenance ? "Yes" : "No"), cell: (n) => (n.maintenance ? state("paused", "In maintenance") : "No") },
      { id: "address", label: "Address", hide: "narrow", value: (n) => n.address },
      { id: "domain", label: "Failure domain", hide: "medium", value: (n) => n.domain },
      { id: "cpus", label: "Cores", num: true, hide: "medium", value: (n) => n.capacity.cpus },
      { id: "memory", label: "Memory", num: true, hide: "narrow", value: (n) => n.capacity.memory_mib, cell: (n) => mib(n.capacity.memory_mib) },
      { id: "act", label: "", value: () => 0, sig: (n) => n.maintenance, cell: (n) => everywhere("administrator") && btn(n.maintenance ? "End maintenance" : "Maintenance…", () => maintain(n), "plain") },
    ],
    empty: () => h("p", {}, "No nodes"),
  });
  const leases = table({
    label: "Leases", id: (l) => l.vm, sort: "vm",
    columns: [{ id: "vm", label: "Machine", value: (l) => l.vm }, { id: "node", label: "Held by", value: (l) => nameOfNode(l.node) }, { id: "epoch", label: "Epoch", num: true, value: (l) => l.epoch }],
    empty: () => h("p", {}, "No machine is protected by the cluster yet."),
  });
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Cluster"), title)), notes, out],
    update() {
      const c = S.cluster, d = c.data;
      const kind = c.state;
      if (kind !== shown) {
        shown = kind;
        out.replaceChildren(...(kind === "ok" ? [h("div", { class: "bar" }, h("h2", {}, "Nodes")), nodes.el, h("div", { class: "bar" }, h("h2", {}, "Leases")), leases.el]
          : kind === "absent" ? [missing("This node works on its own", "To join several nodes, start the cluster module on this machine. Everything else keeps working without it.", "oxhive-cluster init --name NAME --address HOST:8700 --memory-mib MIB\noxhive-cluster serve")]
            : [missing("The cluster module is not answering", "The machines on this node are not affected.")]));
      }
      title.textContent = kind === "ok" ? `${d.quorum ? "Has quorum" : "No quorum"}, ${plural(d.nodes.length, "node")}, tolerates ${plural(d.failures_tolerated, "failure")}` : kind === "error" ? c.message : "Not configured";
      const warnings = d?.warnings ?? [];
      if (notes.dataset.key !== warnings.join()) { notes.dataset.key = warnings.join(); notes.replaceChildren(...warnings.map((w) => h("li", {}, w))); }
      if (kind === "ok") { nodes.set(d.nodes); leases.set(d.leases); }
    },
  };
}

const MODULE = { running: ["running", "Running"], starting: ["busy", "Starting"], backoff: ["busy", "Restarting"], failed: ["failed", "Failed"], stopping: ["busy", "Stopping"], stopped: ["stopped", "Stopped"] };
function modulesPage() {
  const out = h("div");
  let shown = "";
  const list = table({
    label: "Modules", id: (m) => m.name, sort: "name",
    columns: [
      { id: "name", label: "Module", value: (m) => m.name },
      { id: "state", label: "State", value: (m) => (MODULE[m.state] ?? ["", m.state])[1], sig: (m) => `${m.state} ${m.healthy}`, cell: (m) => (m.state === "running" && m.healthy === false ? state("busy", "Not answering") : state(...(MODULE[m.state] ?? ["busy", m.state]))) },
      { id: "restarts", label: "Restarts", num: true, value: (m) => m.restarts },
      { id: "since", label: "Since", hide: "narrow", value: (m) => m.since, cell: (m) => date(m.since) },
      { id: "pid", label: "Process", num: true, hide: "medium", value: (m) => m.pid ?? "–" },
      { id: "exit", label: "Last exit", hide: "medium", value: (m) => m.last_exit ?? "" },
    ],
    empty: () => h("p", {}, "The supervisor has no modules configured."),
  });
  return {
    el: [header("Modules", h("p", { class: "muted" }, "Each one is a separate process: if one fails, the rest keep working")), out],
    update() {
      const m = S.modules;
      if (m.state !== shown) {
        shown = m.state;
        out.replaceChildren(m.state === "ok" ? list.el : m.state === "absent"
          ? missing("The supervisor is not running", "Nobody restarts the modules if they fail. Machines and this console work all the same.")
          : missing("The supervisor is not answering", m.message));
      }
      if (m.state === "ok") list.set(m.data.modules);
    },
  };
}

// ---- Tasks, always at hand ----

const TASK = { running: ["busy", "In progress"], ok: ["running", "Done"], error: ["failed", "Failed"] };
const capital = (t) => t.charAt(0).toUpperCase() + t.slice(1);
const taskTable = () => table({
  label: "Tasks", id: (t) => t.id,
  columns: [
    { id: "state", label: "State", value: (t) => TASK[t.state][1], cell: (t) => state(...TASK[t.state]) },
    { id: "action", label: "Task", value: (t) => capital(t.action), sig: (t) => t.message ?? "", cell: (t) => [capital(t.action), t.message && h("span", { class: t.state === "error" ? "error" : "muted" }, ` ${t.message}`)] },
    { id: "vm", label: "Machine", value: (t) => (t.vm === null ? "" : nameOf(t.vm) ?? t.vm), cell: (t) => (t.vm === null ? "" : nameOf(t.vm) ? h("a", { href: `#/vm/${t.vm}` }, nameOf(t.vm)) : String(t.vm)) },
    { id: "user", label: "User", hide: "medium", value: (t) => t.user },
    { id: "started", label: "Started", num: true, hide: "narrow", value: (t) => t.started, cell: (t) => h("span", { title: date(t.started) }, Date.now() / 1000 - t.started < 43200 ? clock(t.started) : date(t.started)) },
    { id: "took", label: "Took", num: true, hide: "medium", value: (t) => (t.ended === null ? -1 : t.ended - t.started), cell: (t) => (t.ended === null ? "" : t.ended === t.started ? "< 1s" : duration(t.ended - t.started)) },
  ],
  empty: () => h("p", {}, "What you do on this node is listed here."),
});

const saved = (key, initial) => { try { return localStorage.getItem(key) ?? initial; } catch { return initial; } };
const save = (key, v) => { try { localStorage.setItem(key, v); } catch { /* private mode */ } };

function dock() {
  const list = taskTable(), latest = h("span", { class: "latest" });
  const toggle = h("button", { type: "button", class: "toggle", "aria-controls": "tasks" }, icon("down"), h("b", {}, "Tasks"), latest);
  const body = h("div", { id: "tasks" }, list.el);
  const el = h("section", { class: "dock", "aria-label": "Tasks" }, toggle, body);
  const set = (open) => { body.hidden = !open; toggle.setAttribute("aria-expanded", String(open)); save("tasks", open ? "open" : "closed"); };
  toggle.addEventListener("click", () => set(body.hidden));
  set(saved("tasks", innerWidth > 760 && innerHeight > 700 ? "open" : "closed") === "open");
  return { el, update() {
    list.set(S.tasks.slice(0, 60));
    const t = S.tasks[0];
    latest.replaceChildren(...(t ? [state(TASK[t.state][0], `${capital(t.action)}${t.vm === null ? "" : `, ${nameOf(t.vm) ?? t.vm}`}`)] : []));
  } };
}

// ---- Inventory ----

function sidebar() {
  const filter = h("input", { type: "search", placeholder: "Find a machine", "aria-label": "Find a machine", oninput: () => draw(true) });
  const node = h("a", { href: "#/" }), vms = h("ul");
  const place = (href, name, text) => h("li", {}, h("a", { href }, icon(name), h("span", { class: "grow" }, text), h("i", { class: "badge" })));
  const more = h("ul", {}, place("#/isos", "iso", "ISO images"), place("#/imports", "save", "Import"), place("#/backups", "save", "Backups"), place("#/cluster", "cluster", "Cluster"), place("#/modules", "module", "Modules"), place("#/nodes", "node", "Paired nodes"), place("#/alerts", "alert", "Alerts"), place("#/users", "user", "Users"));
  for (const [i, shown] of [[1, everywhere("administrator")], [3, everywhere()], [4, everywhere()], [5, everywhere()], [6, everywhere()], [7, everywhere("administrator")]]) more.children[i].hidden = !shown;
  let last = "";
  function draw(force) {
    const text = filter.value.trim().toLowerCase();
    const list = S.vms.filter((v) => `${v.settings.name} ${v.id}`.toLowerCase().includes(text)).sort((a, b) => a.settings.name.localeCompare(b.settings.name, "en", { numeric: true }));
    const key = JSON.stringify([S.node?.hostname, list.map((v) => [v.id, v.settings.name, v.status])]);
    if (key !== last || force) {
      last = key;
      const focused = vms.contains(document.activeElement) ? document.activeElement.getAttribute("href") : null;
      node.replaceChildren(icon("node"), h("span", { class: "grow" }, S.node?.hostname ?? "This node"));
      vms.replaceChildren(...(list.length ? list.map((v) => h("li", {}, h("a", { href: `#/vm/${v.id}`, title: `${v.settings.name}, ${statusName(v.status)}`,
        oncontextmenu: (e) => { e.preventDefault(); showMenu(e.clientX, e.clientY, vmMenu(S.vms.find((x) => x.id === v.id) ?? v), e.currentTarget); } },
      h("span", { class: `vm ${statusClass(v.status)}` }, icon("vm")), h("span", { class: "grow" }, v.settings.name), h("span", { class: "sr" }, statusName(v.status)))))
        : [h("li", { class: "muted" }, S.vms.length ? "No match" : "No machines")]));
      if (focused) vms.querySelector(`a[href="${focused}"]`)?.focus();
    }
    const [, imports, backups, cluster, modules, nodes, alerts, users] = [...more.querySelectorAll(".badge")];
    backups.hidden = !(S.backups.error || S.backups.unreadable.length || S.backups.items.some((b) => b.verified?.damaged));
    cluster.hidden = !(S.cluster.state === "error" || S.cluster.data?.quorum === false);
    modules.hidden = !(S.modules.state === "error" || S.modules.data?.modules.some((m) => m.state === "failed"));
    alerts.hidden = !everywhere() || !alarming(S.alerts);
    nodes.hidden = !S.nodes.moves.some((m) => m.decide);
    more.querySelector(".badge").hidden = imports.hidden = users.hidden = true;
    for (const a of el.querySelectorAll("a")) (a.getAttribute("href") === (location.hash || "#/")) ? a.setAttribute("aria-current", "page") : a.removeAttribute("aria-current");
  }
  const el = h("aside", { class: "side", id: "side" }, h("div", { class: "find" }, filter),
    h("nav", { "aria-label": "Inventory" }, h("ul", {}, h("li", {}, node, vms)), more));
  return { el, update: draw };
}

function commands() {
  const list = [
    ...(everywhere("administrator") ? [{ label: "New machine", hint: "Action", icon: "plus", run: newVm }, { label: "Import a machine", hint: "Go to", icon: "save", run: () => go("#/imports") }, { label: "Users", hint: "Go to", icon: "user", run: () => go("#/users") }] : []), { label: "All machines", hint: "Go to", icon: "node", run: () => go("#/") },
    { label: "ISO images", hint: "Go to", icon: "iso", run: () => go("#/isos") }, { label: "Backups", hint: "Go to", icon: "save", run: () => go("#/backups") }, ...(everywhere() ? [{ label: "Cluster", hint: "Go to", icon: "cluster", run: () => go("#/cluster") },
    { label: "Modules", hint: "Go to", icon: "module", run: () => go("#/modules") }, { label: "Paired nodes", hint: "Go to", icon: "node", run: () => go("#/nodes") }, { label: "Alerts", hint: "Go to", icon: "alert", run: () => go("#/alerts") }] : []), { label: "My account", hint: "Go to", icon: "user", run: () => go("#/account") }, { label: "Log out", hint: "Action", icon: "exit", run: logout }];
  const open = S.vms.map((v) => ({ label: v.settings.name, hint: `${statusName(v.status)}, ${v.id}`, icon: "vm", run: () => go(`#/vm/${v.id}`) }));
  const acts = S.vms.flatMap((v) => Object.values(actions(v)).filter((a) => a.enabled !== false).map((a) => ({ label: `${a.label.replace("…", "")} ${v.settings.name}`, hint: String(v.id), icon: a.icon, run: a.run })));
  return [...open, ...list, ...acts];
}

// ---- Shell and refresh ----

let shell = null, page = null, busy = false, again = false, slow = 0;

/** One refresh at a time; if asked during one, it runs again when that ends. */
async function refresh() {
  if (!shell) return;
  if (busy) { again = true; return; }
  busy = true;
  const mine = shell;
  try {
    const side = Date.now() - slow > 6000;
    if (side) slow = Date.now();
    const keys = ["node", "vms", "tasks", "history", ...(side && everywhere() ? ["cluster", "modules", "nodes", "alerts"] : [])];
    // Without the drive of the backups everything else keeps working.
    const extra = side ? api("/backups").catch((e) => ({ items: [], unreadable: [], policy: S.backups.policy, error: e.message })) : null;
    const got = await Promise.all(keys.map((k) => api(`/${k}`)));
    if (extra) S.backups = await extra;
    if (mine === shell) {
      keys.forEach((k, i) => { S[k] = got[i]; });
      shell.lost.hidden = true;
      shell.side.update();
      shell.dock.update();
      await page.update();
      page.shown = true;
      shell.main.classList.remove("loading");
    }
  } catch (e) {
    if (mine === shell && shell) shell.lost.hidden = !(e instanceof TypeError);
    if (!(e instanceof TypeError) && mine === shell) console.error(e);
  }
  busy = false;
  if (again) { again = false; refresh(); }
}

function route() {
  if (!shell) return;
  page?.stop?.();
  const hash = location.hash || "#/";
  const vm = /^#\/vm\/(\d+)$/.exec(hash);
  page = vm ? vmPage(Number(vm[1])) : hash === "#/isos" ? isosPage() : hash === "#/imports" && everywhere("administrator") ? importsPage() : hash === "#/backups" ? backupsPage() : hash === "#/cluster" && everywhere() ? clusterPage() : hash === "#/modules" && everywhere() ? modulesPage() : hash === "#/nodes" && everywhere() ? nodesPage(S) : hash === "#/alerts" && everywhere() ? alertsPage(S) : hash === "#/users" && everywhere("administrator") ? usersPage(S) : hash === "#/account" ? accountPage(S) : nodePage();
  shell.main.replaceChildren(...page.el);
  shell.main.scrollTop = 0;
  shell.el.classList.remove("open");
  if (!S.node) { shell.main.classList.add("loading"); refresh(); return; }
  shell.side.update();
  slow = 0;
  attempt(Promise.resolve(page.update())).then(refresh);
}

const logout = async () => { await api("/logout", { method: "POST" }).catch(() => {}); showLogin(); };

function start() {
  const side = sidebar(), tasks = dock(), main = h("main");
  const lost = h("div", { class: "lost", role: "alert", hidden: true }, "No connection to the server. Retrying. Your machines keep running.");
  const el = h("div", { class: "shell" }, h("div", { class: "top" },
    btn(icon("menu"), () => el.classList.toggle("open"), "square drawer", { "aria-label": "Inventory", "aria-controls": "side" }),
    h("a", { class: "brand", href: "#/" }, icon("hive"), "Oxhive"),
    h("button", { type: "button", class: "search", onclick: () => palette(commands) }, icon("search"), h("span", { class: "grow" }, "Search or run an action"), h("kbd", {}, "Ctrl K")),
    h("a", { class: "btn plain", href: "#/account", title: "My account" }, icon("user"), me().user), btn("Log out", logout, "plain")), side.el, h("div", { class: "center" }, lost, main, tasks.el));
  main.addEventListener("pointerdown", () => el.classList.remove("open"));
  shell = { el, side, dock: tasks, main, lost };
  root.replaceChildren(el);
  route();
}

function showLogin() {
  page?.stop?.();
  page = shell = null;
  // The next user may see less than this one.
  Object.assign(S, blank());
  document.querySelectorAll("dialog").forEach((d) => d.close());
  const error = h("p", { class: "error", role: "alert" });
  const code = field("Code", "code", { required: false, autocomplete: "one-time-code", maxlength: 24, title: "From your authenticator, or a recovery code" });
  code.hidden = true;
  const form = h("form", {
    onsubmit: async (e) => {
      e.preventDefault();
      const f = new FormData(form);
      try {
        await api("/login", { method: "POST", body: { user: f.get("user"), password: f.get("password"), code: f.get("code") } });
        await loadMe();
        start();
      } catch (err) {
        error.textContent = err.message;
        if (err.data?.second_factor) { code.hidden = false; code.querySelector("input").focus(); }
      }
    },
  }, h("h1", {}, icon("hive"), "Oxhive"), h("div", { class: "fields" },
    field("User", "user", { value: "admin", autocomplete: "username" }),
    field("Password", "password", { type: "password", autocomplete: "current-password", autofocus: true }), code),
  error, h("div", { class: "actions" }, h("button", { class: "btn primary" }, "Log in")));
  root.replaceChildren(h("div", { class: "login" }, form));
  form.querySelector("[type=password]").focus();
}

whenExpired(() => { if (shell || !root.hasChildNodes()) showLogin(); });
whenChanged(() => { slow = 0; refresh(); });
addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "k" && shell && !e.target.closest?.(".screen")) { e.preventDefault(); palette(commands); }
});
addEventListener("hashchange", route);
setInterval(() => { if (!document.hidden) refresh(); }, 2500);
document.addEventListener("visibilitychange", () => { if (!document.hidden) refresh(); });
loadMe().then(start, () => { if (!root.hasChildNodes()) showLogin(); });
