// Storage locations: where the disks are, and moving them.

import { api, ask, attempt, btn, bytes, date, field, h, icon, openDialog, pct, plural, run, select, state, middle } from "./lib.js";
import { everywhere, limitTo } from "./users.js";
import { actions } from "./machines.js";
import { copyText } from "./steps.js";
import { fleet } from "./nodes.js";
import { keeping, replicatedPanel } from "./replicated.js";
import { menuButton, meter, table } from "./widgets.js";

const DATA = "Data folder";
/** Asked now and then: a drive that does not answer takes a few seconds. What another node says is
 * only taken with the shape that the page expects. */
export async function loadStorage(N) {
  const all = await api(`${N.base}/storage`, N.base ? { signal: AbortSignal.timeout(20000) } : {});
  const name = (n) => n === null || typeof n === "string";
  if (!Array.isArray(all) || !all.every((l) => l && name(l.name))) throw new Error(`${N.name} sent an answer that is not understood`);
  N.storage = all.map((l) => ({ ...l, choices: Array.isArray(l.several?.choices) ? l.several.choices : [], warnings: Array.isArray(l.warnings) ? l.warnings.map(String) : [], unused: Array.isArray(l.unused) ? l.unused.filter((v) => typeof v?.name === "string") : [] }));
}
const onlyByHost = (S, l) => l.kind === "nfs4" && !!S.node?.nfs && !S.node.nfs.own;
/** Other nodes that an NFS server cannot tell apart from this one: they would take each other's locks. The locations of another
 * node are only read again when its page is seen, but the summary of its health is of now. */
