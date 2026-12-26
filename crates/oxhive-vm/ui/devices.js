// The devices of the node that a machine has: chosen by what they are and what they do, with what is
// lost said before. The list looks again while it is open, so plugging one in is enough to find it.

import { api, ask, attempt, btn, h, head, openDialog, run, state } from "./lib.js";
import { beyond, can, everywhere } from "./users.js";
import { menuButton, table } from "./widgets.js";
import { off, onLinux } from "./steps.js";
import { reached } from "./nodes.js";

const ON = "sudo systemctl enable --now oxhive-devices.socket", ROOM = 3, CARDS = 4;
const STATES = { attached: ["running", "Plugged in"], ready: ["stopped", "Ready for its start"], missing: ["warn", "Not there"], refused: ["warn", "Not given"], unknown: ["unknown", "Not known"] };
const card = (d) => String(d.device ?? d.port).startsWith("pci:"), kind = (d) => (d.what !== "Other" ? d.what : card(d) ? "Card" : "USB device");
const LOST = [
  "It cannot move to another node while it has the device: it is taken away first.",
  "High availability cannot protect it: another node does not have the device.",
  "Its backups and snapshots have its disks, and nothing of what is in the device.",
  "The node and the other machines cannot use the device until it is taken away.",
];

/** What another node says is only taken with the shape that the page expects. */
async function load(N) {
  const v = await api(`${N.base}/devices`, { signal: AbortSignal.timeout(20000) }).catch((e) => (N.base && [403, 404].includes(e.status) ? { state: "old" } : { state: "error", message: e.message }));
  if (v.state === "ok" && !Array.isArray(v.data)) return { state: "error", message: "The answer is not understood" };
  if (v.state === "ok") v.data = v.data.map((d) => ({ ...d, name: String(d.name), what: String(d.what), place: String(d.place), port: String(d.port), notes: Array.isArray(d.notes) ? d.notes.map(String) : [] }));
  return v;
}
/** Why there is no list. */
const without = (N, d) => (d.state === "old" ? off("That node does not give devices", "It runs an older version, or your role there does not include this.", "Its machines are not affected.")
  : d.state === "absent" ? (onLinux(N) ? off("Devices are not given on this node", "A service of the node takes a device from it, gives it to a machine and brings it back. It is not running.", "The machines without devices are not affected.", [["Start it. It needs the package of Oxhive.", ON]])
    : off("Devices cannot be given on Windows", "Only a node with Linux can give its devices to machines.", "The machines are not affected."))
    : off("The devices are not known", d.message, "", onLinux(N) && [["See what the service says.", "journalctl -u oxhive-devices -n 50 --no-pager"]]));
const nameIn = (N, id) => N.vms.find((v) => v.id === id)?.settings.name ?? `machine ${id}`;
const refused = (N, d) => (d.vm ? `It is of ${nameIn(N, d.vm)}` : d.why);

