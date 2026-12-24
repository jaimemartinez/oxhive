// The settings of a machine: the form to create one and to change it.

import { api, attempt, btn, bytes, field, h, openDialog, run, select } from "./lib.js";
import { showMenu } from "./widgets.js";
import { everywhere, limitTo } from "./users.js";
import { fleet, reached } from "./nodes.js";
import { namedFields, networkNames, readNamed } from "./networks.js";
import { locationField, readLocation, readyStorage } from "./storage.js";
import { followFirmware, presetField, readSecurity, securityFields, securityMark } from "./security.js";

export const post = (path, body) => run(path, { method: "POST", body });
export const NAME = { pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore" };
export const group = (title, ...content) => h("fieldset", {}, h("legend", {}, title), content);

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

export const diskFields = (size, N) => [
  field("Size", "size", { type: "number", min: 1, max: 16384, value: size }, "GiB"),
  select("Bus", "bus", [["virtio", "VirtIO, fastest"], ["sata", "SATA, most compatible"]], "virtio"), locationField(N)];
export const readDisk = (f) => ({ size_gib: Number(f.get("size")), bus: f.get("bus"), location: readLocation(f) });

export const newVm = (N) => attempt((async () => openDialog(fleet.several() ? `New machine on ${N.name}` : "New machine", await settingsFields(null, true, N), "Create", (f) =>
  post(`${N.base}/vms`, { settings: readSettings(f), disks: [readDisk(f)] }), { wide: true }))());
/** The nodes where a machine can be created now. */
export const makers = () => fleet.list().filter((N) => reached(N) && limitTo(N.limit, () => everywhere("administrator")));
/** Asks where first, if there is more than one place. */
export function chooseNode(e) {
  const r = e.currentTarget.getBoundingClientRect(), list = makers();
  if (list.length === 1) newVm(list[0]);
  else showMenu(r.right - 200, r.bottom + 4, list.map((N) => ({ label: `On ${N.name}…`, icon: "node", run: () => newVm(N) })), e.currentTarget);
}
const saveVm = (vm, settings) => run(vm.url, { method: "PUT", body: settings });
/** While it runs, only its automatic start can be changed. */
export const editVm = (vm) => (vm.status === "stopped"
  ? attempt((async () => openDialog(`Settings of ${vm.settings.name}`, await settingsFields(vm), "Save", (f) => saveVm(vm, readSettings(f, vm.settings)), { wide: true }))())
  : openDialog(`Settings of ${vm.settings.name}`, [h("p", { class: "muted" }, "Shut the machine down to change the rest."), autostartGroup(vm.settings.autostart)],
    "Save", (f) => saveVm(vm, { ...vm.settings, autostart: readAutostart(f) })));
