// Copies of a machine while it runs: making them, what is still of the original, and what they share.

import { api, ask, attempt, btn, bytes, date, field, h, openDialog, pct, plural } from "./lib.js";
import { comesProtected } from "./looks.js";
import { NAME, post } from "./settings.js";
import { copiedField, readCopied, readyStorage } from "./storage.js";
import { can, everywhere } from "./users.js";
import { meter } from "./widgets.js";

const check = (name, checked, title, text) => h("label", { class: "check" }, h("input", { type: "checkbox", name, checked }), h("span", {}, title, h("small", {}, text)));

export async function copyRunning(vm) {
  await readyStorage(vm.home);
  const s = vm.settings, cards = s.networks.length, tpm = s.tpm, size = vm.disks.reduce((n, d) => n + d.size_gib, 0) * 2 ** 30;
  // Of the locations of its disks, the one with less room.
  const least = vm.home.storage.filter((l) => l.free != null && vm.disks.some((d) => (d.place?.location ?? "") === (l.name ?? ""))).sort((a, b) => a.free - b.free)[0];
  const { form } = openDialog(`Copy ${s.name} as it is now`, [
    h("p", {}, `${s.name} goes on running. Each copy starts from the disks as they are at this instant, as after a power cut, and not from its memory. If its guest agent answers, its files are at rest first.`),
    field("Name", "name", { ...NAME, maxlength: 60, value: `${s.name}-copy`.slice(0, 60), autocomplete: "off" }),
    field("How many", "count", { type: "number", min: 1, max: 20, value: 1 }),
    h("p", { class: "muted", "data-names": "" }),
    copiedField(vm.home, "The same place as the original"),
    check("start", true, "Start them", cards ? "Each one believes that it is the original, so its network cards are connected to nothing until it has another name and identity." : "It has no network cards."),
    check("separate", false, "Give them disks of their own", `Copies everything in the background, up to ${bytes(size)} for each one. Without it they share what they have in common: they take up almost nothing, but the original cannot be deleted or moved while they do. It can also be done later.`),
    h("p", { class: "muted" }, `While any copy shares its disks, what ${s.name} had at this instant is kept: it takes up more by as much as it rewrites, at most ${bytes(size)}.${least ? ` ${least.name ?? "Its location"} has ${bytes(least.free)} free.` : ""} Its page says how much it is.`),
    comesProtected(),
    tpm && h("p", { class: "alert-text" }, "Each copy gets its own TPM, empty. If the disk is encrypted with it, the copy asks for the recovery key when it starts."),
  ], "Copy", (f) => post(`${vm.url}/copies`, { name: f.get("name"), count: Number(f.get("count")), start: f.has("start"), separate: f.has("separate"), locations: readCopied(f) }), { wide: true });
  const say = () => {
    const n = Number(form.elements.count.value), name = form.elements.name.value;
    form.querySelector("[data-names]").textContent = n > 1 && name ? `They will be ${name}-1 ${n === 2 ? "and" : "to"} ${name}-${n}.` : "";
  };
  form.addEventListener("input", say);
}

const separateOne = (vm) => ask(`Separate ${vm.settings.name}`, "What it shares is copied to disks of its own in the background, while it goes on as it is. Then the two machines have nothing in common.", "Separate", () => post(`${vm.url}/separate`));
const separateAll = (vm) => ask(`Separate the copies of ${vm.settings.name}`, "What they share is copied to disks of their own in the background, one after another or together, and all of them go on running. They take up as much as the original did.", "Separate", () => post(`${vm.url}/copies/separate`));

const list = (title, items) => items.length > 0 && h("details", {}, h("summary", {}, title), h("ul", {}, items.map((x) => h("li", {}, x))));

