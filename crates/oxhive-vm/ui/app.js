// Oxhive console: inventory on the left, the selected object in the middle, tasks below.

import { api, ask, attempt, btn, bytes, clock, date, duration, fail, field, h, icon, mib, openDialog, pct, plural, run, select, state, statusClass, statusName, vmState, whenChanged, whenExpired } from "./lib.js";
import { chart, menuButton, meter, palette, showMenu, spark, table } from "./widgets.js";
import { createConsole } from "./console.js";
import { accountPage, allow, can, everywhere, limitTo, loadMe, me, usersPage } from "./users.js";
import { companyLogin, companyPage, sayEnding } from "./oidc.js";
import { alarming, alertsPage } from "./alerts.js";
import { auditPage } from "./audit.js";
import { migrateAction, moveLabel, movePanel, moveProgress, nodesPage } from "./migrate.js";
import { adopt, fleet, lastSeen, nodesTable, reached, waitingPage, whereItWent, whereabouts } from "./nodes.js";
import { cardLines, namedFields, networkNames, networksPage, readNamed } from "./networks.js";
import { guestAddress, guestWords, systemLines, trimAction } from "./guest.js";
import { guestLines, importsPage, templateActions } from "./templates.js";
import { canMove, diskMoveProgress, diskPlace, loadStorage, locationField, moveDisk, readLocation, readyStorage, storagePage, storageProblem } from "./storage.js";
import { editSecurity, followFirmware, presetField, readSecurity, securityFields, securityLines, securityMark, snapshotNote } from "./security.js";
import { backUp, backupMenu, backupsAlert, backupsPage, checked, copiesPage, progress } from "./backups.js";

const root = document.getElementById("app");
/** Last data received; every view draws from here. One of these for each node: a function that takes
 * an `S` is about that node, and `base` and `link` begin its requests and its addresses. */
const blank = () => ({ base: "", link: "#", home: "#/local", state: "ok", node: null, vms: [], tasks: [], history: null, backups: { items: [], unreadable: [], policy: {} }, cluster: { state: "absent" }, modules: { state: "absent" }, storage: [], alerts: { state: "absent" }, nodes: { nodes: [], moves: [] } });
const S = blank();
fleet.begin(S, blank);
const nameOf = (id, N = S) => N.vms.find((v) => v.id === id)?.settings.name;
/** Its name and, if there are several nodes, where it is. */
const fullName = (v) => `${v.settings.name}${fleet.several() ? ` on ${v.home.name}` : ""}`;
const vmMemory = (v) => (v.memory_used / (v.settings.memory_mib * 2 ** 20)) * 100;
const go = (hash) => { location.hash = hash; };

// ---- Machine settings ----

