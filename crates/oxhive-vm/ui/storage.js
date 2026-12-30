// Storage locations: where the disks are, and moving them.

import { api, ask, attempt, btn, bytes, date, field, h, icon, middle, openDialog, pct, plural, redraw, run, select, state } from "./lib.js";
import { everywhere, limitTo } from "./users.js";
import { actions } from "./machines.js";
import { copyText } from "./steps.js";
import { encryptionRow, encryptionSigns, loadEncryption, openCopiesIn } from "./encryption.js";
import { fleet } from "./nodes.js";
import { keeping, replicatedPanel } from "./replicated.js";
import { menuButton, meter, table } from "./widgets.js";

const DATA = "Data folder";
/** Asked now and then: a drive that does not answer takes a few seconds. What another node says is
 * only taken with the shape that the page expects. */
export async function loadStorage(N) {
  const [all] = await Promise.all([api(`${N.base}/storage`, N.base ? { signal: AbortSignal.timeout(20000) } : {}), loadEncryption(N)]);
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
  return encryptionSigns(N).concat(N.storage.flatMap((l) => (l.problem ? [{ key: `storage:${l.name}`, place: l.name ?? "", level: "bad", path: "/storage", title: `The storage ${title(l.name)} is not available`, detail: l.problem, act }]
    : told(l).map((w, i) => ({ key: `storage:${l.name}:${i}`, level: "warn", path: "/storage", title: `The storage ${title(l.name)} needs attention`, detail: w, ...(/free|fill|space/i.test(w) ? { place: l.name ?? "", act: { label: "Free space…", run: () => freeSpace(N, l.name) }, also: act } : { act }) })))));
}
const where = (d) => d.place?.location ?? "";
/** For a machine that QEMU paused because its disk could not be written. */
export function cure(v) {
  if (v.problem_stays || v.problem_unknown) return startAnew(v);
  const n = Number(/disk (\d+)/.exec(v.problem)?.[1] ?? 0), i = v.numbers ? v.numbers.indexOf(n) : n, disk = v.disks[i];
  if (!disk || !/space/i.test(v.problem) || !limitTo(v.home.limit, () => everywhere("administrator", "storage-manage"))) return null;
  return v.home.storage.some((l) => l.ready && (l.name ?? "") !== where(disk) && l.free > disk.size_gib * 2 ** 30) ? { label: "Move the disk…", run: () => attempt(moveDisk(v, i)) } : { label: "Free space…", run: () => freeSpace(v.home, disk.place?.location ?? null) };
}
/** QEMU has to open the disk again, and that is a new start. A protected one does it by itself. */
function startAnew(v) {
  if (v.protected) return null;
  const { stop } = actions(v), power = (action) => run(`${v.url}/power/${action}`, { method: "POST" });
  return { label: "Force stop and start…", why: stop?.why, run: () => ask(`Force stop and start ${v.settings.name}`,
    "What its system was saving in the last moments may be lost, as in a power cut. What is already on the drive stays. Check first that the drive works: if it does not, the machine does not start again.",
    "Force stop and start", async () => { await power("stop"); await power("start"); }) };
}
const theDisks = (l, one, more) => (l.length === 1 ? `Disk ${l[0]} ${one}` : `Disks ${l.join(", ")} ${more}`);
/** Its drive gave an error, and its disks are damaged or could not be looked at. */
export function failedNotes(v, why) {
  const line = (text, ...buttons) => h("li", { class: "bad" }, text, h("div", { class: "line" }, buttons)), off = v.status === "stopped";
  return [
    v.damaged?.length && line(`${theDisks(v.damaged, "is", "are")} damaged since an error of the drive. The machine does not start until that is repaired.${v.before_repair ? ` A repair did not end. What was there before it is in ${v.before_repair.join(", ")}` : ""}`, btn("Repair…", () => attempt(repairDisks(v)), "", { why })),
    v.unchecked?.length && line(`${theDisks(v.unchecked, "was", "were")} not checked after an error of the drive: it takes too long, or it could not be done. The machine does not start until then.`,
      btn("Check…", () => attempt(repairDisks(v)), "", { why }),
      !v.damaged?.length && btn("Do not check…", () => ask(`Do not check the disks of ${v.settings.name}`, "If the error damaged a disk, using it without checking can damage more of what is in it without anybody noticing, so have a good backup first.", "Do not check", () => run(`${v.url}/repair`, { method: "POST", body: { location: null, unchecked: true } })), "plain", { why })),
    v.doubtful?.length && h("li", {}, `${theDisks(v.doubtful, "was", "were")} not checked: the drive was failing about when the node of this machine ended, and there was no time before starting it. ${off ? "It is being done, or will be soon." : "It is done when the machine is off."}`,
      off && h("div", { class: "line" }, btn("Check now…", () => attempt(repairDisks(v)), "", { why }))),
  ].filter(Boolean);
}
async function repairDisks(v) {
  await readyStorage(v.home);
  const files = { storage: v.home.storage.filter((l) => !l.pool) };
  openDialog(`${v.damaged?.length ? "Repair" : "Check"} the disks of ${v.settings.name}`, [
    (v.unchecked?.length || v.doubtful?.length) && h("p", {}, "The disks that were not checked are checked now, for as long as it takes. A damaged one is repaired."),
    h("p", {}, "Repairing puts the tables of a disk right. It does not bring back what the drive lost: check the files of the machine afterwards, or restore a backup instead."),
    h("p", {}, "Before a disk is repaired, a copy is made of it as it is now. If it does not fit, nothing is repaired."),
    locationField(files, "", { label: "Keep that copy in" }),
  ].filter(Boolean), v.damaged?.length ? "Repair" : "Check", (f) => run(`${v.url}/repair`, { method: "POST", body: { location: readLocation(f) } }));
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
      !name && N.containers?.state === "ok" && row("Images and volumes of containers", "Those that no container uses, if they are on that same drive", look(`${N.link}/containers/images`)),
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
  const flaw = vm.status !== "stopped" && vm.copy_flaw;
  if (flaw && !flaw.unsure) return void openDialog(`Move disk ${n} of ${vm.settings.name}`, h("p", {}, `${flaw.text}.`), "Close", () => {}, { only: true });
  openDialog(`Move disk ${n} of ${vm.settings.name}`, [
    choice,
    h("p", { class: "muted" }, vm.status === "stopped" ? "The copy is read back and compared before the original is deleted. The machine cannot start meanwhile."
      : "The machine goes on running. The original is deleted once the machine uses the new disk. Disks with snapshots can only be moved with the machine stopped."),
    flaw && h("p", {}, `${flaw.text}.`),
    flaw && h("label", { class: "check" }, h("input", { type: "checkbox", name: "risk", value: "1", required: true }), h("span", {}, "Move it all the same")),
  // Without waiting for it: the progress is on the page.
  ].filter(Boolean), "Move", (f) => { attempt(run(`${vm.url}/disks/${n}/move`, { method: "POST", body: { location: readLocation(f), ...(f.get("risk") && { risk: true }) } })); });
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

const KEEPS = [["yes", "Yes, it says sync"], ["no", "No, it says async"], ["unknown", "I do not know"]];
const EXPORT = "/export/machines 192.0.2.0/24(rw,sync,no_subtree_check)";
const keepsHelp = () => [
  h("p", { class: "muted" }, "On a Linux server, its line of /etc/exports has to say sync and not async, as here. exportfs -v shows it."), h("pre", {}, EXPORT),
  h("p", { class: "muted" }, "With async, a power cut of the server loses what the machines had already saved, and can damage their disks. This node cannot see which one it is.")];
const KEEPS_CACHE = [["yes", "Yes, a battery protects its memory, or it uses none"], ["no", "No, it is an ordinary computer or a small NAS"], ["unknown", "I do not know"]];
const cacheHelp = () => h("p", { class: "muted" }, "Many servers say that something is written when it is only in their memory. If their power goes then, the last thing that the machines saved can be missing, and nobody gets an error. This node cannot see which one it is.");
const LIO = "targetcli /backstores/fileio create NAME FILE write_back=false";
/** The two ways out, with what they cost. The figures are those of docs/STORAGE.md. */
const waysOut = (kind) => [
  h("h3", {}, "In the server"),
  h("p", {}, kind === "nvme" ? "With NVMe on Linux there is nothing to set: what counts is its drive. One with protection against power cuts loses nothing. A volume of ZFS can be set with zfs set sync=always."
    : "With iSCSI on Linux over a file, it is chosen when it is made. Stop the machines, disconnect it here, delete that backstore there, which leaves its file, and make it again with its target:"),
  kind !== "nvme" && h("pre", {}, LIO),
  h("p", { class: "muted" }, kind === "nvme" ? "In the trials, a drive that loses nothing in a power cut lost no confirmed write." : "In the trials it wrote 2,280 pieces of 4 KiB in a second. Before, they were 14,390 for a machine that never asks for them to be kept, and 560 for one that asks each time, as a database does."),
];
const PRICE = { iscsi: ["14,390", "5,900", "560", "1,810"], nvme: ["7,210", "6,230", "940", "1,270"] };
const LEFT = (l) => l.safely?.left ?? [];
function writeSafely(S, l) {
  const on = !!l.safely.since, [free, freeSafe, asks, asksSafe] = PRICE[l.share.kind], url = `${S.base}/storage/${encodeURIComponent(l.name)}/write-safely`;
  const go = (value) => { attempt(run(url, { method: "PUT", body: { on: value } })); };
  const { ok } = openDialog(`Write safely in ${l.name}`, [
    h("p", {}, on ? "Each write of the disks there is kept by the server before the machine is told that it is saved." : "The server is asked to keep each write before the machine is told that it is saved. Then a power cut of the server loses nothing that was saved."),
    LEFT(l).length > 0 && h("p", {}, "These disks can still lose something:"),
    LEFT(l).length > 0 && h("ul", { class: "plan" }, LEFT(l).map((d) => h("li", {}, h("div", { class: "grow" }, `Disk ${d.disk} of ${d.name}`, h("small", {}, d.why))))),
    h("p", {}, `${l.disks ? "The disks that are there are written again, one by one, and their machines can go on running. " : ""}Each disk takes up its whole size from the beginning${l.free === null ? "" : `, and ${bytes(l.free)} are free`}. While a disk is written there are two of it.`),
    h("p", {}, "A disk with snapshots, or linked to a template, cannot be written like that. It stays as it is, and this page says so."),
    h("p", { class: "muted" }, `Pieces of 4 KiB in a second, in the trials: ${freeSafe} instead of ${free} for a machine that never asks for them to be kept, and ${asksSafe} instead of ${asks} for one that asks each time, as a database does.`),
    ...(on ? [] : waysOut(l.share.kind)),
    on && h("label", { class: "check" }, h("input", { type: "checkbox", name: "off" }), h("span", {}, "Stop writing safely here. A power cut of the server can lose what was saved again. Each machine changes when it starts again")),
  ].filter(Boolean), on ? "Write those that are left" : "Write safely", (f) => go(!f.get("off")), { wide: true });
  if (on) ok.closest("dialog").querySelector("[name=off]").addEventListener("change", (e) => { ok.textContent = e.target.checked ? "Stop writing safely" : "Write those that are left"; });
}
const asksKeeps = (choices) => { const el = select("Does the server keep what it confirms if its power goes?", "safe_writes", [["", "Choose"], ...choices], ""); el.querySelector("select").required = true; return el; };
const isBlocks = (kind) => ["iscsi", "nvme"].includes(kind);
/** What was found in a drive of blocks, and what somebody has to agree to. */
function holds(a) {
  const yes = (name, text) => h("label", { class: "check" }, h("input", { type: "checkbox", name, required: true }), h("span", {}, text));
  const of = `The drive has ${bytes(a.bytes)}`;
  // One that says that it confirms nothing before keeping it has nothing to ask.
  const keeps = a.cache === false ? [] : [asksKeeps(KEEPS_CACHE), cacheHelp()];
  if (a.holds.state === "ours") return [h("p", {}, `${of} and was prepared by Oxhive. What is in it stays.`), a.holds.node && h("p", { class: "error" }, `${a.holds.node} has it connected, or did not leave it well. If both write to it, everything in it is lost.`),
    a.holds.node && h("p", { class: "muted" }, `Before using it, the kernel makes sure that nobody else writes there. It takes up to ${Math.ceil(a.holds.wait / 60)} min: ${a.holds.node} left that time in the drive, longer if its network was slow. It can be cancelled on the page meanwhile.`),
    a.holds.node && yes("take", `I made sure that ${a.holds.node} is off or no longer uses it`), ...keeps];
  if (a.holds.state === "nothing") return [h("p", {}, `${of} and looks empty: there are only zeros in the places that were read. It is prepared with a file system.`), yes("erase", "Prepare it. If there was something in it, it is lost"), ...keeps];
  return [h("p", { class: "error" }, `${of} and is not empty. It has ${a.holds.what}.`), yes("erase", "Erase everything in it. This cannot be undone"), ...keeps];
}
/** What a network drive needs. The password is only sent, never shown again. */
function networkFields(user) {
  const text = (label, name, props) => field(label, name, { maxlength: 1000, autocomplete: "off", spellcheck: "false", ...props });
  const server = text("Server", "server", { placeholder: "nas.example.com" }), folder = text("Folder", "folder");
  const nfs = h("div", { class: "fields inner" }, asksKeeps(KEEPS), keepsHelp(), user !== undefined && h("p", { class: "muted" }, `On the server, the folder has to belong to user number ${user}, or let that user write.`));
  const smb = h("div", { class: "fields inner" }, text("User", "user"), text("Domain", "domain", { required: false, placeholder: "Only if there is one" }), text("Password", "password", { type: "password", autocomplete: "new-password" }),
    h("p", { class: "muted" }, "The password is kept in this node, where only root can read it, to connect again after a restart. Use a user that is only for this."), asksKeeps(KEEPS_CACHE), cacheHelp());
  const user2 = text("User", "user", { required: false, placeholder: "Only if it asks for one (CHAP)" }), pass2 = text("Password", "password", { required: false, type: "password", autocomplete: "new-password" });
  const number = text("Number of the drive", "number", { type: "number", min: 0, max: 16383, value: 0 });
  const blocks = h("div", { class: "fields inner" }, number, user2, pass2,
    h("p", { class: "muted" }, "One node at a time can use it. First it is only looked at: nothing is erased before you have seen what is in it and said yes."));
  const el = h("div", { class: "fields inner" }, server, folder, nfs, smb, blocks);
  return {
    el,
    show(kind) {
      for (const [part, on] of [[el, kind], [nfs, kind === "nfs"], [smb, kind === "smb"], [blocks, isBlocks(kind)], [user2, kind === "iscsi"], [pass2, kind === "iscsi"]]) part.hidden = !on;
      number.querySelector("input").value = kind === "nvme" ? 1 : 0;
      for (const i of el.querySelectorAll("input, select")) i.disabled = !!i.closest("[hidden]");
      folder.querySelector("input").placeholder = { smb: "machines", iscsi: "iqn.2024-01.com.example:machines", nvme: "nqn.2024-01.com.example:machines" }[kind] ?? "/export/machines";
      folder.querySelector("span").textContent = kind === "smb" ? "Shared folder" : isBlocks(kind) ? "Target" : "Folder in the server";
    },
    read: (f) => Object.assign(f.has("number") ? { number: Number(f.get("number")) } : {}, Object.fromEntries(["server", "folder", "user", "domain", "password", "safe_writes"].filter((k) => f.get(k)).map((k) => [k, k === "password" ? f.get(k) : f.get(k).trim()]))),
  };
}
const askKeeps = (S, l) => openDialog(`Does the server of ${l.name} keep what it confirms?`, [select("Answer", "answer", /^nfs/.test(l.kind) ? KEEPS : KEEPS_CACHE, l.safe_writes), /^nfs/.test(l.kind) ? keepsHelp() : cacheHelp()], "Save",
  async (f) => { await api(`${S.base}/storage/${encodeURIComponent(l.name)}/safe-writes`, { method: "PUT", body: { answer: f.get("answer") } }); await loadStorage(S); });
const changePassword = (S, l) => openDialog(`User and password of ${l.name}`, [
  h("p", { class: "muted" }, "Stop the machines with disks there first. If the new ones do not work, those from before stay."),
  field("User", "user", { value: l.share.user, maxlength: 104, autocomplete: "off" }), field("Password", "password", { type: "password", maxlength: 256, autocomplete: "new-password" })], "Change",
  (f) => run(`${S.base}/shares`, { method: "POST", body: { name: l.name, kind: "smb", server: l.share.server, folder: l.share.share, domain: l.share.domain ?? "", user: f.get("user").trim(), password: f.get("password") } }));
const disconnect = (S, l) => openDialog(`Disconnect ${l.name}`, [h("p", {}, "Oxhive stops using this drive, also after a restart. What is in it stays as it is."), openCopiesIn(S, l.name),
  l.problem && h("label", { class: "check" }, h("input", { type: "checkbox", name: "force" }), "Its server is gone for good. What had not reached it may be lost. Do not use the drive from another node while this one still tries to send it"),
  l.problem && l.share.kind === "nvme" && h("p", {}, "With NVMe, this node may have to be restarted before it can use the drive again. If its server can come back, it is better to wait for it.")], "Disconnect",
  (f) => run(`${S.base}/shares/${encodeURIComponent(l.name)}${f.get("force") ? "?force=true" : ""}`, { method: "DELETE" }));

export async function addLocation(S) {
  // Neither has this a node of before.
  const shares = await api(`${S.base}/shares`).catch((e) => { if (S.base && [403, 404].includes(e.status)) return {}; throw e; });
  // A node of before this has no pools.
  const all = await api(`${S.base}/storage/pools`).catch((e) => { if (S.base && [403, 404].includes(e.status)) return []; throw e; });
  const free = (Array.isArray(all) ? all : []).filter((p) => !p.location && KIND[p.kind]);
  const folder = field("Folder", "path", { maxlength: 1000, placeholder: "/mnt/disks", autocomplete: "off", spellcheck: "false" });
  const about = h("p", { class: "muted" });
  const net = networkFields(shares.user);
  const choice = select("Kind", "pool", [["", "Folder"], ...(shares.state === "ok" ? [["net:nfs", "Network drive (NFS)"], ["net:smb", "Network drive (SMB)"], ["net:iscsi", "Drive of a server (iSCSI)"], ["net:nvme", "Drive of a server (NVMe over TCP)"]] : []), ...free.map((p) => [`pool:${p.name}`, `${KIND[p.kind]} ${p.of}`])], "");
  const show = () => {
    const kind = choice.querySelector("select").value, far = kind.startsWith("net:"), pool = kind.startsWith("pool:");
    folder.hidden = folder.querySelector("input").disabled = !!kind;
    net.show(far ? kind.slice(4) : null);
    about.hidden = far;
    about.textContent = pool ? "Each disk becomes a volume of its own, visible with the tools of the system. Oxhive touches only the volumes that it creates."
      : "A folder of this node on any drive that the system has mounted. Oxhive leaves a mark in it, and never writes there if the mark is missing." + (shares.message ? ` Network drives cannot be connected from here now: ${shares.message}.` : "");
  };
  choice.addEventListener("change", show);
  show();
  let seen = null;
  const found = h("div", { class: "fields inner", role: "status" });
  const { ok, form } = openDialog("Add location", [
    field("Name", "name", { maxlength: 32, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore", autocomplete: "off" }),
    choice, folder, net.el, found, about,
  ], "Add", async (f) => {
    const kind = f.get("pool"), name = f.get("name");
    if (isBlocks(kind.slice(4)) && !seen) {
      found.replaceChildren(h("p", { class: "muted" }, "Looking at what is in it…"));
      try { seen = await api(`${S.base}/shares/examine`, { method: "POST", body: { kind: kind.slice(4), ...net.read(f) } }); } catch (e) { found.replaceChildren(); throw e; }
      found.replaceChildren(...holds(seen).filter(Boolean));
      const erases = seen.holds.state === "other";
      ok.textContent = erases ? "Erase and add" : "Add";
      ok.className = `btn ${erases ? "destructive" : "primary"}`;
      throw new Error("");
    }
    if (seen) {
      const doing = run(`${S.base}/shares`, { method: "POST", body: { name, kind: kind.slice(4), ...net.read(f), ...(f.get("erase") ? { erase: seen.seal } : {}), take: !!f.get("take") } });
      if (f.get("safe_writes") && f.get("safe_writes") !== "yes") attempt(doing.then(async () => { await loadStorage(S); const l = S.storage.find((x) => x.name === name); if (l?.safely) writeSafely(S, l); }, () => {}));
      // It may take minutes. The page says how it goes.
      return f.get("take") ? void attempt(doing.catch((e) => { if (e.message !== "It was cancelled") throw e; })) : doing;
    }
    if (kind.startsWith("net:")) return run(`${S.base}/shares`, { method: "POST", body: { name, kind: kind.slice(4), ...net.read(f) } });
    return run(`${S.base}/storage`, { method: "POST", body: { name, ...(kind ? { pool: kind.slice(5) } : { path: f.get("path").trim() }) } });
  });
  // What was seen is only of that drive.
  const again = (e) => { if (["name", "erase", "take", "safe_writes"].includes(e.target.name)) return; seen = null; found.replaceChildren(); ok.className = "btn primary"; ok.textContent = isBlocks(choice.querySelector("select").value.slice(4)) ? "Look" : "Add"; };
  form.addEventListener("input", again);
  form.addEventListener("change", again);
}

export function storagePage(S) {
  const between = replicatedPanel(S);
  const notes = h("ul", { class: "notes named" }), locked = h("div", { class: "rules" });
  const admin = () => everywhere("administrator", "storage-manage");
  const menu = (l) => [{ label: "Free space…", icon: "disk", run: () => freeSpace(S, l.name) }, l.path && { label: "Copy the path", icon: "copy", run: () => copyText(l.path) },
    (l.unused ?? []).length > 0 && { label: "Volumes without a machine…", icon: "log", run: () => unused(S, l) },
    l.safe_writes && { label: "Confirmed writes…", icon: "disk", why: !admin() && "It needs an administrator", run: () => askKeeps(S, l) },
    l.safely && { label: "Write safely…", icon: "disk", why: !admin() && "It needs an administrator", run: () => writeSafely(S, l) },
    l.share?.kind === "smb" && { label: "User and password…", icon: "user", why: !admin() && "It needs an administrator", run: () => changePassword(S, l) },
    { label: l.share ? "Disconnect…" : "Remove…", icon: "trash", danger: true, why: l.replicated ? "Leave it from the list of its nodes, below" : l.name === null ? "The data folder is always there" : l.disks ? `${plural(l.disks, "disk")} of machines are there. Move them first` : !everywhere("administrator", "storage-manage") && "It needs an administrator",
    run: () => l.share ? disconnect(S, l) : openDialog(`Remove ${l.name}`, [h("p", {}, "Oxhive stops using this location. What is in it stays as it is."), openCopiesIn(S, l.name)], "Remove", () => run(`${S.base}/storage/${encodeURIComponent(l.name)}`, { method: "DELETE" }), { danger: true }) }].filter(Boolean);
  const used = (l) => (l.total ? ((l.total - l.free) / l.total) * 100 : 0);
  const list = table({
    label: "Locations", id: (l) => l.name ?? "",
    columns: [
      { id: "name", label: "Name", value: (l) => title(l.name) },
      { id: "state", label: "State", value: (l) => stateOf(l)[1], cell: (l) => state(...stateOf(l)) },
      { id: "path", label: "Place", hide: "medium", value: (l) => l.path ?? l.several?.nodes.join(", ") ?? "", sig: (l) => `${l.path} ${l.kind} ${l.several?.nodes} ${onlyByHost(S, l)}`, cell: (l) => [h("span", { class: "place" }, l.path === undefined || l.path === null ? l.several?.nodes.join(", ") : middle(l.share ? `${l.share.server}: ${l.share.path ?? l.share.share ?? l.share.target ?? l.share.nqn}` : l.path), l.kind && h("span", { class: "muted" }, KIND[l.kind] ?? l.kind)), onlyByHost(S, l) && h("small", { class: "muted", title: "Fine while no other node that uses the same server has the same host name. With the same one, their locks are not respected. A drive connected from here as a network drive does not depend on it" }, `Its server knows this node as ${S.node.hostname}`)] },
      { id: "disks", label: "Disks", num: true, hide: "narrow", value: (l) => l.disks },
      { id: "written", label: "Stored", num: true, hide: "medium", value: (l) => l.written ?? -1, cell: (l) => (l.written === null ? "" : bytes(l.written)) },
      { id: "promised", label: "If disks fill up", num: true, hide: "medium", value: (l) => l.promised, sig: (l) => `${l.promised} ${l.missing_space >> 20}`,
        cell: (l) => [bytes(l.promised), l.missing_space > 0 && h("span", { class: "error" }, `, ${bytes(l.missing_space)} too much`)] },
      { id: "free", label: "Free", value: (l) => l.free ?? -1, cell: (l) => (l.free === null ? "" : h("span", { class: "use" }, h("span", {}, bytes(l.free), h("span", { class: "narrow" }, ` of ${bytes(l.total)}`)), meter(used(l)))) },
      { id: "more", label: "", value: () => 0, sig: (l) => JSON.stringify([l.disks, l.unused ?? [], l.share ?? null, l.safe_writes ?? null, l.safely ?? null, !!l.problem]), cell: (l) => menuButton(() => menu(S.storage.find((x) => x.name === l.name) ?? l), `Actions for ${title(l.name)}`) },
    ],
    empty: () => h("p", {}, "Asking the drives"),
  });
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Storage"), h("p", { class: "muted" }, "Where the disks of the machines are. They take up space as they are written to, not all at once")),
      h("div", { class: "tools" }, everywhere("administrator", "storage-manage") && btn([icon("plus"), "Add location…"], () => attempt(addLocation(S)), "primary"))), notes, list.el, locked, between.el],
    async update() {
      // Those of other servers are not a problem of this one.
      const left = (l) => { const n = (l.unused ?? []).filter((v) => v.ours).length; return n ? [`In ${title(l.name)} there ${n === 1 ? "is" : "are"} ${plural(n, "volume")} without a machine. Oxhive does not delete them by itself`] : []; };
      const same = twins(S), nfs = S.storage.filter((l) => l.kind === "nfs4").map((l) => title(l.name)).join(", ");
      const alike = same.length ? [[`${same.join(", ")} and this node have the same host name, and NFS servers cannot tell them apart. If they use the same drive (here: ${nfs}), both can open the disk of a running machine, and its data can be damaged. A machine with its disk there may already have stopped writing, even if it seems to run: look at each one. Shut them down, give each node a host name of its own, restart the nodes, and start the machines again. If no disk is there, there is another way: remove the location, unmount the drive in both nodes, and add it from here as a network drive, which gives each node a name of its own`]] : [];
      // Its location is no longer in the list, and its server may take its time.
      const going = S.tasks.filter((t) => t.state === "running" && t.action.startsWith("disconnect network drive ")).map((t) => `${t.action.slice(25)} is being disconnected. If its server does not answer, it takes up to a minute. Nothing else waits for it`);
      const coming = S.tasks.some((t) => t.state === "running" && t.action.startsWith("connect network drive ")) ? ((await api(`${S.base}/shares`).catch(() => ({}))).shares ?? []).filter((s) => s.state === "changing" && s.problem && !S.storage.some((l) => l.name === s.name)) : [];
      const waits = coming.map((s) => ({ text: `${s.name} is being connected: ${s.problem}`, name: s.name }));
      const warnings = alike.concat(going, waits, S.storage.flatMap((l) => (l.problem ? [[l.problem]] : [...(l.several ? [] : l.warnings).map((w) => { const text = `${title(l.name)}: ${w}`; return l.safely && /power/.test(w) && admin() ? { text, act: btn("Write safely…", () => writeSafely(S, S.storage.find((x) => x.name === l.name) ?? l), "plain") } : text; }), ...left(l)])));
      const key = warnings.map((w) => w.text ?? w).join();
      if (notes.dataset.key !== key) {
        notes.dataset.key = key;
        redraw(notes, warnings.map((w) => h("li", { class: Array.isArray(w) && "bad", "data-key": w.name }, w.text ?? w, w.act && [" ", w.act], w.name && everywhere("administrator", "storage-manage") && [" ", btn("Cancel", () => attempt(run(`${S.base}/shares/${encodeURIComponent(w.name)}`, { method: "DELETE" })), "plain")])));
      }
      const now = JSON.stringify([S.encryption, S.storage.map((l) => [l.name, l.ready])]);
      if (locked.dataset.key !== now) { locked.dataset.key = now; locked.replaceChildren(...[encryptionRow(S)].filter(Boolean)); }
      list.set(S.storage);
      between.update();
    },
  };
}
