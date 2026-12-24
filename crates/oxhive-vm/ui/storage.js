// Storage locations: where the disks are, and moving them.

import { api, ask, attempt, btn, bytes, date, field, h, icon, openDialog, pct, plural, run, select, state } from "./lib.js";
import { everywhere } from "./users.js";
import { menuButton, meter, table } from "./widgets.js";

const DATA = "Data folder";
/** Asked now and then: a drive that does not answer takes a few seconds. What another node says is
 * only taken with the shape that the page expects. */
export async function loadStorage(N) {
  const all = await api(`${N.base}/storage`, N.base ? { signal: AbortSignal.timeout(20000) } : {});
  const name = (n) => n === null || typeof n === "string";
  if (!Array.isArray(all) || !all.every((l) => l && name(l.name))) throw new Error(`${N.name} sent an answer that is not understood`);
  N.storage = all.map((l) => ({ ...l, warnings: Array.isArray(l.warnings) ? l.warnings.map(String) : [], unused: Array.isArray(l.unused) ? l.unused.filter((v) => typeof v?.name === "string") : [] }));
}
/** Before offering the locations of a node: they are its own, never those of this one. */
export async function readyStorage(N) {
  if (!N.base && N.storage.length) return;
  try { await loadStorage(N); } catch (e) {
    // One of before this has only its data folder.
    if (N.base && [403, 404].includes(e.status)) N.storage = [];
    else if (!N.storage.length) throw new Error(`The storage locations of ${N.name ?? "this node"} are not known: ${e.message}`);
  }
}
const title = (name) => name ?? DATA;
export function storageSigns(N) {
  const act = { label: "Open storage", href: `${N.link}/storage` };
  return N.storage.flatMap((l) => (l.problem ? [{ key: `storage:${l.name}`, level: "bad", path: "/storage", title: `The storage ${title(l.name)} is not available`, detail: l.problem, act }]
    : l.warnings.map((w, i) => ({ key: `storage:${l.name}:${i}`, level: "warn", path: "/storage", title: `The storage ${title(l.name)} needs attention`, detail: w, act }))));
}

/** `extra` are choices to put first. Without other locations there is nothing to choose. */
export function locationField(N, value = "", { label = "Location", name = "location", extra = [] } = {}) {
  const free = (l) => (!l.ready ? ", not available" : l.free === undefined ? "" : `, ${bytes(l.free)} free`);
  const el = select(label, name, [...extra, ...N.storage.map((l) => [l.name ?? "", title(l.name) + free(l)])], value);
  el.hidden = N.storage.length < 2 && !extra.length;
  return el;
}
export const readLocation = (f, name = "location") => f.get(name) || null;

/** For what is made from something else: "*" leaves every disk where it was. */
export const copiedField = (N, text) => {
  const el = locationField(N, "*", { label: "Store disks in", extra: [["*", text]] });
  el.hidden = N.storage.length < 2;
  return el;
};
export const readCopied = (f) => (f.get("location") === "*" ? [] : [readLocation(f)]);

export const diskPlace = (N, d) => (d.place ? d.place.location : N.storage.length > 1 ? DATA : null);
export const canMove = (N) => N.storage.length > 1;

export async function moveDisk(vm, i) {
  const N = vm.home;
  await readyStorage(N);
  const at = vm.disks[i].place?.location ?? "";
  const choice = locationField(N, N.storage.map((l) => l.name ?? "").find((n) => n !== at), { label: "Move to" });
  choice.querySelector(`option[value="${CSS.escape(at)}"]`)?.remove();
  openDialog(`Move disk ${i} of ${vm.settings.name}`, [
    choice,
    h("p", { class: "muted" }, vm.status === "stopped" ? "The copy is read back and compared before the original is deleted. The machine cannot start meanwhile."
      : "The machine goes on running. The original is deleted once the machine uses the new disk. Disks with snapshots can only be moved with the machine stopped."),
  // Without waiting for it: the progress is on the page.
  ], "Move", (f) => { attempt(run(`${vm.url}/disks/${i}/move`, { method: "POST", body: { location: readLocation(f) } })); });
}

const share = (p) => (p.total ? Math.min(99, (p.done / p.total) * 100) : 0);
export const diskMoveProgress = (vm, allowed) => h("p", { class: "use" }, `Moving a disk, ${pct(share(vm.disk_move))}`, meter(share(vm.disk_move)),
  btn("Cancel", () => attempt(api(`${vm.url}/move/cancel`, { method: "POST" })), "plain", { disabled: !allowed }));

const KIND = { lvm: "LVM", zfs: "ZFS" };

/** What is left in a pool of machines that are not here. */
function unused(S, l) {
  const remove = (v) => ask(`Delete ${v.name}`, "The volume and what is in it are deleted. It may be the only copy of the disk of a machine. This cannot be undone.", "Delete",
    () => run(`${S.base}/storage/${encodeURIComponent(l.name)}/unused/${encodeURIComponent(v.name)}`, { method: "DELETE" }));
  const about = (v) => [bytes(v.stored), v.created && `created ${date(v.created)}`, !v.ours && "of another Oxhive server"].filter(Boolean).join(", ");
  openDialog(`Volumes without a machine in ${l.name}`, [
    h("p", { class: "muted" }, "No machine of this server uses them. They may come from a copy of its data folder, or from another server."),
    h("ul", { class: "notes volumes" }, l.unused.map((v) => h("li", {}, h("code", {}, v.name), h("span", { class: "muted" }, about(v)),
      v.ours && everywhere("administrator") && btn("Delete…", (e) => { e.target.closest("dialog").close(); remove(v); }, "plain"))))], "Close", () => {}, { wide: true });
}