const NAME = { pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore" };
const group = (title, ...content) => h("fieldset", {}, h("legend", {}, title), content);

const MAX_CARDS = 8;
/** One network card. Every card repeats the same field names, so `readCards` gets them in order. */
function cardFields(card, mac, bridges, names, remove) {
  const mode = select("Connection", "net", [["user", "NAT"], ...(names.length || card.mode === "named" ? [["named", "Network"]] : []), ...(bridges ? [["bridge", "Bridge"]] : [])], card.mode);
  const forwards = field("Published ports", "forwards", {
    required: false, placeholder: "2222:22, 8000:80", pattern: "\\s*(\\d+:\\d+\\s*(,\\s*\\d+:\\d+\\s*)*)?", title: "host:guest pairs separated by commas",
    value: (card.forwards ?? []).map((f) => `${f.host}:${f.guest}`).join(", "),
  });
  const bridge = field("Bridge name", "bridge", { required: false, value: card.bridge ?? "" });
  const own = namedFields(card, names);
  const choice = mode.querySelector("select");
  const sync = () => { forwards.hidden = choice.value !== "user"; bridge.hidden = choice.value !== "bridge"; own.hidden = choice.value !== "named"; };
  choice.addEventListener("change", sync);
  sync();
  const title = h("span", { class: "grow" });
  const el = h("div", { class: "card", role: "group" }, h("div", { class: "line" }, title, h("span", { class: "muted num" }, mac ?? "New address"), btn("Remove", () => remove(el), "plain")),
    h("input", { type: "hidden", name: "slot", value: card.slot ?? "" }), mode, forwards, bridge, own);
  el.rename = (n) => { title.textContent = `Card ${n}`; el.setAttribute("aria-label", `Network card ${n}`); };
  return el;
}

function networkGroup(cards, macs, bridges, names) {
  const list = h("div", { class: "cards" }), none = h("p", { class: "muted" }, "Not connected");
  const add = btn("Add card", () => { list.append(make({ mode: "user" })); count(); list.lastChild.querySelector("select").focus(); });
  const make = (card, mac) => cardFields(card, mac, bridges, names, (el) => { el.remove(); count(); add.focus(); });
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
  if (mode === "named") return { ...card, ...readNamed(f, i) };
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

async function settingsFields(vm, disk, N = vm.home) {
  const [isos, node, names] = await Promise.all([api(`${N.base}/isos`), api(`${N.base}/node`), networkNames(N), disk && readyStorage(N)]);
  const s = vm?.settings;
  return followFirmware([
    group("Machine",
      disk && presetField(node),
      field("Name", "name", { maxlength: 63, ...NAME, value: s?.name ?? "", autocomplete: "off" }),
      field("Processor", "cores", { type: "number", min: 1, max: 128, value: s?.cores ?? 2 }, `cores, of ${node.cores}`),
      field("Memory", "memory", { type: "number", min: 64, max: 1048576, value: s?.memory_mib ?? 2048 }, `MiB, of ${bytes(node.memory_total)}`)),
    disk && group("Disk", diskFields(32, N)),
    group("Startup",
      select("ISO image", "iso", [["", "None"], ...isos.map((i) => [i.name, i.name])], s?.iso ?? ""),
      select("Boot first from", "boot", [["disk", "Disk"], ["cdrom", "ISO image"]], s?.boot ?? "disk"),
      select("Firmware", "firmware", [...(node.uefi_supported ? [["uefi", "UEFI"]] : []), ["bios", "Legacy BIOS"]], s?.firmware ?? (node.uefi_supported ? "uefi" : "bios")),
      node.uefi_supported && [securityMark(vm?.security_fixed), securityFields(s, node.security, vm?.security_fixed)]),
    networkGroup(s?.networks ?? [{ mode: "user" }], vm?.macs ?? [], node.bridge_supported, names),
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

const diskFields = (size, N) => [
  field("Size", "size", { type: "number", min: 1, max: 16384, value: size }, "GiB"),
  select("Bus", "bus", [["virtio", "VirtIO, fastest"], ["sata", "SATA, most compatible"]], "virtio"), locationField(N)];
const readDisk = (f) => ({ size_gib: Number(f.get("size")), bus: f.get("bus"), location: readLocation(f) });
const post = (path, body) => run(path, { method: "POST", body });

const newVm = (N) => attempt((async () => openDialog(fleet.several() ? `New machine on ${N.name}` : "New machine", await settingsFields(null, true, N), "Create", (f) =>
  post(`${N.base}/vms`, { settings: readSettings(f), disks: [readDisk(f)] }), { wide: true }))());
/** The nodes where a machine can be created now. */
const makers = () => fleet.list().filter((N) => reached(N) && limitTo(N.limit, () => everywhere("administrator")));
/** Asks where first, if there is more than one place. */
function chooseNode(e) {
  const r = e.currentTarget.getBoundingClientRect(), list = makers();
  if (list.length === 1) newVm(list[0]);
  else showMenu(r.right - 200, r.bottom + 4, list.map((N) => ({ label: `On ${N.name}…`, icon: "node", run: () => newVm(N) })), e.currentTarget);
}
const saveVm = (vm, settings) => run(vm.url, { method: "PUT", body: settings });
/** While it runs, only its automatic start can be changed. */
const editVm = (vm) => (vm.status === "stopped"
  ? attempt((async () => openDialog(`Settings of ${vm.settings.name}`, await settingsFields(vm), "Save", (f) => saveVm(vm, readSettings(f, vm.settings)), { wide: true }))())
  : openDialog(`Settings of ${vm.settings.name}`, [h("p", { class: "muted" }, "Shut the machine down to change the rest."), autostartGroup(vm.settings.autostart)],
    "Save", (f) => saveVm(vm, { ...vm.settings, autostart: readAutostart(f) })));

const deleteVm = (vm) => openDialog(`Delete ${fullName(vm)}`, [
  h("p", {}, "The machine, all its disks and its snapshots will be deleted. This cannot be undone."),
  field(`Type ${vm.settings.name} to confirm`, "confirm", { autocomplete: "off" }),
], "Delete permanently", async (f) => {
  if (f.get("confirm") !== vm.settings.name) throw new Error("The name does not match");
  await run(vm.url, { method: "DELETE" });
  if (location.hash === vm.href) go("#/");
}, { danger: true });

// ---- What can be done with a machine: the same list feeds buttons, menus and search ----

const power = (vm, action) => post(`${vm.url}/power/${action}`);
const forceStop = (vms) => ask(`Force stop ${vms.length === 1 ? fullName(vms[0]) : plural(vms.length, "machine")}`,
  "This is like cutting the power: anything unsaved is lost.", "Force stop", () => each(vms, "stop"));
/** Runs on all of them even if one fails, and then reports every failure. */
async function each(vms, action) {
  const done = await Promise.allSettled(vms.map((v) => power(v, action)));
  const bad = done.map((r, i) => r.reason && `${fullName(vms[i])}: ${r.reason.message}`).filter(Boolean);
  if (bad.length) throw new Error(bad.join(". "));
}

/** The guest was asked to shut down and has not finished. */
const leaving = (vm) => vm.status !== "stopped" && vm.home.tasks.some((t) => t.vm === vm.id && t.state === "running" && t.action === "shut down");
const returning = (vm) => vm.home.tasks.some((t) => t.vm === vm.id && t.state === "running" && t.action === "restart");
/** Its automatic start has not come yet, or failed and will be tried again. */
const waiting = (vm) => vm.waiting && vm.status === "stopped";
const vmLabel = (vm) => (!reached(vm.home) ? state("unknown", "Not reachable") : null) ?? moveLabel(vm) ?? (vm.template ? state("stopped", "Template") : waiting(vm) ? state("busy", "Waiting to start") : returning(vm) ? state("busy", "Restarting") : leaving(vm) ? state("busy", "Shutting down") : vm.problem ? state("failed", "Paused by an error") : vmState(vm.status));

function actions(vm) {
  const all = limitTo(vm.home.limit, () => actionsHere(vm));
  // What was known of it is not enough to do anything.
  if (!reached(vm.home)) for (const a of Object.values(all)) a.enabled = false;
  return all;
}
function actionsHere(vm) {
  const live = vm.status !== "stopped", off = !live && !vm.template, paused = vm.status === "paused";
  return allow({
    start: paused ? { label: "Resume", icon: "play", run: () => attempt(power(vm, "resume")) }
      : { label: "Start", icon: "play", enabled: off, run: () => attempt(power(vm, "start")) },
    shutdown: { label: "Shut down", icon: "power", enabled: live && !paused && !leaving(vm) && !returning(vm), run: () => attempt(power(vm, "shutdown")) },
    reboot: { label: "Restart", icon: "reset", enabled: live && !paused && !leaving(vm) && !returning(vm), run: () => attempt(power(vm, "reboot")) },
    pause: { label: "Pause", icon: "pause", enabled: vm.status === "running", run: () => attempt(power(vm, "pause")) },
    reset: { label: "Reset…", icon: "reset", enabled: live, danger: true, run: () => ask(`Reset ${vm.settings.name}`, "This is like pressing its reset button: anything unsaved is lost. \"Restart\" shuts it down first.", "Reset", () => power(vm, "reset")) },
    stop: waiting(vm) ? { label: "Cancel automatic start", icon: "stop", run: () => attempt(power(vm, "stop")) }
      : { label: "Force stop…", icon: "stop", enabled: live, danger: true, run: () => forceStop([vm]) },
    backup: vm.backup ? { label: "Cancel backup", icon: "stop", run: () => attempt(api(`${vm.url}/backups/cancel`, { method: "POST" })) }
      : { label: "Back up now", icon: "save", enabled: vm.disks.length > 0, run: () => backUp(vm) },
    trim: trimAction(vm),
    ...(everywhere("administrator") && { migrate: migrateAction(vm) }),
    edit: { label: "Settings…", icon: "edit", enabled: !vm.template, run: () => editVm(vm) },
    ...(vm.security_fixed && vm.settings.firmware === "uefi" && { security: { label: "Firmware security…", icon: "edit", enabled: off && !vm.backup && !vm.clone, run: () => editSecurity(vm, vm.home.node) } }),
    ...templateActions(vm),
    remove: { label: "Delete…", icon: "trash", enabled: !live, danger: true, run: () => deleteVm(vm) },
  });
}
function vmMenu(vm) {
  const a = actions(vm);
  return [{ label: "Open", icon: "open", run: () => go(vm.href) }, null, a.start, a.shutdown, a.reboot, a.pause, a.reset, a.stop, null, a.clone, a.linked, a.template, null, a.backup, a.trim, a.migrate, a.guest, a.edit, a.security, a.remove].filter((x) => x !== undefined);
}

// ---- Pages. Each one returns { el, update, stop } ----

const header = (title, detail, ...tools) => h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, title), detail), h("div", { class: "tools" }, tools));
const usage = (percent, text) => [h("span", {}, text), meter(percent)];

/** The machines of a node or, with `all`, of every one. */
function nodePage(S, all = false) {
  const vms = () => (all ? fleet.vms() : S.vms), nodes = all && nodesTable();
  const fresh = (v) => vms().find((x) => x.key === v.key) ?? v;
  const charts = h("div", { class: "charts" });
  const idle = (v) => v.status === "stopped" || !reached(v.home);
  const title = h("h1"), detail = h("p", { class: "muted" });
  const cpu = chart("Processor"), memory = chart("Memory");
  const selected = new Set();
  const filter = h("input", { type: "search", placeholder: "Filter", "aria-label": "Filter machines", oninput: () => draw() });
  const bulk = h("div", { class: "bulk", hidden: true });
  const count = h("span", { class: "muted" });
  const chosen = () => vms().filter((v) => selected.has(v.key));
  const recent = (v) => v.home.history?.vms[v.id]?.cpu ?? [];

  const list = table({
    label: "Machines", id: (v) => v.key, sort: all ? "name" : "id", selected, onselect: tools, menu: (v) => vmMenu(fresh(v)), open: (v) => go(v.href),
    columns: [
      { id: "name", label: "Name", value: (v) => v.settings.name, sig: (v) => `${v.settings.name} ${v.href}`, cell: (v) => h("a", { href: v.href }, v.settings.name) },
      ...(all ? [{ id: "node", label: "Node", value: (v) => v.home.name, cell: (v) => h("a", { href: v.home.home }, v.home.name) }] : []),
      { id: "id", label: "ID", num: true, value: (v) => v.id },
      { id: "status", label: "State", value: (v) => (reached(v.home) ? statusName(v.status) : "Not reachable"), sig: (v) => `${reached(v.home) ? "" : lastSeen(v, "")} ${v.status} ${Boolean(v.problem)} ${v.template} ${waiting(v)} ${leaving(v)} ${returning(v)} ${Boolean(v.clone)} ${v.migration?.stage} ${v.migration?.decide} ${moveProgress(v)} ${v.backup ?? v.clone ? Math.round(progress(v.backup ?? v.clone)) : ""}`, cell: (v) => (!reached(v.home) ? [vmLabel(v), h("span", { class: "muted" }, ` ${lastSeen(v, statusName(v.status).toLowerCase())}`)] : v.backup ?? v.clone ? [vmLabel(v), h("span", { class: "muted" }, ` ${v.backup ? "backing up" : "copying"} ${pct(progress(v.backup ?? v.clone))}`)] : [vmLabel(v), h("span", { class: "muted" }, ` ${moveProgress(v)}`)]) },
      { id: "cpu", label: "Processor", value: (v) => (idle(v) ? -1 : v.cpu_percent), hide: all ? "medium" : "narrow", sig: (v) => (idle(v) ? "" : `${recent(v)}`),
        cell: (v) => (idle(v) ? "" : h("span", { class: "use" }, spark(recent(v)), h("span", {}, pct(v.cpu_percent)))) },
      { id: "cores", label: "Cores", num: true, hide: "medium", value: (v) => v.settings.cores },
      { id: "memory", label: "Memory", hide: "narrow", value: (v) => v.settings.memory_mib, sig: (v) => `${idle(v)} ${Math.round(vmMemory(v))} ${v.settings.memory_mib}`,
        cell: (v) => h("span", { class: "use" }, idle(v) ? h("span", {}, mib(v.settings.memory_mib)) : usage(vmMemory(v), `${bytes(v.memory_used)} of ${mib(v.settings.memory_mib)}`)) },
      { id: "disk", label: "Disk", num: true, hide: "medium", value: (v) => v.disks.reduce((n, d) => n + d.size_gib, 0), cell: (v) => (v.disks.length ? `${v.disks.reduce((n, d) => n + d.size_gib, 0)} GiB` : "–") },
      { id: "network", label: "Network", hide: "wide", value: (v) => networks(v.settings) },
      { id: "address", label: "Address", hide: all ? "wide" : "medium", value: guestAddress, cell: (v) => h("span", { class: "num" }, guestAddress(v)) },
      { id: "uptime", label: "Uptime", num: true, hide: "medium", value: (v) => (v.started && !idle(v) ? Date.now() / 1000 - v.started : 0), sig: (v) => (v.started && !idle(v) ? Math.floor((Date.now() / 1000 - v.started) / 60) : ""), cell: (v) => (v.started && !idle(v) ? minutes(v.started) : "") },
      { id: "more", label: "", value: () => 0, cell: (v) => menuButton(() => vmMenu(fresh(v)), `Actions for ${fullName(v)}`) },
    ],
    empty: () => vms().length ? h("p", {}, "No machine matches the filter.")
      : [h("p", {}, all ? "There are no machines yet." : "There are no machines on this node yet."), all ? null : everywhere("administrator") && btn("New machine", () => newVm(S))].filter(Boolean),
  });

  function tools() {
    const vms = chosen();
    bulk.hidden = !vms.length;
    // Each one as far as its node allows, and only where there is somebody to ask.
    const some = (test) => vms.filter((v) => test(v) && reached(v.home) && limitTo(v.home.limit, () => can("operator")));
    const act = (label, targets, fn) => btn(label, () => fn(targets), "", { disabled: !targets.length });
    const away = vms.filter((v) => !reached(v.home)).length;
    bulk.replaceChildren(h("span", {}, `${vms.length} selected${away ? `, ${away} not reachable` : ""}`),
      act("Start", some((v) => v.status === "stopped" && !v.template), (t) => attempt(each(t, "start"))),
      act("Shut down", some((v) => v.status === "running"), (t) => attempt(each(t, "shutdown"))),
      act("Force stop", some((v) => v.status !== "stopped"), forceStop),
      btn("Clear", () => { selected.clear(); draw(); }, "plain"));
  }
  let key = "";
  function draw() {
    const words = filter.value.toLowerCase().split(/\s+/).filter(Boolean);
    const total = vms(), some = total.filter((v) => words.every((w) => `${v.id} ${v.settings.name} ${all ? v.home.name : ""} ${reached(v.home) ? statusName(v.status) : "not reachable"} ${networks(v.settings)} ${guestWords(v)}`.toLowerCase().includes(w)));
    for (const key of selected) if (!some.some((v) => v.key === key)) selected.delete(key);
    count.textContent = some.length === total.length ? plural(total.length, "machine") : `${some.length} of ${total.length}`;
    list.set(some);
    const now = JSON.stringify(chosen().map((v) => [v.key, v.status, v.home.state, v.home.limit]));
    if (now !== key) { key = now; tools(); }
  }
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, title, detail), h("div", { class: "tools" }, everywhere("administrator") && btn([icon("plus"), "New machine"], all ? chooseNode : () => newVm(S), "primary"))),
      all ? nodes.el : charts,
      h("div", { class: "bar" }, h("h2", {}, "Machines"), count, h("span", { class: "grow" }), filter), bulk, list.el],
    update() {
      if (all) {
        const list = fleet.list(), away = list.filter((N) => !reached(N)).length;
        title.textContent = "All nodes";
        detail.textContent = `${plural(list.length, "node")}${away ? `, ${away} not reachable` : ""}, ${vms().filter((v) => !idle(v)).length} of ${plural(vms().length, "machine")} on`;
        nodes.update();
        draw();
        return;
      }
      const n = S.node, past = S.history;
      charts.hidden = !everywhere() || !reached(S);
      title.textContent = S.base ? S.name : n.hostname ?? "This node";
      detail.textContent = `${n.os ?? ""}, up ${duration(n.uptime)}, Oxhive ${n.version}`;
      // Limited users do not get the load of the node.
      if (everywhere()) cpu.set(past.node.cpu, past.interval, n.cpu_percent, `of ${plural(n.cores, "core")}`);
      if (everywhere()) memory.set(past.node.memory, past.interval, (n.memory_used / Math.max(1, n.memory_total)) * 100, `${bytes(n.memory_used)} of ${bytes(n.memory_total)}`);
      draw();
    },
  };
}

