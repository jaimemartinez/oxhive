// The settings of a machine: the pieces of the form that creates one, and the one that changes it.

import { api, attempt, btn, bytes, field, h, mib, openDialog, plural, run, select } from "./lib.js";
import { fitTo, isArm } from "./arm.js";
import { fleet } from "./nodes.js";
import { everywhere } from "./users.js";
import { namedFields, networkNames, readNamed } from "./networks.js";
import { encryptField } from "./encryption.js";
import { locationField, readLocation } from "./storage.js";
import { RETURNS, readResources, resourceGroup } from "./resources.js";
import { changePlan } from "./change.js";
import { processorFields, readProcessors } from "./processors.js";
import { mayStart } from "./devices.js";
import { readSeen, seenFields } from "./guest-tools.js";
import { saveSettings } from "./together.js";
import { NICS, loadSystems, nicOf, readSystem, recommended, systemField, videoOf } from "./systems.js";
import { followFirmware, needMemory, readSecurity, securityFields, securityMark } from "./security.js";

export const post = (path, body) => run(path, { method: "POST", body });
export const NAME = { pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore" };
export const group = (title, ...content) => h("fieldset", {}, h("legend", {}, title), content);

const MAX_CARDS = 8;
/** One network card. Every card repeats the same field names, so `readCards` gets them in order. */
function cardFields(card, bridges, names, address) {
  const mode = select("Connection", "net", [["user", "NAT"], ...(names.length || card.mode === "named" ? [["named", "Network"]] : []), ...(bridges ? [["bridge", "Bridge"]] : [])], card.mode);
  const forwards = field("Published ports", "forwards", {
    required: false, placeholder: "2222:22, 8000:80", pattern: "\\s*(\\d+:\\d+\\s*(,\\s*\\d+:\\d+\\s*)*)?", title: "host:guest pairs separated by commas",
    value: (card.forwards ?? []).map((f) => `${f.host}:${f.guest}`).join(", "),
  });
  const bridge = field("Bridge name", "bridge", { required: false, value: card.bridge ?? "" });
  const own = namedFields(card, names);
  // The usual one is not said, because an older node would not understand it. To go back to it, it has to be.
  const model = select("Card", "model", Object.entries(NICS).map(([k, n]) => [k === "virtio" && !card.model ? "" : k, n.name]), card.model ?? "");
  model.dataset.pc = "";
  const about = h("p", { class: "muted", "data-pc": "" });
  const choice = mode.querySelector("select");
  const sync = () => { forwards.hidden = choice.value !== "user"; bridge.hidden = choice.value !== "bridge"; own.hidden = choice.value !== "named"; };
  const kind = model.querySelector("select"), tell = () => {
    about.textContent = !kind.value || kind.value === "virtio" ? "" : `${NICS[kind.value].about} It is slower than VirtIO, and only comes, goes or changes with the machine off.${choice.value === "named" ? " In a network between nodes it only learns the size of the packets by DHCP: with a fixed address, set an MTU of 1350 inside." : ""}`;
  };
  choice.addEventListener("change", () => { sync(); tell(); });
  kind.addEventListener("change", tell);
  sync();
  tell();
  return [h("input", { type: "hidden", name: "slot", value: card.slot ?? "" }), mode, forwards, bridge, own, model, about, addressFields(card, address)];
}

/** Another one that Oxhive gives, when it cannot come from the number of the machine, begins so. */
const given = (mac) => !mac || mac.address.startsWith("56:6f:");
/** The hardware address, for whoever may choose it. The other fields of its name are in every card, and so is this one: `readCards` counts on the order. */
function addressFields(card, known) {
  const was = given(card.mac) ? "" : card.mac.address;
  const el = field("Hardware address (MAC)", "hardware", {
    required: false, value: was, placeholder: "The one that Oxhive gives", autocomplete: "off", spellcheck: "false", maxlength: 17,
    pattern: "[0-9A-Fa-f][02468ACEace]([:\\-][0-9A-Fa-f]{2}){5}", title: "Six pairs of digits or letters from a to f, such as 00:50:56:12:34:56. The second one is even: 0, 2, 4, 6, 8, a, c or e",
  }), input = el.querySelector("input");
  const back = btn("Use the one that Oxhive gives", () => { input.value = ""; input.dispatchEvent(new Event("input", { bubbles: true })); input.focus(); }, "plain");
  const about = h("p", { class: "muted", role: "status" });
  const tell = () => {
    back.hidden = !input.value;
    about.textContent = plainMac(input.value) === was ? "" : card.slot == null ? "No other machine of your network may have the same one." : "Its system may see another card, and lose the network settings that it has for this one, such as a fixed address. A DHCP server may give it another address. It changes with the machine off, or at its next start. No other machine of your network may have the same one.";
  };
  input.addEventListener("input", tell);
  tell();
  const all = h("div", { class: "cards" }, el, h("input", { type: "hidden", name: "hardware_was", value: was }), h("div", {}, back), about);
  all.hidden = !known || !everywhere("administrator", "vm-configure");
  return all;
}
const plainMac = (text) => text.trim().toLowerCase().replaceAll("-", ":");

/** A new card is like the one before it, which its system knows. */
const lastModel = (list) => { const m = [...list.querySelectorAll("[name=model]")].at(-1)?.value; return m && m !== "virtio" ? { model: m } : {}; };
export const networkGroup = (cards, macs, node, names) => cardGroup(cards, (c) => cardFields(c, node.bridge_supported, names, node.card_addresses), (c, i) => macs[i], (list) => ({ mode: "user", ...lastModel(list) }), MAX_CARDS);

/** The network cards of a machine or of a container, one below another. `fields` makes the inside of one, and
 * `mac` is what is said of its address. `fresh` is what a new one begins with, or nothing if there is no other to add. */
export function cardGroup(cards, fields, mac, fresh, most) {
  const list = h("div", { class: "cards" }), none = h("p", { class: "muted" }, "Not connected");
  const add = btn("Add card", () => { list.append(make(fresh(list))); count(); list.lastChild.querySelector("select").focus(); });
  function make(card, i = -1) {
    const title = h("span", { class: "grow" });
    const el = h("div", { class: "card", role: "group" }, h("div", { class: "line" }, title, h("span", { class: "muted num" }, mac(card, i) ?? "New address"), btn("Remove", () => { el.remove(); count(); add.focus(); }, "plain")), fields(card));
    el.rename = (n) => { title.textContent = `Card ${n}`; el.setAttribute("aria-label", `Network card ${n}`); };
    return el;
  }
  function count() {
    [...list.children].forEach((el, i) => el.rename(i + 1));
    none.hidden = list.children.length > 0;
    add.disabled = list.children.length >= most || !fresh(list);
  }
  list.append(...cards.map(make));
  list.addEventListener("change", count);
  count();
  return group("Network", list, none, h("div", {}, add));
}

const readCards = (f) => f.getAll("net").map((mode, i) => {
  const card = { slot: f.getAll("slot")[i] === "" ? null : Number(f.getAll("slot")[i]), mode }, model = f.getAll("model")[i];
  if (model && f.get("arch") !== "aarch64") card.model = model;
  // Only if it is another one: without it, the node leaves the one that there is, and an older node does not know it.
  const address = plainMac(f.getAll("hardware")[i]);
  if (address !== f.getAll("hardware_was")[i]) card.hardware_address = address;
  if (mode === "bridge") return { ...card, bridge: f.getAll("bridge")[i].trim() };
  if (mode === "named") return { ...card, ...readNamed(f, i) };
  const forwards = f.getAll("forwards")[i].split(",").map((p) => p.trim()).filter(Boolean).map((p) => {
    const [host, guest] = p.split(":").map(Number);
    return { host, guest };
  });
  return { ...card, forwards };
});

export function autostartGroup(rule) {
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
export const readAutostart = (f) => (f.get("autostart") ? { order: Number(f.get("order")), delay_secs: Number(f.get("delay")) } : null);

/** In GiB, as people say it. The server counts in MiB, and with four decimals the same ones come back. */
const memoryField = (mib) => field("Memory", "memory", { type: "number", min: 0.0625, max: 1024, step: "any", value: Math.round((mib / 1024) * 1e4) / 1e4 }, "GiB");
const giveField = (on) => select("Its free memory", "give_back", [["on", "Goes back to the node"], ["", "Stays with the machine"]], on ? "on" : "");
export const sizeFields = (s, node, disk) => [
  field("Processor", "cores", { type: "number", min: 1, max: 128, value: s?.cores ?? 2 }, `cores, of ${node.cores}`),
  withUnit(memoryField(s?.memory_mib ?? 2048), `GiB, ${bytes(Math.max(0, node.memory_total - node.memory_used))} free of ${bytes(node.memory_total)}`),
  disk && field("Disk", "size", { type: "number", min: 1, max: 16384, value: disk }, "GiB")].filter(Boolean);
const withUnit = (el, text) => { el.querySelector(".unit").textContent = text; return el; };

export const startupFields = (vm, node, isos) => {
  const s = vm && (vm.next ?? vm.settings);
  return followFirmware([
    isos && select("Disc in the drive", "iso", [["", "None"], ...isos.map((i) => [i.name, i.name])], s?.iso ?? ""),
    select("Boot first from", "boot", [["disk", "Disk"], ["cdrom", "Installation disc"], ...(vm?.devices?.some(mayStart) || s?.boot === "device" ? [["device", "A device of the node"]] : [])], s?.boot ?? "disk"),
    vm?.devices?.length > 0 && !vm.devices.some(mayStart) && h("p", { class: "muted" }, "It cannot start first from a device of the node: none of those that it has holds a system, as a USB drive or an NVMe drive does."),
    select("Firmware", "firmware", [...(node.uefi_supported ? [["uefi", "UEFI"]] : []), ["bios", "Legacy BIOS"]], s?.firmware ?? (node.uefi_supported ? "uefi" : "bios")),
    node.uefi_supported && [securityMark(vm?.security_fixed), securityFields(s, node.security, vm?.security_fixed)]]);
};

const words = (text) => [...new Set(text.split(",").map((t) => t.trim()).filter(Boolean))];
/** Written with commas, with the ones in use at hand so that the same thing is not called two ways. */
export function tagsField(tags, label = "Tags") {
  const el = field(label, "tags", { required: false, value: tags.join(", "), placeholder: "web, production", autocomplete: "off" }), input = el.querySelector("input");
  const known = [...new Set(fleet.guests().flatMap((v) => v.tags ?? v.settings.tags ?? []))].sort((a, b) => a.localeCompare(b, "en", { numeric: true })).slice(0, 12);
  const list = h("div", { class: "line picks", role: "group", "aria-label": "Tags in use" });
  const draw = () => list.replaceChildren(...known.map((t) => btn(t, (e) => {
    const now = words(input.value), at = known.indexOf(t);
    input.value = (now.includes(t) ? now.filter((x) => x !== t) : [...now, t]).join(", ");
    draw();
    list.children[at].focus();
    e.stopPropagation();
  }, "plain", { "aria-pressed": String(words(input.value).includes(t)) })));
  input.addEventListener("input", draw);
  draw();
  return [el, known.length > 0 && list];
}
export const readTags = (f) => words(f.get("tags") ?? "");
/** Adds or takes away tags of several machines at once. */
export const tagAll = (vms) => openDialog(`Tags of ${plural(vms.length, "machine")}`, [
  tagsField([], "Tags"), select("What to do", "how", [["add", "Add them"], ["remove", "Take them away"]], "add")], "Save", async (f) => {
  const tags = readTags(f), add = f.get("how") === "add";
  if (!tags.length) throw new Error("Write at least one tag");
  const done = await Promise.allSettled(vms.map((v) => { const old = v.settings.tags ?? []; return saveSettings(v, { ...v.settings, tags: add ? [...new Set([...old, ...tags])] : old.filter((t) => !tags.includes(t)) }, { quiet: true }); }));
  const bad = done.map((r, i) => r.reason && `${vms[i].settings.name}: ${r.reason.message}`).filter(Boolean);
  if (bad.length) throw new Error(bad.join(". "));
});

export function readSettings(f, old) {
  return {
    name: f.get("name"), cores: Number(f.get("cores")), memory_mib: Math.round(Number(f.get("memory")) * 1024),
    iso: f.get("iso") || null, boot: f.get("boot"), firmware: f.get("firmware"), tags: readTags(f), ...(f.get("note")?.trim() && { note: f.get("note").replaceAll("\r\n", "\n").trim() }),
    networks: readCards(f), autostart: readAutostart(f), ...readSecurity(f, old), screen: readSeen(f), ...readResources(f), ...(f.has("give_back") && { give_back: f.get("give_back") === "on" }), ...(f.has("nested") && { nested: f.get("nested") === "on" }), ...(f.has("processor") && { processor: f.get("processor") }),
    ...readSystem(f, old),
  };
}

export const diskFields = (N, size, encrypt = false) => [
  size && field("Size", "size", { type: "number", min: 1, max: 16384, value: size }, "GiB"),
  select("Connected as", "bus", [["virtio", "VirtIO, fastest"], ["sata", "SATA, most compatible"]], "virtio"), locationField(N), encrypt && encryptField(N)].filter(Boolean);
export const readDisk = (f) => ({ size_gib: Number(f.get("size")), bus: f.get("bus"), location: readLocation(f), ...(f.get("encrypted") ? { encrypted: true } : {}) });

/** All the network cards of the form. The first choice of each one is VirtIO, whatever its value. */
export const putNics = (form, model) => form.querySelectorAll("[name=model]").forEach((e) => { e.value = model === "virtio" ? e.options[0].value : model; e.dispatchEvent(new Event("change")); });
/** Puts in the form of a machine that exists what is recommended for `r`. Its disk and its firmware stay: with others it may not start. */
function recommend(form, r, vm) {
  if (!r) return;
  const put = (k, v) => { const e = form.elements[k]; if (e && !e.disabled) e.value = v; };
  put("cores", r.cores);
  put("memory", r.memory_mib / 1024);
  put("card", videoOf(r, form.elements.firmware.value));
  put("pointer", r.pointer);
  put("tools", r.tools ? "on" : "");
  put("sound", r.sound ? "on" : "");
  putNics(form, nicOf(r, Boolean(vm.agent?.os)));
  form.dispatchEvent(new Event("input"));
  form.dispatchEvent(new Event("change"));
}

/** What was going to change at the next start is forgotten. */
export const dropNext = (vm) => saveSettings(vm, { ...vm.settings, networks: vm.settings.networks.map((c, i) => {
  const at = vm.next_macs ? vm.next.networks.findIndex((n) => n.slot === c.slot) : -1;
  return at < 0 || vm.next_macs[at] === vm.macs[i] ? c : { ...c, hardware_address: vm.macs[i] };
}) }, { at: (vm.status !== "stopped" || vm.suspended) && "next-start" });
/** What will be different at the next start, in words. */
export function changes(vm) {
  // The node says it with the same words as before saving.
  if (vm.changes) return vm.changes;
  const { settings: a, next: b } = vm;
  if (!b) return [];
  const same = (x, y) => JSON.stringify(x) === JSON.stringify(y), firmware = (s) => (s.firmware === "uefi" ? "UEFI" : "Legacy BIOS"), disc = (s) => s.iso ?? "no disc";
  return [a.cores !== b.cores && `${plural(b.cores, "core")} instead of ${a.cores}`, a.memory_mib !== b.memory_mib && `${mib(b.memory_mib)} of memory instead of ${mib(a.memory_mib)}`,
    a.iso !== b.iso && `${disc(b)} in the drive instead of ${disc(a)}`, a.boot !== b.boot && `boots first from ${{ disk: "the disk", cdrom: "the disc", device: "the devices of the node that it has" }[b.boot]}`, a.firmware !== b.firmware && `${firmware(b)} instead of ${firmware(a)}`,
    !same(a.networks, b.networks) && "other network cards", !same(a.screen, b.screen) && "another screen or pointer",
    (a.system ?? "other") !== (b.system ?? "other") && (b.system === "windows" ? "prepared for Windows" : "no longer prepared for Windows")].filter(Boolean);
}
/** Writes in the form that this card goes to that network, as whoever opened it would do by hand. Its fixed addresses are of the other one. */
function moveCard(form, { card, network, note }) {
  const el = form.querySelectorAll(".cards > .card")[card], set = (name, v) => { const x = el?.querySelector(`[name=${name}]`); if (x) { x.value = v; x.dispatchEvent(new Event("change", { bubbles: true })); } return x; };
  set("net", "named");
  if (set("network", network)?.value !== network) throw new Error(`This card cannot be put on ${network} from here`);
  set("addresses", "");
  el.querySelector("[name=network]").focus({ preventScroll: true });
  // What it means is read beside the card, and before anything can be saved.
  el.prepend(note);
  el.scrollIntoView({ block: "start" });
}
/** Also while it runs: what cannot change then waits for its next start, and it says which before saving. `chosen` is a card that is
 * already asked to go to another network, with a note of what that means. */
export const editVm = (vm, chosen) => attempt((async () => {
  const N = vm.home, [isos, node, names, systems, kinds] = await Promise.all([api(`${N.base}/isos`), api(`${N.base}/node`), networkNames(N), loadSystems(N), isArm(vm.settings) ? null : readProcessors(N)]);
  const live = vm.status !== "stopped" || Boolean(vm.suspended), now = vm.settings, s = live ? vm.next ?? now : now;
  const note = h("textarea", { name: "note", rows: 3, maxlength: 2000, class: "prose", placeholder: "Who to ask, what it is for" });
  note.value = now.note ?? "";
  const plan = live && changePlan(vm, (f) => readSettings(f, s));
  // Said and not prevented: the machine may be about to go to a larger node.
  const tooBig = h("div", { class: "hints", role: "status" }), size = () => {
    const { cores, memory } = form.elements;
    tooBig.textContent = [Number(cores.value) > node.cores && `The node has ${plural(node.cores, "core")}, less than that.`, memory.value * 2 ** 30 > node.memory_total && `The node has ${bytes(node.memory_total)} of memory: with more than that it will not start.`].filter(Boolean).join(" ");
  };
  const system = !s.arch && !systems.older && s.system !== "android" && systemField(systems.list, now.os ?? "", s.system === "windows" ? "Windows, without saying which" : "Not said. Write a part of its name");
  const back = btn("Use what is recommended for it", () => recommend(form, recommended(form.elements.system.value), vm), "plain");
  const { form } = openDialog(`Settings of ${now.name}`, [
    group("Machine", field("Name", "name", { maxlength: 63, ...NAME, value: now.name, autocomplete: "off" }), tagsField(now.tags ?? []), h("label", { class: "tall" }, h("span", {}, "Note"), note)),
    autostartGroup(now.autostart),
    vm.suspended && h("p", { class: "next" }, h("b", {}, "It is suspended."), " What you change below is kept, and used when it starts from zero."),
    group("Size", ...sizeFields(s, node), tooBig, node.memory_returns && !s.arch && [giveField(s.give_back), h("p", { class: "muted" }, RETURNS)]),
    resourceGroup(vm),
    !s.arch && group("System", system ? [system.el, h("div", { class: "hints" }, h("div", {}, back))] : select("System inside", "flag", [["other", "Linux, BSD or another"], ["windows", "Windows"], ...(s.system === "android" ? [["android", "Android, prepared here"]] : [])], s.system ?? "other"),
      h("p", { class: "muted" }, "What is recommended comes from which one it is. Windows is told that it runs in a virtual machine, and so it costs the node less. Other systems need nothing here."),
      select("Virtual machines inside it", "nested", [["", "No"], ["on", "Yes"]], s.nested === false ? "" : "on"),
      h("p", { class: "muted" }, "Only for a system that runs its own, as Hyper-V, WSL 2, Docker Desktop or the memory integrity of Windows do: it opens one more part of the kernel of the node to that system. Only an administrator of the whole node can turn it on.")),
    processorFields(kinds, s, () => (recommended(form.elements.system?.value)?.system ?? form.elements.flag?.value ?? s.system) === "windows"),
    group("Startup", startupFields(live ? vm : { ...vm, next: null }, node, isos)),
    group("Screen", seenFields(s)),
    networkGroup(s.networks, s === vm.next ? vm.next_macs ?? vm.macs : vm.macs, node, names),
    plan && plan.el,
  ], "Save", (f) => (plan ? plan.save(readSettings(f, s)) : saveSettings(vm, readSettings(f, s))), { wide: true });
  if (isArm(now)) fitTo(form, true);
  needMemory(form, s);
  form.addEventListener("input", size);
  size();
  if (system) { const see = () => { back.hidden = !form.elements.system.value; }; form.addEventListener("change", see); see(); }
  if (chosen) moveCard(form, chosen);
  if (plan) plan.follow(form);
})());
