// Which system a machine carries, and what is recommended for it. The values are of the node (`GET /systems`): here they are only used.

import { api, attempt, btn, h, mib, openDialog, plural, save, saved } from "./lib.js";
import { guess } from "./discs.js";
import { calledSo, drawMark } from "./marks.js";
import { fleet } from "./nodes.js";
import { can } from "./users.js";
import { inFront, saveSettings } from "./together.js";

/** The network cards that a machine may have, with the names that they have in Proxmox VE and in VMware. */
export const NICS = {
  virtio: { name: "VirtIO, the fastest", about: "Linux and BSD have its driver. Windows needs that of the VirtIO disc." },
  e1000e: { name: "Intel e1000e (82574L)", about: "For Windows 8, Windows Server 2012 and newer, until they have the drivers of VirtIO." },
  e1000: { name: "Intel e1000 (82540EM, PRO/1000)", about: "For Windows Vista and 7, Windows Server 2003 to 2008 R2, and an old Linux." },
  rtl8139: { name: "Realtek RTL8139", about: "For Windows from 2000 to XP, DOS and other old systems. 100 Mbit per second." },
  vmxnet3: { name: "VMware vmxnet3", about: "For a machine that comes from VMware and has its driver. Few people look for faults in it: change it for VirtIO when you can." },
};
export const nicName = (model) => NICS[model || "virtio"]?.name.split(/[,(]/)[0].trim() ?? model;

const known = new Map(), lists = new Map();
/** Those of a node. One with an older version has none and does not know what they are: then they are those of here, and `older`. */
export async function loadSystems(N) {
  if (lists.has(N.base)) return lists.get(N.base);
  let list, older = false;
  try { list = await api(`${N.base}/systems`); } catch (e) {
    const own = fleet.own();
    if (e.status !== 404 || !own || own.base === N.base) throw e;
    [list, older] = [await api(`${own.base}/systems`), true];
  }
  list.forEach((r) => known.set(r.id, r));
  const all = { list, older };
  // It may be updated while the page is open.
  if (!older) lists.set(N.base, all);
  return all;
}
export const recommended = (id) => known.get(id);

const plain = (t) => t.toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "");
/** Writing a part of any word finds it. The value goes in a hidden field called `system`. `none` is what is read while there is nothing chosen. */
export function systemField(list, value, none = "Write a part of its name") {
  const kept = h("input", { type: "hidden", name: "system", value });
  const input = h("input", { type: "text", role: "combobox", "aria-label": "System", "aria-expanded": "false", "aria-controls": "systems", "aria-autocomplete": "list", autocomplete: "off", spellcheck: "false", placeholder: none });
  const out = h("div", { id: "systems", class: "os-list", role: "listbox", "aria-label": "Systems", hidden: true });
  let found = [], at = -1;
  const written = () => recommended(kept.value)?.name ?? "";
  function close() {
    out.hidden = true;
    input.setAttribute("aria-expanded", "false");
    input.removeAttribute("aria-activedescendant");
    input.value = written();
  }
  function mark() {
    [...out.querySelectorAll("[role=option]")].forEach((o, i) => {
      o.setAttribute("aria-selected", String(i === at));
      if (i !== at) return;
      input.setAttribute("aria-activedescendant", o.id);
      o.scrollIntoView({ block: "nearest" });
    });
  }
  function choose(id) {
    kept.value = id;
    input.setCustomValidity?.(id || !input.required ? "" : "Choose which system it is");
    close();
  }
  const pick = (r) => { choose(r.id); kept.dispatchEvent(new Event("change", { bubbles: true })); };
  function open(all) {
    const words = all ? [] : plain(input.value).split(/\s+/).filter(Boolean);
    const some = list.filter((r) => words.every((w) => plain(`${r.name} ${r.group} ${r.words ?? ""}`).includes(w)));
    const groups = [...new Set(some.map((r) => r.group))].map((g) => [g, some.filter((r) => r.group === g)]);
    // Together, although in the list one is apart from its group.
    found = groups.flatMap(([, l]) => l);
    at = all ? found.findIndex((r) => r.id === kept.value) : found.length ? 0 : -1;
    out.replaceChildren(...(found.length ? groups.map(([g, l]) => h("div", { role: "group", "aria-label": g }, h("p", { "aria-hidden": "true" }, g), l.map((r) =>
      h("div", { role: "option", id: `system-${r.id}`, "aria-selected": "false", onclick: () => { pick(r); input.focus(); } }, drawMark(calledSo(r.id)), r.name))))
      : [h("p", { role: "status" }, "None is called so. Choose “Another, or not known”.")]));
    out.hidden = false;
    input.setAttribute("aria-expanded", "true");
    mark();
  }
  input.addEventListener("input", (e) => { e.stopPropagation(); open(false); });
  input.addEventListener("click", () => { if (out.hidden) { open(true); input.select(); } });
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (out.hidden) return open(true);
      if (found.length) at = (at + (e.key === "ArrowDown" ? 1 : at < 0 ? 0 : -1) + found.length) % found.length;
      mark();
    } else if (!out.hidden && e.key === "Enter") { e.preventDefault(); if (found[at]) pick(found[at]); }
    // The dialog stays open.
    else if (!out.hidden && e.key === "Escape") { e.preventDefault(); e.stopPropagation(); close(); }
  });
  // What is pressed in the list must not lose it before it counts.
  out.addEventListener("mousedown", (e) => e.preventDefault());
  input.addEventListener("blur", close);
  input.value = written();
  const el = h("div", { class: "row" }, h("span", { "aria-hidden": "true" }, "System"), h("div", {}, input, out, kept));
  return { el, choose, must() { input.required = true; choose(kept.value); } };
}