function give(N, vm) {
  const list = h("div", { class: "choices whole", role: "radiogroup", "aria-label": "Devices" }), known = h("div", { class: "fields inner", hidden: true }), all = new Map();
  let first = null, key = "", timer = 0, chosen = null, open = true;
  const count = (c) => (vm.devices ?? []).filter((d) => card(d) === c).length;
  const cards = vm.status !== "stopped" ? "Switch the machine off to give it a card" : count(true) >= CARDS ? "The machine has no room for more cards" : null, ports = count(false) >= ROOM ? "The machine has no room for more USB devices" : null;
  const pick = (port) => {
    chosen = port;
    const d = all.get(port);
    known.hidden = !d;
    if (!d) return;
    const itself = d.serial && !d.twins;
    known.replaceChildren(...(card(d) ? [h("p", { class: "muted" }, "It is known by its slot: if it is moved to another one, it has to be given again.")] : [
      h("label", { class: "check" }, h("input", { type: "radio", name: "by", value: "serial", checked: Boolean(itself), disabled: !itself }), h("span", {}, "This device, in any port", !itself && h("small", { class: "muted" }, d.twins ? " Another one has the same serial number" : " It has no serial number to know it by"))),
      h("label", { class: "check" }, h("input", { type: "radio", name: "by", value: "port", checked: !itself }), h("span", {}, "One of this model, only in the port where it is now"))]),
      h("label", { class: "check" }, h("input", { type: "checkbox", name: "optional", value: "1" }), h("span", {}, "Start the machine also when it is not there")),
      h("ul", { class: "notes" }, [...d.notes.map((n) => `${n}.`), ...LOST].map((t) => h("li", {}, t))));
  };
  const draw = (v) => {
    if (v.state !== "ok") { list.replaceChildren(without(N, v)); key = ""; return; }
    first ??= new Set(v.data.map((d) => d.port));
    const now = JSON.stringify(v.data);
    if (now === key) return;
    key = now;
    all.clear();
    const rows = v.data.map((d) => ({ d, why: refused(N, d) ?? (card(d) ? cards : ports), fresh: !first.has(d.port) })).sort((a, b) => Boolean(a.why) - Boolean(b.why) || b.fresh - a.fresh || a.d.name.localeCompare(b.d.name));
    rows.filter((r) => !r.why).forEach((r) => all.set(r.d.port, r.d));
    const focused = list.contains(document.activeElement);
    list.replaceChildren(...(rows.length ? rows.map(({ d, why, fresh }) => h("label", { class: "check" },
      h("input", { type: "radio", name: "device", value: d.port, disabled: Boolean(why), checked: !why && chosen === d.port, onchange: () => pick(d.port) }),
      h("span", {}, `${kind(d)}, ${d.name}`, h("small", { class: "muted" }, ` ${d.place}${fresh ? ", plugged in just now" : ""}${why ? `. ${why}` : ""}`)))) : [h("p", { class: "muted" }, "Nothing is plugged in.")]));
    if (chosen && !all.has(chosen)) pick(null);
    if (focused) (list.querySelector("input:checked") ?? list.querySelector("input:enabled"))?.focus();
  };
  const look = async () => { const v = await load(N); if (!open) return; draw(v); timer = setTimeout(look, 2000); };
  openDialog(`Give a device to ${vm.settings.name}`, [h("p", {}, "If you do not know which USB device it is, unplug it and plug it in again: the list shows it."), list, known], "Give", async (f) => {
    const d = all.get(f.get("device"));
    if (!d) throw new Error("Choose a device");
    await run(`${vm.url}/devices`, { method: "POST", body: { device: f.get("by") === "serial" ? d.serial : d.port, optional: Boolean(f.get("optional")) } });
  }, { wide: true, onclose: () => { open = false; clearTimeout(timer); } });
  list.append(h("p", { class: "muted" }, "Looking at what is plugged in"));
  look();
}

const how = (vm, d) => vm.device_states?.find((s) => s.slot === d.slot) ?? { state: "unknown" };
export const devicesKey = (vm) => JSON.stringify([vm.devices, vm.device_states]);
/** Whether a system can be in it: the server says the same. */
export const mayStart = (d) => ["Drive", "NVMe drive", "Drive controller"].includes(d.what);
/** What its firmware tries, in its order. A network card is always the last. */
export function startsFrom({ settings: s, disks, devices }) {
  const own = disks.length && (disks.length > 1 ? "its disks" : "its disk"), disc = s.iso && `the disc ${s.iso}`, given = (devices ?? []).filter(mayStart).map((d) => d.name);
  const all = { disk: [own, disc, ...given], cdrom: [disc, own, ...given], device: [...given, own, disc] }[s.boot].concat((devices ?? []).filter((d) => d.what === "Network card").map((d) => d.name)).filter(Boolean).join(", then ");
  return all ? all[0].toUpperCase() + all.slice(1) : "Nothing: it has no disk and no disc";
}
/** What goes in the page of the machine. Nothing if it has none and none can be given. */
export function devicePanel(S, vm) {
  const mine = vm.devices ?? [], may = can("administrator", "vm-configure", vm.id), giver = may && everywhere("administrator", "devices-use");
  if (!mine.length && !(giver && onLinux(S))) return null;
  const no = !reached(S) ? `${S.name} does not answer` : vm.migration && "It is being moved to another node";
  const menu = (d) => [
    { label: d.optional ? "Do not start without it" : "Start also without it", icon: "play", why: no, run: () => attempt(api(`${vm.url}/devices/${d.slot}`, { method: "PUT", body: { optional: !d.optional } })) },
    { label: "Take away…", icon: "trash", why: no || (card(d) && vm.status !== "stopped" && "Switch the machine off first"), run: () => ask(`Take ${d.name} away from ${vm.settings.name}`, vm.status === "stopped" ? "The node can use it again." : "For its system it is like unplugging it: eject it there first if it is a drive. The node can use it again.", "Take away", () => run(`${vm.url}/devices/${d.slot}`, { method: "DELETE" })) },
  ];
  const row = (d) => {
    const s = how(vm, d), [shape, word] = STATES[s.state] ?? STATES.unknown;
    return h("li", {}, h("span", { class: "grow" }, d.name, h("small", {}, [kind(d), d.optional && "not needed to start"].filter(Boolean).join(", ")), s.why && s.state !== "missing" && h("small", {}, s.why)), state(shape, word), may && menuButton(() => menu(d), `Actions for ${d.name}`));
  };
  return [h("header", {}, h("h2", {}, "Devices"), btn("Give…", () => give(S, vm), "plain", { why: !may ? beyond("administrator", "vm-configure") : !giver ? "The devices are of the node, and your role is only for some of its machines" : no || (vm.template ? "Turn it back into a machine first" : vm.protected ? "High availability protects it: remove its protection first" : mine.length >= ROOM + CARDS && `It already has ${mine.length} devices, the most a machine can have`) })),
    mine.length ? h("ul", {}, mine.map(row)) : h("p", { class: "muted" }, "None. A USB device or a card of the node can be given to it")];
}