const minutes = (started) => { const s = Date.now() / 1000 - started; return s < 60 ? "< 1m" : duration(s).replace(/ \d+s$/, ""); };
const network = (n) => (n.mode === "bridge" ? `Bridge ${n.bridge}` : n.mode === "named" ? n.network : "NAT");
const networks = (s) => [...new Set(s.networks.map(network))].join(", ") || "Not connected";
const startRule = (a) => `Order ${a.order}${a.delay_secs ? `, then a ${duration(a.delay_secs)} wait` : ""}`;

function vmPage(S, id) {
  const url = `${S.base}/vms/${id}`;
  let was = null, gone = 0;
  const title = h("h1"), status = h("span"), tools = h("div", { class: "tools" });
  const con = can("operator") ? createConsole(url) : { el: h("section", { class: "console" }, h("div", { class: "screen" }, "Your role does not include the console")), setRunning() {}, stop() {} };
  const cpu = chart("Processor"), memory = chart("Memory");
  const copies = h("section", { class: "panel" });
  let copiesKey = "";
  const diskMove = h("div"), why = h("ul", { class: "notes" });
  const move = movePanel();
  const system = h("section", { class: "panel" });
  let systemKey = "";
  const hardware = h("section", { class: "panel" }), disks = h("section", { class: "panel" }), snaps = h("section", { class: "panel" });
  let last = "", snapKey = "", list = [], links = null, linkKey = "";
  const find = () => S.vms.find((v) => v.id === id);
  const panel = (title, action) => h("header", {}, h("h2", {}, title), action);
  const lines = (pairs) => h("dl", {}, pairs.map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v))));

  function draw(vm) {
    const s = vm.settings, off = vm.status === "stopped" && !vm.template, a = actions(vm);
    const main = !reached(S) ? a.start : vm.template ? a.linked : off || vm.status === "paused" ? a.start : leaving(vm) ? a.stop : a.shutdown;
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
        ...cardLines(c), ...(c.forwards ?? []).map((f) => [`Port ${f.host}`, `to ${f.guest} in the machine`])]),
      ...guestLines(vm, links, (x) => nameOf(x, S)),
    ]));
    const add = () => attempt((async () => { await readyStorage(S); openDialog("Add disk", diskFields(16, S), "Add", (f) => post(`${url}/disks`, readDisk(f))); })());
    const grow = (d, i) => openDialog(`Grow disk ${i}`, [h("p", {}, "Afterwards, grow the partition from inside the machine."),
      field("New size", "size", { type: "number", min: d.size_gib + 1, max: 16384, value: d.size_gib + 10 }, "GiB")], "Grow",
    (f) => post(`${url}/disks/${i}/resize`, { size_gib: Number(f.get("size")) }));
    const small = (d) => [d.bus === "sata" ? "SATA" : "VirtIO", diskPlace(S, d)].filter(Boolean).join(", ");
    const diskMenu = (d, i) => [
      { label: "Grow…", icon: "plus", enabled: off && reached(S) && !vm.disk_move && !vm.migration, run: () => grow(d, i) },
      { label: "Move…", icon: "open", enabled: canMove(S) && reached(S) && !vm.disk_move && !vm.migration, run: () => attempt(moveDisk(vm, i)) },
    ];
    disks.replaceChildren(panel("Disks", btn("Add", add, "plain", { disabled: !off || vm.disks.length >= 5 || !can("administrator"), title: off ? null : vm.template ? "Turn it back into a machine to change its disks" : "Shut the machine down to change its disks" })),
      vm.disks.length ? h("ul", {}, vm.disks.map((d, i) => h("li", {}, h("span", { class: "grow" }, `Disk ${i}`, h("small", {}, small(d))), h("span", { class: "num" }, `${d.size_gib} GiB`),
        can("administrator") && menuButton(() => diskMenu(d, i), `Actions for disk ${i}`)))) : h("p", { class: "muted" }, "No disks"), diskMove);
  }

  function drawSystem(vm) {
    system.hidden = vm.status === "stopped";
    const key = JSON.stringify([vm.agent, vm.settings.networks.length]);
    if (system.hidden || key === systemKey) return;
    systemKey = key;
    const { rows, note } = systemLines(vm);
    system.replaceChildren(panel("Guest"), rows.length ? lines(rows) : "", note ? h("p", { class: "muted" }, note) : "");
  }

  function drawCopies(vm) {
    const mine = S.backups.items.filter((b) => b.vm === id), b = vm.backup;
    const key = JSON.stringify([b, mine.map((x) => [x.id, x.verified, x.trial?.outcome, x.copy]), vm.disks.length]);
    if (key === copiesKey) return;
    const focused = copies.contains(document.activeElement);
    copiesKey = key;
    const x = actions(vm).backup;
    copies.replaceChildren(panel("Backups", btn(b ? "Cancel" : "Back up now", x.run, "plain", { disabled: x.enabled === false })),
      ...(b ? [h("p", { class: "use" }, ...usage(progress(b), b.total ? `${bytes(b.done)} of ${bytes(b.total)}` : "Preparing"))] : []),
      mine.length ? h("ul", {}, mine.slice(0, 6).map((c) => h("li", {}, h("span", { class: "grow" }, date(c.created), h("small", {}, checked(c))), menuButton(() => backupMenu(c), `Actions for ${c.id}`))))
        : b ? "" : h("p", { class: "muted" }, "None yet"),
      mine.length > 6 ? h("p", {}, h("a", { href: `${S.link}/backups` }, `All ${mine.length}`)) : "");
    if (focused) copies.querySelector("button")?.focus();
  }

  function drawSnaps(vm) {
    const off = vm.status === "stopped" && !vm.template;
    const add = () => openDialog("Take snapshot", field("Name", "name", { maxlength: 40, ...NAME, placeholder: "before-upgrade", autocomplete: "off" }), "Take", (f) => post(`${url}/snapshots`, { name: f.get("name") }));
    const items = (x) => {
      const one = `${url}/snapshots/${encodeURIComponent(x.name)}`;
      return [
        { label: off || vm.template ? "Restore…" : "Restore (shut down first)", icon: "reset", enabled: off && can("operator"), run: () => ask(`Restore ${x.name}`, `The disks return to that point and everything written since then is lost.${snapshotNote(vm)}`, "Restore", () => post(`${one}/rollback`)) },
        { label: "Delete…", icon: "trash", danger: true, enabled: !vm.template && can("operator"), run: () => ask(`Delete ${x.name}`, "Only the snapshot is deleted: the current disks do not change.", "Delete", () => run(one, { method: "DELETE" })) },
      ];
    };
    snaps.replaceChildren(panel("Snapshots", btn("Take", add, "plain", { disabled: !vm.disks.length || vm.template || !can("operator") })),
      list.length ? h("ul", {}, list.map((x) => h("li", {}, h("span", { class: "grow" }, x.name, h("small", {}, date(x.created))), menuButton(() => items(x), `Actions for ${x.name}`))))
        : h("p", { class: "muted" }, "None yet"));
  }

  /** It is no longer here: if it was moved, the page goes with it. */
  function follow() {
    const to = whereItWent(S, id, was), there = to?.node?.vms.find((v) => v.id === id);
    if (!to) { go(S.base ? S.home : "#/"); return; }
    if (there) { location.replace(there.href); return; }
    gone ||= Date.now();
    con.setRunning(false, "");
    tools.replaceChildren();
    status.replaceChildren(state("busy", `Moved to ${to.name}`));
    if (to.node && Date.now() - gone < 20000) return;
    shell.main.replaceChildren(missing(`${was?.settings.name ?? `Machine ${id}`} is now on ${to.name}`, to.node ? `${to.name} does not show it yet.` : `${to.name} is not managed from here: use its own web interface, or let this node manage it there, in Paired nodes.`));
  }

  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("div", { class: "line" }, title, status), h("p", { class: "muted" }, `Machine ${id}${S.base ? ` on ${S.name}` : ""}`)), tools), why,
      h("div", { class: "detail" }, con.el, h("aside", {}, move.el, cpu.el, memory.el, system, hardware, disks, snaps, copies))],
    stop: con.stop,
    async update() {
      const vm = find();
      if (!vm) { follow(); return; }
      [was, gone] = [vm, 0];
      const off = vm.status === "stopped" || !reached(S), past = S.history?.vms[id] ?? { cpu: [], memory: [] };
      con.setRunning(!off, reached(S) ? "Powered off" : "Not reachable");
      // Their time is counted up to now, and nothing is known of now.
      cpu.el.hidden = memory.el.hidden = !reached(S);
      if (why.textContent !== (vm.problem ?? "")) why.replaceChildren(...(vm.problem ? [h("li", {}, vm.problem)] : []));
      const moved = vm.disk_move ? `${vm.disk_move.done} ${reached(S)}` : "";
      if (diskMove.dataset.key !== moved) { diskMove.dataset.key = moved; diskMove.replaceChildren(...(vm.disk_move ? [diskMoveProgress(vm, can("administrator") && reached(S))] : [])); }
      cpu.set(past.cpu, S.history.interval, off ? null : vm.cpu_percent, `of ${plural(vm.settings.cores, "core")}`);
      memory.set(past.memory, S.history.interval, off ? null : vmMemory(vm), off ? mib(vm.settings.memory_mib) : `${bytes(vm.memory_used)} of ${mib(vm.settings.memory_mib)}`);
      // Interactive parts are redrawn only if something changed, so focus is not lost.
      // The machines there are decide the links.
      const among = `${S.vms.map((v) => v.id)}`;
      if (among !== linkKey) { linkKey = among; links = await api(`${url}/links`).catch(() => { linkKey = ""; return links; }); }
      const key = JSON.stringify([S.state, S.limit, vm.status, vm.settings, vm.macs, vm.disks, waiting(vm), leaving(vm), returning(vm), vm.template, vm.guest, Boolean(vm.clone), Boolean(vm.disk_move), canMove(S), links, vm.tpm_lost, vm.migration?.stage, vm.migration?.decide, vm.security_fixed]);
      if (key !== last) { last = key; draw(vm); }
      drawSystem(vm);
      drawCopies(vm);
      move.update(vm);
      const tasks = S.tasks.filter((t) => t.vm === id && t.state !== "running").length ? S.tasks.find((t) => t.vm === id && t.state !== "running").id : 0;
      const now = `${key} ${tasks}`;
      if (now === snapKey) return;
      snapKey = now;
      list = vm.disks.length ? await api(`${url}/snapshots`).catch(() => { snapKey = ""; return list; }) : [];
      drawSnaps(vm);
    },
  };
}