/** What the form says of the system. `old`, the settings that there were. */
export function readSystem(f, old) {
  const was = { system: old?.system ?? "other", ...(old?.os && { os: old.os }) };
  if (f.has("flag")) return { ...was, system: f.get("flag") };
  const r = f.has("system") && recommended(f.get("system"));
  return r ? { system: r.system, os: r.id } : was;
}

/** The video card for the firmware that it has. */
export const videoOf = (r, firmware) => (firmware === "bios" ? r.video_bios : null) ?? r.video;
/** The network card that is best for it now. `ready`: it has its drivers already. */
export const nicOf = (r, ready) => (r.later && ready ? "virtio" : r.card);

const answers = (vm) => Boolean(vm.agent?.os);
/** What it says that it is counts only if nobody chose it. */
const systemOf = (vm, list) => recommended(vm.settings.os) ?? recommended(guess(vm.agent?.os ?? "", list));

/** What is far from what is recommended for it: `why`, `text` of what changes, and `put` to do it. Only what costs something. */
export function far(vm, r) {
  const s = vm.next ?? vm.settings, arm = s.arch === "aarch64", out = [], [cores, memory] = r.least;
  if (s.cores < cores) out.push({ why: `it has ${plural(s.cores, "core")} and needs ${cores}`, text: `${plural(r.cores, "core")} instead of ${s.cores}`, put: (x) => { x.cores = r.cores; } });
  if (s.memory_mib < memory) out.push({ why: `it has ${mib(s.memory_mib)} of memory and needs ${mib(memory)}`, text: `${mib(r.memory_mib)} of memory instead of ${mib(s.memory_mib)}`, put: (x) => { x.memory_mib = r.memory_mib; } });
  if (r.most_mib && s.memory_mib > r.most_mib) out.push({ why: `it may not use more than ${mib(r.most_mib)} of its ${mib(s.memory_mib)} of memory`, text: `${mib(r.most_mib)} of memory instead of ${mib(s.memory_mib)}`, put: (x) => { x.memory_mib = r.most_mib; } });
  if (!arm && r.system === "windows" && s.system !== "windows") out.push({ why: "it is not prepared for Windows", text: "Prepared for Windows, which costs the node less", put: (x) => { x.system = "windows"; } });
  if (!arm && nicOf(r, answers(vm)) === "virtio" && s.networks.some((c) => c.model && c.model !== "virtio")) out.push({ why: "its network card is a slow one", text: "Its network card will be VirtIO, the fast one", nic: true, put: (x) => { x.networks.forEach((c) => { c.model = "virtio"; }); } });
  return out;
}

function apply(vm, r, all) {
  const live = vm.status !== "stopped" || Boolean(vm.suspended), nic = all.some((x) => x.nic), sata = vm.disks.some((d) => d.bus !== "virtio") && (r.later || r.bus === "virtio");
  openDialog(`What is recommended for ${r.name}`, [
    h("ul", { class: "notes" }, all.map((x) => h("li", { class: "plain" }, x.text))),
    nic && h("p", {}, r.later ? "Windows needs its driver first: it comes with virtio-win-guest-tools. The new card is another one for Windows, so a fixed address has to be written again."
      : "It may have another name inside, and a fixed address has to be written again there."),
    nic && h("p", { class: "muted" }, "If it has no network afterwards, choose the card that it had in Edit."),
    sata && h("p", { class: "muted" }, `Its disk can be VirtIO too, which is faster. That is apart, in the menu of the disk, ${r.later ? "because Windows has to be prepared before" : "with the machine off"}.`),
    h("p", { class: "muted" }, live ? "It is used when the machine is shut down and started from here." : "It is used from its next start."),
  ], "Apply", async () => {
    const x = structuredClone(inFront(vm, live));
    all.forEach((c) => c.put(x));
    await saveSettings(vm, { ...x, os: r.id }, { at: live && "next-start" });
  });
}

/** One line at most, for its page, and none once somebody says that it is fine so. Fills `el`. */
export function farNote(vm, el) {
  const had = lists.get(vm.home.base);
  if (!had && !el.dataset.asked) { el.dataset.asked = "1"; loadSystems(vm.home).catch(() => {}); }
  const r = had && !vm.template && !vm.unread && can("administrator", "vm-configure", vm.id) && systemOf(vm, had.list), all = r ? far(vm, r) : [];
  const which = JSON.stringify([r?.id, all.map((x) => x.why)]), key = `fine:${vm.home.name}/${vm.id}`, now = all.length && saved(key) !== which ? which : "";
  if ((el.dataset.key ?? "") === now) return;
  el.dataset.key = now;
  el.replaceChildren(...(now ? [h("li", { class: "plain" }, h("p", {}, `This is far from what is recommended for ${r.name}: ${all.map((x) => x.why).join(", ")}.`),
    h("div", { class: "line" }, btn("See what would change…", () => attempt((async () => apply(vm, r, all))()), "plain"), btn("It is fine so", () => { save(key, which); el.dataset.key = ""; el.replaceChildren(); }, "plain")))] : []));
}