/** Starts it and, if one of its devices is what keeps it from starting, lets the person decide. */
export async function startWith(vm, start) {
  try { await start(); } catch (e) {
    if (!vm.devices?.length || !can("operator", "vm-power", vm.id)) throw e;
    const now = await api(vm.url).catch(() => null), lacks = (now?.devices ?? []).filter((d) => !d.optional && ["missing", "refused", "unknown"].includes(how(now, d).state));
    if (now?.status !== "stopped" || !lacks.length) throw e;
    const one = lacks.length === 1;
    openDialog(`${vm.settings.name} has not started`, [
      h("p", {}, one ? "It needs a device that the node cannot give it now." : "It needs devices that the node cannot give it now."),
      h("ul", { class: "notes named" }, lacks.map((d) => h("li", {}, `${d.name} (${kind(d)}): ${how(now, d).why ?? "not known why"}`))),
      h("p", { class: "muted" }, `Put it right and start it again, or start it without ${one ? "it" : "them"}. ${lacks.some(card) ? "A USB device is given to it as soon as it can be, and a card at its next start." : "What is missing is given to it as soon as it can be."}`),
    ], one ? "Start without it" : "Start without them", () => run(`${vm.url}/power/start-without-devices`, { method: "POST" }));
  }
}

/** All those of the node, and who has each one. */
export function devicesPage(N) {
  const out = h("div");
  let shown = "";
  const sign = (d) => (d.vm ? ["running", nameIn(N, d.vm)] : d.why ? ["stopped", "The node uses it"] : ["stopped", "Free"]);
  const list = table({
    label: "Devices", id: (d) => d.port, sort: "name", name: (d) => d.name,
    columns: [
      { id: "name", label: "Device", value: (d) => d.name, cell: (d) => h("div", { class: "alert-text tight" }, d.name, h("small", {}, kind(d))) },
      { id: "place", label: "Where", hide: "narrow", value: (d) => d.place },
      { id: "who", label: "Used by", value: (d) => sign(d)[1], sig: (d) => `${sign(d)} ${d.why}`, cell: (d) => h("div", { class: "alert-text" }, d.vm ? h("a", { href: `${N.link}/vm/${d.vm}` }, sign(d)[1]) : state(...sign(d)), !d.vm && d.why && h("small", {}, d.why)) },
    ],
    empty: () => h("p", {}, "Nothing is plugged in."),
  });
  let at = 0;
  return {
    el: [head("Devices", h("p", { class: "muted" }, "The USB devices and the cards of this node. Give one to a machine in the page of the machine")), out],
    async update() {
      if (Date.now() - at < 3000) return;
      at = Date.now();
      const d = await load(N), key = `${d.state} ${d.message}`;
      if (key !== shown) { shown = key; out.replaceChildren(d.state === "ok" ? list.el : without(N, d)); }
      if (d.state === "ok") list.set(d.data);
    },
  };
}