function twins(S) {
  const all = (N) => (N.base && N.health?.storage) || N.storage, shares = (N) => all(N).some((l) => l.kind === "nfs4"), who = (N) => JSON.stringify([N.node?.hostname, N.node?.nfs?.own ?? null]);
  return shares(S) && S.node?.hostname ? fleet.list().filter((N) => N !== S && shares(N) && who(N) === who(S)).map((N) => N.name) : [];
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
/** The first moments of a replicated one. */
const JOINING = "Connecting its nodes";
/** The worst first: a location whose disks stopped does not only need attention. */
const stateOf = (l) => (l.problem ? ["failed", "Not available"] : l.several?.health === "stopped" ? ["failed", "Disks stopped"] : l.several?.health === "at_risk" ? ["failed", "Disks at risk"]
  : l.warnings.length ? ["warn", "Needs attention"] : l.several?.connecting ? ["busy", JOINING] : ["running", "Ready"]);
/** The nodes of a replicated one that do not answer have their own sign. */
const told = (l) => l.warnings.filter((w) => !l.several?.away?.some((n) => w.startsWith(`${n} `)));
export function storageSigns(N) {
  const act = { label: "Open storage", href: `${N.link}/storage` };
  return N.storage.flatMap((l) => (l.problem ? [{ key: `storage:${l.name}`, place: l.name ?? "", level: "bad", path: "/storage", title: `The storage ${title(l.name)} is not available`, detail: l.problem, act }]
    : told(l).map((w, i) => ({ key: `storage:${l.name}:${i}`, level: "warn", path: "/storage", title: `The storage ${title(l.name)} needs attention`, detail: w, ...(/free|fill|space/i.test(w) ? { place: l.name ?? "", act: { label: "Free space…", run: () => freeSpace(N, l.name) }, also: act } : { act }) }))));
}
const where = (d) => d.place?.location ?? "";
/** For a machine that QEMU paused because its disk could not be written. */
export function cure(v) {
  const n = Number(/disk (\d+)/.exec(v.problem)?.[1] ?? 0), i = v.numbers ? v.numbers.indexOf(n) : n, disk = v.disks[i];
  if (!disk || !/space/i.test(v.problem) || !limitTo(v.home.limit, () => everywhere("administrator", "storage-manage"))) return null;
  return v.home.storage.some((l) => l.ready && (l.name ?? "") !== where(disk) && l.free > disk.size_gib * 2 ** 30) ? { label: "Move the disk…", run: () => attempt(moveDisk(v, i)) } : { label: "Free space…", run: () => freeSpace(v.home, disk.place?.location ?? null) };
}
/** What can be done now to have more room in a place. Nothing here loses anything by itself. */
export function freeSpace(N, name = null) {
  const l = N.storage.find((x) => x.name === name) ?? N.storage[0], here = (d) => where(d) === (name ?? ""), mine = N.vms.filter((v) => !v.template && v.disks.some(here));
  const size = (v) => v.disks.filter(here).reduce((n, d) => n + d.size_gib, 0), admin = limitTo(N.limit, () => everywhere("administrator", "storage-manage"));
  const close = (e, fn) => { e.currentTarget.closest("dialog").close(); fn?.(); };
  const row = (what, detail, ...tools) => h("li", {}, h("div", { class: "grow" }, what, h("small", {}, detail)), tools);
  const look = (href) => h("a", { class: "btn plain", href, onclick: (e) => close(e) }, "Look");
  const list = mine.sort((a, b) => size(b) - size(a)).slice(0, 8).map((v) => {
    const trim = actions(v).trim;
    return row(h("a", { href: v.href, onclick: (e) => close(e) }, v.settings.name), `${plural(v.disks.filter(here).length, "disk")}, up to ${size(v)} GiB`,
      btn("Release", (e) => close(e, trim.run), "plain", { why: trim.why, "aria-label": `Release the unused space of ${v.settings.name}` }),
      btn("Move…", (e) => close(e, () => attempt(moveDisk(v, v.disks.findIndex(here)))), "plain", { why: !admin ? "It needs an administrator" : !canMove(N) && "There is only one storage location. Add another in Storage", "aria-label": `Move a disk of ${v.settings.name}` }));
  });
  openDialog(`Free space in ${title(name)}`, [
    l && h("p", {}, l.free === null ? "What is free there is not known." : `${bytes(l.free)} free of ${bytes(l.total)}.`),
    h("p", { class: "muted" }, "Releasing gives back what the system of a machine deleted; it needs its guest agent. Moving takes a disk to another location. Neither loses anything."),
    list.length ? h("ul", { class: "plan" }, list) : h("p", {}, "No machine has disks there."),
    h("ul", { class: "plan" }, (l?.unused ?? []).some((v) => v.ours) && row("Volumes without a machine", plural((l.unused ?? []).filter((v) => v.ours).length, "volume"), btn("Look…", (e) => close(e, () => unused(N, l)), "plain")),
      row("Old backups", N.backups.beside_machines ? "They are on the same drive as the machines" : "Only if they are on that same drive", look(`${N.link}/backups`)),
      row("Installation discs and images", "Those that are no longer used", look(`${N.link}/isos`)))], "Done", () => {}, { wide: true, only: true });
}

/** `extra` are choices to put first. Without other locations there is nothing to choose. */
export function locationField(N, value = "", { label = "Location", name = "location", extra = [] } = {}) {
  const free = (l) => (!l.ready ? ", not available" : l.several?.health === "stopped" ? ", its disks are stopped" : l.several?.health === "at_risk" ? ", its disks are at risk" : l.free === undefined ? "" : `, ${bytes(l.free)} free`);
  const el = select(label, name, [...extra, ...N.storage.flatMap((l) => (l.choices?.length ? l.choices.map((c) => [`${l.name}:${c.copies}/${c.failures}`, `${l.name}, ${keeping(c)}${free(l)}`]) : [[l.name ?? "", title(l.name) + free(l)]]))], value);
  const list = el.querySelector("select");
  // A replicated one is there once for each way of keeping the copies.
  if (list.selectedIndex < 0) list.value = [...list.options].find((o) => o.value.startsWith(`${value}:`))?.value ?? "";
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
  const from = where(vm.disks[i]), n = vm.numbers?.[i] ?? i;
  const choice = locationField(N, N.storage.map((l) => l.name ?? "").find((n) => n !== from), { label: "Move to" });
  if (choice.querySelectorAll("option").length > 1) choice.querySelector(`option[value="${CSS.escape(from)}"]`)?.remove();
  openDialog(`Move disk ${n} of ${vm.settings.name}`, [
    choice,
    h("p", { class: "muted" }, vm.status === "stopped" ? "The copy is read back and compared before the original is deleted. The machine cannot start meanwhile."
      : "The machine goes on running. The original is deleted once the machine uses the new disk. Disks with snapshots can only be moved with the machine stopped."),
  // Without waiting for it: the progress is on the page.
  ], "Move", (f) => { attempt(run(`${vm.url}/disks/${n}/move`, { method: "POST", body: { location: readLocation(f) } })); });
}

const share = (p) => (p.total ? Math.min(99, (p.done / p.total) * 100) : 0);
export const diskMoveProgress = (vm, allowed) => h("p", { class: "use" }, `Moving a disk, ${pct(share(vm.disk_move))}`, meter(share(vm.disk_move), true),
  btn("Cancel", () => attempt(api(`${vm.url}/move/cancel`, { method: "POST" })), "plain", { disabled: !allowed }));

const KIND = { lvm: "LVM", zfs: "ZFS", replicated: "Several nodes" };

/** What is left in a pool of machines that are not here. */
function unused(S, l) {
  const remove = (v) => ask(`Delete ${v.name}`, "The volume and what is in it are deleted. It may be the only copy of the disk of a machine. This cannot be undone.", "Delete",
    () => run(`${S.base}/storage/${encodeURIComponent(l.name)}/unused/${encodeURIComponent(v.name)}`, { method: "DELETE" }));
  const about = (v) => [bytes(v.stored), v.created && `created ${date(v.created)}`, !v.ours && "of another Oxhive server"].filter(Boolean).join(", ");
  openDialog(`Volumes without a machine in ${l.name}`, [
    h("p", { class: "muted" }, "No machine of this server uses them. They may come from a copy of its data folder, or from another server."),
    h("ul", { class: "plan volumes" }, (l.unused ?? []).map((v) => h("li", {}, h("code", {}, v.name), h("span", { class: "muted" }, about(v)),
      v.ours && everywhere("administrator", "storage-manage") && btn("Delete…", (e) => { e.target.closest("dialog").close(); remove(v); }, "plain"))))], "Close", () => {}, { wide: true, only: true });
}

export async function addLocation(S) {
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
}

export function storagePage(S) {
  const between = replicatedPanel(S);
  const notes = h("ul", { class: "notes" });
  const menu = (l) => [{ label: "Free space…", icon: "disk", run: () => freeSpace(S, l.name) }, l.path && { label: "Copy the path", icon: "copy", run: () => copyText(l.path) },
    (l.unused ?? []).length > 0 && { label: "Volumes without a machine…", icon: "log", run: () => unused(S, l) },
    { label: "Remove…", icon: "trash", danger: true, why: l.replicated ? "Leave it from the list of its nodes, below" : l.name === null ? "The data folder is always there" : l.disks ? `${plural(l.disks, "disk")} of machines are there. Move them first` : !everywhere("administrator", "storage-manage") && "It needs an administrator",
    run: () => ask(`Remove ${l.name}`, "Oxhive stops using this location. What is in it stays as it is.", "Remove", () => run(`${S.base}/storage/${encodeURIComponent(l.name)}`, { method: "DELETE" })) }].filter(Boolean);
  const used = (l) => (l.total ? ((l.total - l.free) / l.total) * 100 : 0);
  const list = table({
    label: "Locations", id: (l) => l.name ?? "",
    columns: [
      { id: "name", label: "Name", value: (l) => title(l.name) },
      { id: "state", label: "State", value: (l) => stateOf(l)[1], cell: (l) => state(...stateOf(l)) },
      { id: "path", label: "Place", hide: "medium", value: (l) => l.path ?? l.several?.nodes.join(", ") ?? "", sig: (l) => `${l.path} ${l.kind} ${l.several?.nodes} ${onlyByHost(S, l)}`, cell: (l) => [h("span", { class: "place" }, l.path ? middle(l.path) : l.several?.nodes.join(", "), l.kind && h("span", { class: "muted" }, KIND[l.kind] ?? l.kind)), onlyByHost(S, l) && h("small", { class: "muted", title: "Fine while no other node that uses the same server has the same host name. With the same one, their locks are not respected" }, `Its server knows this node as ${S.node.hostname}`)] },
      { id: "disks", label: "Disks", num: true, hide: "narrow", value: (l) => l.disks },
      { id: "written", label: "Stored", num: true, hide: "medium", value: (l) => l.written ?? -1, cell: (l) => (l.written === null ? "" : bytes(l.written)) },
      { id: "promised", label: "If disks fill up", num: true, hide: "medium", value: (l) => l.promised, sig: (l) => `${l.promised} ${l.missing_space >> 20}`,
        cell: (l) => [bytes(l.promised), l.missing_space > 0 && h("span", { class: "error" }, `, ${bytes(l.missing_space)} too much`)] },
      { id: "free", label: "Free", value: (l) => l.free ?? -1, cell: (l) => (l.free === null ? "" : h("span", { class: "use" }, h("span", {}, bytes(l.free), h("span", { class: "narrow" }, ` of ${bytes(l.total)}`)), meter(used(l)))) },
      { id: "more", label: "", value: () => 0, sig: (l) => JSON.stringify([l.disks, (l.unused ?? [])]), cell: (l) => menuButton(() => menu(S.storage.find((x) => x.name === l.name) ?? l), `Actions for ${title(l.name)}`) },
    ],
    empty: () => h("p", {}, "Asking the drives"),
  });
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Storage"), h("p", { class: "muted" }, "Where the disks of the machines are. They take up space as they are written to, not all at once")),
      h("div", { class: "tools" }, everywhere("administrator", "storage-manage") && btn([icon("plus"), "Add location"], () => attempt(addLocation(S)), "primary"))), notes, list.el, between.el],
    async update() {
      // Those of other servers are not a problem of this one.
      const left = (l) => { const n = (l.unused ?? []).filter((v) => v.ours).length; return n ? [`In ${title(l.name)} there ${n === 1 ? "is" : "are"} ${plural(n, "volume")} without a machine. Oxhive does not delete them by itself`] : []; };
      const same = twins(S), nfs = S.storage.filter((l) => l.kind === "nfs4").map((l) => title(l.name)).join(", ");
      const alike = same.length ? [[`${same.join(", ")} and this node have the same host name, and NFS servers cannot tell them apart. If they use the same drive (here: ${nfs}), both can open the disk of a running machine, and its data can be damaged. A machine with its disk there may already have stopped writing, even if it seems to run: look at each one. Shut them down, give each node a host name of its own, restart the nodes, and start the machines again`]] : [];
      const warnings = alike.concat(S.storage.flatMap((l) => (l.problem ? [[l.problem]] : [...(l.several ? [] : l.warnings).map((w) => `${title(l.name)}: ${w}`), ...left(l)])));
      if (notes.dataset.key !== warnings.join()) { notes.dataset.key = warnings.join(); notes.replaceChildren(...warnings.map((w) => h("li", { class: Array.isArray(w) && "bad" }, w))); }
      list.set(S.storage);
      between.update();
    },
  };
}