export function storagePage(S) {
  const notes = h("ul", { class: "notes" });
  const add = async () => {
    // A node of before this has no pools.
    const all = await api(`${S.base}/storage/pools`).catch((e) => { if (S.base && [403, 404].includes(e.status)) return []; throw e; });
    const free = (Array.isArray(all) ? all : []).filter((p) => !p.location && KIND[p.kind]);
    const folder = field("Folder", "path", { maxlength: 1000, placeholder: "/mnt/disks", autocomplete: "off", spellcheck: "false" });
    const about = h("p", { class: "muted" });
    const choice = select("Kind", "pool", [["", "Folder"], ...free.map((p) => [p.name, `${KIND[p.kind]} ${p.of}`])], "");
    choice.hidden = !free.length;
    const show = () => {
      const pool = choice.querySelector("select").value;
      folder.hidden = folder.querySelector("input").disabled = !!pool;
      about.textContent = pool ? "Each disk becomes a volume of its own, visible with the tools of the system. Oxhive touches only the volumes that it creates."
        : "A folder of this node on any drive, including network drives that the system has mounted. Mount it first: Oxhive leaves a mark in it, and never writes there if the mark is missing.";
    };
    choice.addEventListener("change", show);
    show();
    openDialog("Add location", [
      field("Name", "name", { maxlength: 32, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore", autocomplete: "off" }),
      choice, folder, about,
    ], "Add", (f) => run(`${S.base}/storage`, { method: "POST", body: { name: f.get("name"), ...(f.get("pool") ? { pool: f.get("pool") } : { path: f.get("path").trim() }) } }));
  };
  const menu = (l) => [l.unused.length > 0 && { label: "Volumes without a machine…", icon: "log", run: () => unused(S, l) }, { label: "Remove…", icon: "trash", danger: true, enabled: l.name !== null && l.disks === 0 && everywhere("administrator"),
    run: () => ask(`Remove ${l.name}`, "Oxhive stops using this location. What is in it stays as it is.", "Remove", () => run(`${S.base}/storage/${encodeURIComponent(l.name)}`, { method: "DELETE" })) }].filter(Boolean);
  const used = (l) => (l.total ? ((l.total - l.free) / l.total) * 100 : 0);
  const list = table({
    label: "Locations", id: (l) => l.name ?? "",
    columns: [
      { id: "name", label: "Name", value: (l) => title(l.name) },
      { id: "state", label: "State", value: (l) => (l.problem ? "Not available" : l.warnings.length ? "Needs attention" : "Ready"), cell: (l) => (l.problem ? state("failed", "Not available") : l.warnings.length ? state("paused", "Needs attention") : state("running", "Ready")) },
      { id: "path", label: "Place", hide: "medium", value: (l) => l.path, sig: (l) => `${l.path} ${l.kind}`, cell: (l) => [l.path, l.kind && h("span", { class: "muted" }, ` ${KIND[l.kind] ?? l.kind}`)] },
      { id: "disks", label: "Disks", num: true, hide: "narrow", value: (l) => l.disks },
      { id: "written", label: "Stored", num: true, hide: "medium", value: (l) => l.written ?? -1, cell: (l) => (l.written === null ? "" : bytes(l.written)) },
      { id: "promised", label: "If disks fill up", num: true, hide: "medium", value: (l) => l.promised, sig: (l) => `${l.promised} ${l.missing_space >> 20}`,
        cell: (l) => [bytes(l.promised), l.missing_space > 0 && h("span", { class: "error" }, `, ${bytes(l.missing_space)} too much`)] },
      { id: "free", label: "Free", value: (l) => l.free ?? -1, cell: (l) => (l.free === null ? "" : h("span", { class: "use" }, h("span", {}, `${bytes(l.free)} of ${bytes(l.total)}`), meter(used(l)))) },
      { id: "more", label: "", value: () => 0, sig: (l) => JSON.stringify([l.disks, l.unused]), cell: (l) => l.name !== null && menuButton(() => menu(l), `Actions for ${l.name}`) },
    ],
    empty: () => h("p", {}, "Asking the drives"),
  });
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Storage"), h("p", { class: "muted" }, "Where the disks of the machines are. They take up space as they are written to, not all at once")),
      h("div", { class: "tools" }, everywhere("administrator") && btn([icon("plus"), "Add location"], () => attempt(add()), "primary"))), notes, list.el],
    async update() {
      // Those of other servers are not a problem of this one.
      const left = (l) => { const n = l.unused.filter((v) => v.ours).length; return n ? [`${title(l.name)}: ${plural(n, "volume")} without a machine. Oxhive does not delete them by itself`] : []; };
      const warnings = S.storage.flatMap((l) => (l.problem ? [l.problem] : [...l.warnings.map((w) => `${title(l.name)}: ${w}`), ...left(l)]));
      if (notes.dataset.key !== warnings.join()) { notes.dataset.key = warnings.join(); notes.replaceChildren(...warnings.map((w) => h("li", {}, w))); }
      list.set(S.storage);
    },
  };
}