function isosPage(S) {
  const input = h("input", { type: "file", accept: ".iso", hidden: true, onchange: () => { if (input.files[0]) upload(input.files[0]); input.value = ""; } });
  const progress = h("div", { class: "bulk", role: "status", hidden: true });
  const pick = btn([icon("plus"), "Upload ISO"], () => input.click(), "primary", { hidden: !everywhere("administrator") });
  let isos = [];
  const used = (name) => S.vms.filter((v) => v.settings.iso === name).map((v) => v.settings.name).join(", ");
  const remove = (i) => ask(`Delete ${i.name}`, "The file is deleted from this node.", "Delete", async () => { await api(`${S.base}/isos/${encodeURIComponent(i.name)}`, { method: "DELETE" }); await load(); });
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
  const load = async () => { isos = await api(`${S.base}/isos`); list.set(isos); };

  // XMLHttpRequest because fetch does not report upload progress.
  function upload(file) {
    const name = file.name.replace(/[^A-Za-z0-9._-]+/g, "_").replace(/^[^A-Za-z0-9]+/, "");
    const x = new XMLHttpRequest();
    const text = h("span", {}, `Uploading ${name}`), cancel = btn("Cancel", () => x.abort(), "plain");
    const bar = h("span");
    x.open("PUT", `/api${S.base}/isos/${encodeURIComponent(name)}`);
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

function clusterPage(S) {
  const title = h("p", { class: "muted" }), notes = h("ul", { class: "notes" }), out = h("div");
  let shown = "";
  const nameOfNode = (id) => S.cluster.data?.nodes.find((n) => n.id === id)?.name ?? String(id);
  const maintain = (n) => {
    const change = () => run(`${S.base}/cluster/nodes/${n.id}/maintenance`, { method: "PUT", body: { active: !n.maintenance } });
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
function modulesPage(S) {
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
  label: "Tasks", id: (t) => t.key,
  columns: [
    { id: "state", label: "State", value: (t) => TASK[t.state][1], cell: (t) => state(...TASK[t.state]) },
    { id: "action", label: "Task", value: (t) => capital(t.action), sig: (t) => t.message ?? "", cell: (t) => [capital(t.action), t.message && h("span", { class: t.state === "error" ? "error" : "muted" }, ` ${t.message}`)] },
    { id: "vm", label: "Machine", value: (t) => (t.vm === null ? "" : nameOf(t.vm, t.home) ?? t.vm), cell: (t) => (t.vm === null ? "" : nameOf(t.vm, t.home) ? h("a", { href: `${t.home.link}/vm/${t.vm}` }, nameOf(t.vm, t.home)) : String(t.vm)) },
    { id: "node", label: "Node", hide: "medium of-node", value: (t) => t.home.name ?? "" },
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
    const tasks = fleet.tasks(), t = tasks[0];
    list.set(tasks.slice(0, 60));
    latest.replaceChildren(...(t ? [state(TASK[t.state][0], `${capital(t.action)}${t.vm === null ? "" : `, ${nameOf(t.vm, t.home) ?? t.vm}`}${fleet.several() ? ` on ${t.home.name}` : ""}`)] : []));
  } };
}

// ---- Inventory ----

function sidebar() {
  const filter = h("input", { type: "search", placeholder: "Find a machine", "aria-label": "Find a machine", oninput: () => draw(true) });
  const tree = h("ul");
  const place = (path, name, text) => h("li", {}, h("a", { href: `#${path}`, "data-path": path }, icon(name), h("span", { class: "grow" }, text), h("i", { class: "badge" })));
  const more = h("ul", {}, place("/isos", "iso", "ISO images"), place("/imports", "save", "Import"), place("/backups", "save", "Backups"), place("/networks", "network", "Networks"), place("/storage", "module", "Storage"), place("/cluster", "cluster", "Cluster"), place("/modules", "module", "Modules"), place("/nodes", "node", "Paired nodes"), place("/alerts", "alert", "Alerts"), place("/users", "user", "Users"), place("/audit", "log", "Audit"));
  const closed = new Set(saved("closed", "").split("/").filter(Boolean));
  let last = "";
  const label = (v) => (reached(v.home) ? statusName(v.status) : "Not reachable");
  const item = (v) => h("li", {}, h("a", { href: v.href, title: `${fullName(v)}, ${label(v)}`,
    oncontextmenu: (e) => { e.preventDefault(); showMenu(e.clientX, e.clientY, vmMenu(v.home.vms.find((x) => x.id === v.id) ?? v), e.currentTarget); } },
  h("span", { class: `vm ${reached(v.home) ? statusClass(v.status) : "unknown"}` }, icon("vm")), h("span", { class: "grow" }, v.settings.name), h("span", { class: "sr" }, label(v))));
  /** A node with its machines; with several, it can be folded. */
  function branch(N, list, several, searching) {
    const id = N.base ? N.name : "", folded = several && !searching && closed.has(id || "this");
    const vms = h("ul", { hidden: folded }, list.length ? list.map(item) : [h("li", { class: "muted" }, N.vms.length ? "No match" : reached(N) || N.at ? "No machines" : "Not known")]);
    const node = h("a", { href: several ? N.home : "#/", title: reached(N) ? null : N.message }, icon("node"), h("span", { class: "grow" }, N.name ?? N.node?.hostname ?? "This node"), !reached(N) && h("small", {}, N.state === "waiting" ? "Connecting" : "Not reachable"));
    if (!several) return h("li", {}, node, vms);
    const fold = h("button", { type: "button", class: "fold", "aria-expanded": String(!folded), "aria-label": `Machines of ${N.name}`, "data-node": id, onclick: () => {
      closed.has(id || "this") ? closed.delete(id || "this") : closed.add(id || "this");
      save("closed", [...closed].join("/"));
      draw(true);
    } }, icon("down"));
    return h("li", { class: reached(N) ? "node" : "node away" }, h("div", {}, fold, node), vms);
  }
  function draw(force) {
    const text = filter.value.trim().toLowerCase(), several = fleet.several();
    const lists = fleet.list().map((N) => [N, N.vms.filter((v) => `${v.settings.name} ${v.id}`.toLowerCase().includes(text)).sort((a, b) => a.settings.name.localeCompare(b.settings.name, "en", { numeric: true }))]);
    const key = JSON.stringify([S.node?.hostname, lists.map(([N, list]) => [N.name, N.state, N.message, Boolean(N.at), list.map((v) => [v.id, v.settings.name, v.status])])]);
    if (key !== last || force) {
      last = key;
      const at = tree.contains(document.activeElement) ? document.activeElement : null, focused = at?.getAttribute("href"), fold = at?.dataset.node;
      const shown = lists.filter(([, list]) => !several || !text || list.length);
      tree.replaceChildren(...(several ? [h("li", {}, h("a", { href: "#/" }, icon("cluster"), h("span", { class: "grow" }, "All nodes")))] : []),
        ...(shown.length ? shown.map(([N, list]) => branch(N, list, several, text)) : [h("li", { class: "muted" }, "No match")]));
      if (focused) tree.querySelector(`a[href="${CSS.escape(focused)}"]`)?.focus();
      else if (fold !== undefined) tree.querySelector(`[data-node="${CSS.escape(fold)}"]`)?.focus();
    }
    // The rest is about the node that is being looked at.
    const N = page?.of ?? S;
    several ? more.setAttribute("data-of", N.name) : more.removeAttribute("data-of");
    for (const a of more.querySelectorAll("a")) a.setAttribute("href", `${N.link}${a.dataset.path}`);
    limitTo(N.limit, () => { for (const [i, shown] of [[1, everywhere("administrator")], [3, everywhere()], [4, everywhere()], [5, everywhere()], [6, everywhere()], [7, everywhere() && !N.base], [8, everywhere()], [9, everywhere("administrator") && !N.base], [10, everywhere("administrator")]]) more.children[i].hidden = !shown; });
    const [, imports, backups, networks, storage, cluster, modules, nodes, alerts, users, audit] = [...more.querySelectorAll(".badge")];
    // What another node says may be anything.
    const mark = (el, wrong) => { try { el.hidden = !wrong(); } catch { el.hidden = false; } };
    mark(backups, () => backupsAlert(N.backups));
    mark(storage, () => storageProblem(N));
    mark(cluster, () => N.cluster.state === "error" || N.cluster.data?.quorum === false);
    mark(modules, () => N.modules.state === "error" || N.modules.data?.modules.some((m) => m.state === "failed"));
    mark(alerts, () => everywhere() && N.node && (!N.base || N.slow) && alarming(N.alerts));
    mark(audit, () => N.node?.audit_failing === true);
    mark(nodes, () => N.nodes.moves.some((m) => m.decide));
    more.querySelector(".badge").hidden = imports.hidden = networks.hidden = users.hidden = true;
    for (const a of el.querySelectorAll("a")) (a.getAttribute("href") === (location.hash || "#/")) ? a.setAttribute("aria-current", "page") : a.removeAttribute("aria-current");
  }
  const el = h("aside", { class: "side", id: "side" }, h("div", { class: "find" }, filter),
    h("nav", { "aria-label": "Inventory" }, tree, more));
  return { el, update: draw };
}

function commands() {
  const several = fleet.several();
  const places = (N) => limitTo(N.limit, () => {
    const to = (label, icon, path) => ({ label, hint: several ? `Go to, ${N.name}` : "Go to", icon, run: () => go(`${N.link}${path}`) });
    return [...(everywhere("administrator") ? [...(reached(N) ? [{ label: "New machine", hint: several ? `Action, ${N.name}` : "Action", icon: "plus", run: () => newVm(N) }] : []), to("Import a machine", "save", "/imports"), ...(N.base ? [] : [to("Users", "user", "/users")]), to("Audit", "log", "/audit")] : []),
      ...(N.base ? [{ ...to("Machines", "node", ""), run: () => go(N.home) }] : []), to("ISO images", "iso", "/isos"), to("Backups", "save", "/backups"),
      ...(everywhere() ? [to("Networks", "network", "/networks"), to("Storage", "module", "/storage"), to("Cluster", "cluster", "/cluster"), to("Modules", "module", "/modules"), ...(N.base ? [] : [to("Paired nodes", "node", "/nodes")]), to("Alerts", "alert", "/alerts")] : [])];
  });
  const list = [{ label: "All machines", hint: "Go to", icon: "node", run: () => go("#/") }, ...fleet.list().flatMap(places), { label: "My account", hint: "Go to", icon: "user", run: () => go("#/account") }, { label: "Log out", hint: "Action", icon: "exit", run: logout }];
  const where = (v) => (several ? `${v.id}, ${v.home.name}` : String(v.id));
  const open = fleet.vms().map((v) => ({ label: v.settings.name, hint: `${reached(v.home) ? statusName(v.status) : "Not reachable"}, ${where(v)}`, icon: "vm", run: () => go(v.href) }));
  const acts = fleet.vms().flatMap((v) => Object.values(actions(v)).filter((a) => a.enabled !== false).map((a) => ({ label: `${a.label.replace("…", "")} ${v.settings.name}`, hint: where(v), icon: a.icon, run: a.run })));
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
  // Not only on the node of this page.
  S.whole = limitTo(null, everywhere);
  try {
    const side = Date.now() - slow > 6000;
    if (side) slow = Date.now();
    const keys = ["node", "vms", "tasks", "history", ...(side && S.whole ? ["cluster", "modules", "nodes", "alerts"] : []), ...(S.whole ? ["fleet"] : [])];
    // Without the drive of the backups everything else keeps working.
    const extra = side ? api("/backups").catch((e) => ({ items: [], unreadable: [], policy: S.backups.policy, error: e.message })) : null;
    const got = await Promise.all(keys.map((k) => api(`/${k}`)));
    if (extra) S.backups = await extra;
    // Not waited for: a drive that does not answer must not hold up the page.
    if (side) loadStorage(S).catch(() => {});
    if (mine === shell) {
      keys.forEach((k, i) => { S[k] = got[i]; });
      adopt(S);
      const other = fleet.update(S.fleet?.nodes ?? []);
      shell.lost.hidden = true;
      // The first page changes with the nodes there are, and one of a node may no longer be there.
      if (other && (page.all !== undefined || page.of.base)) route();
      else await redraw();
      refreshFar(page.of);
    }
  } catch (e) {
    if (mine === shell && shell) shell.lost.hidden = !(e instanceof TypeError);
    if (!(e instanceof TypeError) && mine === shell) console.error(e);
  }
  busy = false;
  if (again) { again = false; refresh(); }
}

function pageOf(S, hash) {
  const vm = /^#\/vm\/(\d+)$/.exec(hash);
  if (vm) return vmPage(S, Number(vm[1]));
  if (!S.base) {
    if (hash === "#/nodes" && everywhere()) return nodesPage(S);
    if (hash === "#/users" && everywhere("administrator")) return usersPage(S);
    if (hash === "#/users/company" && everywhere("administrator")) return companyPage(S);
    if (hash === "#/account") return accountPage(S);
  }
  const page = hash === "#/isos" ? isosPage(S) : hash === "#/imports" && everywhere("administrator") ? importsPage(S) : hash === "#/backups" ? backupsPage(S, (id) => nameOf(id, S)) : hash === "#/backups/copy" && everywhere() ? copiesPage(S) : hash === "#/networks" && everywhere() ? networksPage(S) : hash === "#/audit" && everywhere("administrator") ? auditPage(S) : hash === "#/storage" && everywhere() ? storagePage(S) : hash === "#/cluster" && everywhere() ? clusterPage(S) : hash === "#/modules" && everywhere() ? modulesPage(S) : hash === "#/alerts" && everywhere() ? alertsPage(S) : null;
  const all = !S.base && hash !== "#/local" && fleet.several();
  return page ?? { ...nodePage(S, all), all };
}

/** What is done on another node is recorded here and there. */
function warnUnrecorded(N) {
  const deaf = [...new Set([S, N])].filter((x) => x.node?.audit_failing === true);
  shell.blind.hidden = !deaf.length;
  const text = `What is done now is not being recorded${fleet.several() ? ` on ${deaf.map((x) => x.name).join(" and ")}` : ""}: the audit log cannot be written.`;
  if (deaf.length && shell.blind.textContent !== text) shell.blind.textContent = text;
}

async function redraw() {
  shell.el.classList.toggle("one", !fleet.several());
  shell.side.update();
  shell.dock.update();
  shell.where.update(page.of);
  warnUnrecorded(page.of);
  try { await page.update(); } catch (e) {
    // What another node answers does not stop the rest.
    if (!page.of.base || !(e instanceof TypeError)) throw e;
    console.error(e);
  }
  page.shown = true;
  shell.main.classList.remove("loading");
}

/** The node of the page is read like this one, but without anything waiting for it. */
async function refreshFar(N) {
  if (!N?.base || N.busy || !reached(N)) return;
  N.busy = true;
  const mine = shell, signal = AbortSignal.timeout(8000), began = Date.now();
  const take = (keys) => Promise.all(keys.map(async (k) => [k, await api(`${N.base}/${k}`, { signal })])).then((got) => { for (const [k, v] of got) N[k] = v; adopt(N); });
  try {
    await take(["node", "vms", "tasks", "history"]);
    [N.read, N.at] = [began, Date.now()];
    if (began - (N.slow ?? 0) > 6000) {
      loadStorage(N).catch(() => {});
      const extra = api(`${N.base}/backups`, { signal }).catch((e) => ({ ...blank().backups, policy: N.backups.policy, error: e.message }));
      await take(["cluster", "modules", "nodes", "alerts"]);
      N.backups = await extra;
      N.slow = began;
    }
    adopt(N);
    if (mine === shell && page?.of === N) await redraw();
  } catch (e) { if (e instanceof TypeError) console.error(e); /* whether it is there comes with the rest */ }
  N.busy = false;
}

function route() {
  if (!shell) return;
  page?.stop?.();
  // `#/node/NAME/…` is the page `#/…` of another node.
  const far = /^#\/node\/([^/]+)(\/.*)?$/.exec(location.hash), N = far ? fleet.byName(far[1]) : S;
  const hash = far ? `#${far[2] ?? "/local"}` : location.hash || "#/";
  limitTo(N?.limit);
  if (far && !(N?.node && N.history)) page = waitingPage(far[1], route);
  else page = pageOf(N, hash);
  page.of = N ?? S;
  shell.main.replaceChildren(...page.el);
  shell.main.scrollTop = 0;
  shell.el.classList.remove("open");
  if (!S.node) { shell.main.classList.add("loading"); refresh(); return; }
  shell.side.update();
  shell.where.update(page.of);
  warnUnrecorded(page.of);
  slow = page.of.slow = 0;
  attempt(Promise.resolve(page.update())).then(refresh);
}

const logout = async () => { await api("/logout", { method: "POST" }).catch(() => {}); showLogin(); };

function start() {
  const side = sidebar(), tasks = dock(), main = h("main");
  const blind = h("div", { class: "lost blind", role: "status", hidden: true });
  const where = whereabouts(), lost = h("div", { class: "lost", role: "alert", hidden: true }, "No connection to the server. Retrying. Your machines keep running.");
  const el = h("div", { class: "shell" }, h("div", { class: "top" },
    btn(icon("menu"), () => el.classList.toggle("open"), "square drawer", { "aria-label": "Inventory", "aria-controls": "side" }),
    h("a", { class: "brand", href: "#/" }, icon("hive"), "Oxhive"),
    h("button", { type: "button", class: "search", onclick: () => palette(commands) }, icon("search"), h("span", { class: "grow" }, "Search or run an action"), h("kbd", {}, "Ctrl K")),
    h("a", { class: "btn plain", href: "#/account", title: "My account" }, icon("user"), me().user), btn("Log out", logout, "plain")), side.el, h("div", { class: "center" }, lost, blind, where.el, main, tasks.el));
  main.addEventListener("pointerdown", () => el.classList.remove("open"));
  shell = { el, side, dock: tasks, main, lost, blind, where };
  root.replaceChildren(el);
  sayEnding();
  route();
}

function showLogin() {
  page?.stop?.();
  page = shell = null;
  // The next user may see less than this one.
  Object.assign(S, blank());
  fleet.forget();
  limitTo(null);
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
  companyLogin(form, error, async () => { await loadMe(); start(); });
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