/** Of a copy, until somebody knows what it still has of the original. */
function apart(vm) {
  const a = vm.apart;
  if (!a) return [];
  const mine = can("administrator", "vm-configure", vm.id), off = vm.status === "stopped", connect = () => api(`${vm.url}/connect`, { method: "POST" });
  const same = list("What it still has of the original", a.same), changed = list("What is new in it", a.changed);
  if (a.joined && (a.connected || off)) return [h("li", { class: "plain" }, h("p", {}, off ? "This copy will have its networks when it starts." : "This copy is another machine, and is on its networks."), changed, same,
    mine && a.connected && h("div", { class: "line" }, btn("Understood", () => attempt(connect()), "plain")))];
  if (a.joined) return [h("li", {}, h("p", {}, a.restarting ? "Its system is being asked to shut down, and then this copy starts again on its networks." : `${a.why ?? "This copy gets its networks when it is switched off and started again"}.`), changed, same,
    !a.restarting && mine && h("div", { class: "tools" }, btn("Switch it off and start it…", () => ask(`Switch off ${vm.settings.name}`, "It is as cutting its power, and then it starts on its networks.", "Switch off and start", async () => { await post(`${vm.url}/power/stop`); await post(`${vm.url}/power/start`); }))))];
  const waits = a.state === "waiting";
  return [h("li", {}, h("p", {}, "This copy believes that it is the original, so its network cards are connected to nothing: they seem to work, but nothing leaves them."),
    h("p", {}, waits ? off ? "When it runs, its guest agent gives it another name and identity, and then it is restarted on its networks." : "Its guest agent is being asked to give it another name and identity. Then it is restarted on its networks." : `${a.why}.`),
    changed, same,
    mine && h("div", { class: waits ? "line" : "tools" }, btn("Connect to its networks…", () => ask(`Connect ${vm.settings.name}`, `Two machines with the same address, name or identity disturb each other, and the original is one of them. ${off ? "It has its networks the next time it starts" : "Its system is asked to shut down, and it starts again on its networks"}.`, "Connect", async () => { await connect(); if (!off) attempt(post(`${vm.url}/power/reboot`)); }), waits ? "plain" : "")))];
}

function shares(vm, link) {
  const s = vm.sharing;
  if (!s) return [];
  const p = s.total ? Math.min(99, (s.done / s.total) * 100) : 0, from = link ? ["the machine that it was copied from, ", link, ","] : "the machine that it was copied from";
  const trouble = s.trouble && h("p", { class: "error" }, s.spoiled ? `It will not have disks of its own: ${s.trouble}.` : s.full ? `It does not get disks of its own now: ${s.trouble}. It goes on by itself when there is.` : `It cannot read what it shares now: ${s.trouble}. It goes on by itself when it can.`);
  if (s.separate) return [h("li", {}, h("div", { class: "line" }, h("span", { class: "grow" }, `It is getting disks of its own, ${pct(p)}. Until then it cannot be backed up, copied or moved.`), meter(p)), trouble)];
  return [h("li", { class: "plain" }, h("p", {}, "It shares its disks with ", from, ` as they were on ${date(s.created)}. Until it has its own it cannot be backed up, copied or moved, and has no snapshots.`), trouble,
    !s.spoiled && can("administrator", "vm-configure", vm.id) && h("div", { class: "line" }, btn("Give it disks of its own…", () => separateOne(vm), "plain")))];
}

function shared(vm) {
  const c = vm.copies;
  if (!c) return [];
  const s = c.space, all = everywhere("administrator", "vm-clone") && h("div", { class: "line" }, btn(c.count === 1 ? "Separate it…" : "Separate them…", () => separateAll(vm), "plain"));
  const held = s?.held ? ` What it has rewritten since then is kept for ${c.count === 1 ? "it" : "them"}: ${bytes(s.held)}, and it grows.` : "";
  return [h("li", { class: s?.low ? "" : "plain" }, h("p", {}, `${plural(c.count, "copy", "copies")} ${c.count === 1 ? "shares" : "share"} the disks of this machine. Meanwhile it cannot be deleted or moved.${held}`),
    s?.low && h("p", { class: "alert-text" }, `${s.place} is filling up${s.free == null ? "" : `: ${bytes(s.free)} are free`}. If it fills up this machine stops. Separate ${c.count === 1 ? "the copy" : "the copies"}, or delete ${c.count === 1 ? "it" : "them"}.`), all)];
}

export const copiesNotes = (vm, link) => [...apart(vm), ...shares(vm, link), ...shared(vm)];
/** What is held grows all the time, and that alone does not redraw the page until it says something else. */
export const sharedKey = (vm) => JSON.stringify([vm.apart, vm.sharing && { ...vm.sharing, done: pct(vm.sharing.total ? (vm.sharing.done / vm.sharing.total) * 100 : 0) }, vm.copies?.count, vm.copies?.space?.low, vm.copies?.space?.held && bytes(vm.copies.space.held)]);
