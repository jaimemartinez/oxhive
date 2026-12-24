// Storage locations: where the disks are, and moving them.

import { api, ask, attempt, btn, bytes, field, h, icon, openDialog, pct, run, select, state } from "./lib.js";
import { everywhere } from "./users.js";
import { menuButton, meter, table } from "./widgets.js";

const DATA = "Data folder";
let known = [];
/** Asked now and then: a drive that does not answer takes a few seconds. */
export async function loadStorage() { known = await api("/storage"); }
export const storageProblem = () => known.some((l) => l.problem || l.warnings?.length);
const title = (name) => name ?? DATA;

/** `extra` are choices to put first. Without other locations there is nothing to choose. */
export function locationField(value = "", { label = "Location", name = "location", extra = [] } = {}) {
  const free = (l) => (!l.ready ? ", not available" : l.free === undefined ? "" : `, ${bytes(l.free)} free`);
  const el = select(label, name, [...extra, ...known.map((l) => [l.name ?? "", title(l.name) + free(l)])], value);
  el.hidden = known.length < 2 && !extra.length;
  return el;
}
export const readLocation = (f, name = "location") => f.get(name) || null;

/** For what is made from something else: "*" leaves every disk where it was. */
export const copiedField = (text) => {
  const el = locationField("*", { label: "Store disks in", extra: [["*", text]] });
  el.hidden = known.length < 2;
  return el;
};
export const readCopied = (f) => (f.get("location") === "*" ? [] : [readLocation(f)]);

export const diskPlace = (d) => (d.place ? d.place.location : known.length > 1 ? DATA : null);
export const canMove = () => known.length > 1;

export function moveDisk(vm, i) {
  const at = vm.disks[i].place?.location ?? "";
  const choice = locationField(known.map((l) => l.name ?? "").find((n) => n !== at), { label: "Move to" });
  choice.querySelector(`option[value="${CSS.escape(at)}"]`)?.remove();
  openDialog(`Move disk ${i} of ${vm.settings.name}`, [
    choice,
    h("p", { class: "muted" }, vm.status === "stopped" ? "The copy is read back and compared before the original is deleted. The machine cannot start meanwhile."
      : "The machine goes on running. The original is deleted once the machine uses the new disk. Disks with snapshots can only be moved with the machine stopped."),
  // Without waiting for it: the progress is on the page.
  ], "Move", (f) => { attempt(run(`/vms/${vm.id}/disks/${i}/move`, { method: "POST", body: { location: readLocation(f) } })); });
}

const share = (p) => (p.total ? Math.min(99, (p.done / p.total) * 100) : 0);
export const diskMoveProgress = (vm, allowed) => h("p", { class: "use" }, `Moving a disk, ${pct(share(vm.disk_move))}`, meter(share(vm.disk_move)),
  btn("Cancel", () => attempt(api(`/vms/${vm.id}/move/cancel`, { method: "POST" })), "plain", { disabled: !allowed }));

export function storagePage() {
  const notes = h("ul", { class: "notes" });
  const add = () => openDialog("Add location", [
    field("Name", "name", { maxlength: 32, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore", autocomplete: "off" }),
    field("Folder", "path", { maxlength: 1000, placeholder: "/mnt/disks", autocomplete: "off", spellcheck: "false" }),
    h("p", { class: "muted" }, "A folder of this node on any drive, including network drives that the system has mounted. Mount it first: Oxhive leaves a mark in it, and never writes there if the mark is missing."),
  ], "Add", (f) => run("/storage", { method: "POST", body: { name: f.get("name"), path: f.get("path").trim() } }));
  const menu = (l) => [{ label: "Remove…", icon: "trash", danger: true, enabled: l.name !== null && l.disks === 0 && everywhere("administrator"),
    run: () => ask(`Remove ${l.name}`, "Oxhive stops using this location. The folder and what is in it stay as they are.", "Remove", () => run(`/storage/${encodeURIComponent(l.name)}`, { method: "DELETE" })) }];
  const used = (l) => (l.total ? ((l.total - l.free) / l.total) * 100 : 0);
  const list = table({
    label: "Locations", id: (l) => l.name ?? "",
    columns: [
      { id: "name", label: "Name", value: (l) => title(l.name) },
      { id: "state", label: "State", value: (l) => (l.problem ? "Not available" : l.warnings.length ? "Needs attention" : "Ready"), cell: (l) => (l.problem ? state("failed", "Not available") : l.warnings.length ? state("busy", "Needs attention") : state("running", "Ready")) },
      { id: "path", label: "Folder", hide: "medium", value: (l) => l.path, sig: (l) => `${l.path} ${l.kind}`, cell: (l) => [l.path, l.kind && h("span", { class: "muted" }, ` ${l.kind}`)] },
      { id: "disks", label: "Disks", num: true, value: (l) => l.disks },
      { id: "written", label: "Stored", num: true, hide: "medium", value: (l) => l.written ?? -1, cell: (l) => (l.written === null ? "" : bytes(l.written)) },
      { id: "promised", label: "If disks fill up", num: true, hide: "medium", value: (l) => l.promised, sig: (l) => `${l.promised} ${l.missing_space >> 20}`,
        cell: (l) => [bytes(l.promised), l.missing_space > 0 && h("span", { class: "error" }, `, ${bytes(l.missing_space)} too much`)] },
      { id: "free", label: "Free", value: (l) => l.free ?? -1, cell: (l) => (l.free === null ? "" : h("span", { class: "use" }, h("span", {}, `${bytes(l.free)} of ${bytes(l.total)}`), meter(used(l)))) },
      { id: "more", label: "", value: () => 0, sig: (l) => l.disks, cell: (l) => l.name !== null && menuButton(() => menu(l), `Actions for ${l.name}`) },
    ],
    empty: () => h("p", {}, "Asking the drives"),
  });
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Storage"), h("p", { class: "muted" }, "Where the disks of the machines are. They take up space as they are written to, not all at once")),
      h("div", { class: "tools" }, everywhere("administrator") && btn([icon("plus"), "Add location"], add, "primary"))), notes, list.el],
    async update() {
      const warnings = known.flatMap((l) => (l.problem ? [l.problem] : l.warnings.map((w) => `${title(l.name)}: ${w}`)));
      if (notes.dataset.key !== warnings.join()) { notes.dataset.key = warnings.join(); notes.replaceChildren(...warnings.map((w) => h("li", {}, w))); }
      list.set(known);
    },
  };
}
