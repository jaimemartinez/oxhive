// What a machine is called, how it is and what can be done with it. The same list of actions feeds
// buttons, menus and the search.

import { suspendAction } from "./snapshots.js";
import { api, ask, attempt, bytes, date, duration, field, h, openDialog, pct, plural, run, state, vmState } from "./lib.js";
import { why } from "./access.js";
import { allow, can, everywhere, isBox, limitTo, me } from "./users.js";
import { adopt, fleet, reached } from "./nodes.js";
import { migrateAction, moveLabel } from "./migrate.js";
import { inMap } from "./map.js";
import { menuWaits } from "./guest-tools.js";
import { trimAction } from "./guest.js";
import { templateActions } from "./templates.js";
import { exportAction } from "./export.js";
import { isArm } from "./arm.js";
import { startWith } from "./devices.js";
import { editSecurity } from "./security.js";
import { backUp, ownBackups, unknownBackups } from "./backups.js";
import { editVm, post } from "./settings.js";

export const go = (hash) => { location.hash = hash; };
/** Also of a container, whose numbers are above those of the machines. */
export const nameOf = (id, N) => (N.vms.find((v) => v.id === id) ?? N.containers.data?.find((c) => c.id === id))?.settings.name;
export const placeOf = (id, N) => `${N.link}/${isBox(id) ? "containers" : "vm"}/${id}`;
/** Its name and, if there are several nodes, where it is. */
export const fullName = (v) => `${v.settings.name}${fleet.several() ? ` on ${v.home.name}` : ""}`;
export const memoryShare = (v) => (v.memory_used / (v.settings.memory_mib * 2 ** 20)) * 100;
export const minutes = (started) => { const s = Date.now() / 1000 - started; return s < 60 ? "< 1m" : duration(s).replace(/ \d+s$/, ""); };
export const network = (n) => (n.mode === "bridge" ? `Bridge ${n.bridge}` : n.mode === "named" ? n.network : "NAT");
export const networks = (s) => [...new Set(s.networks.map(network))].join(", ") || "Not connected";
/** Each machine is in one of these and only one, so that their counts add up to all of them. */
export const KINDS = [["trouble", "With problems"], ["on", "On"], ["off", "Off"], ["templates", "Templates"], ["away", "Not known"]];
export const kindOf = (v) => (!reached(v.home) ? "away" : v.problem || v.migration?.decide || v.tpm_lost || v.lost || fallen(v) ? "trouble" : v.template ? "templates" : v.status === "stopped" ? "off" : "on");
export const startRule = (a) => `Order ${a.order}${a.delay_secs ? `, then a ${duration(a.delay_secs)} wait` : ""}`;

const deleteVm = async (vm) => {
  // The summary of another node only brings the backups with a problem.
  const N = vm.home, page = N.base ? await api(`${N.base}/backups`).catch((e) => ({ error: e.message })) : N.backups;
  if (N.base && !page.error) { N.backups = page; adopt(N); }
  const good = (b) => b.verified && !b.verified.damaged, kept = ownBackups(vm).filter(good), doubt = unknownBackups(vm).filter(good).length;
  const size = vm.disks.reduce((n, d) => n + d.size_gib, 0);
  return openDialog(`Delete ${fullName(vm)}`, [
    h("p", {}, `${vm.disks.length ? `Its ${vm.disks.length === 1 ? "disk" : `${vm.disks.length} disks`} (${size} GiB)` : "The machine"} and its snapshots are deleted. This cannot be undone.`),
    h("p", { class: kept.length ? "muted" : "" }, kept.length ? `${plural(kept.length, "verified backup")} of it ${kept.length === 1 ? "stays" : "stay"}, the last one from ${date(kept[0].created)}.` : !vm.disks.length ? "" : page.error ? "Its backups cannot be read now, so it is not known whether one could bring it back." : "It has no verified backup on this node: what is in its disks is lost."),
    doubt > 0 && h("p", {}, `${doubt} with its number may be of an earlier machine ${vm.id}: look at ${doubt === 1 ? "it" : "them"} before counting on ${doubt === 1 ? "it" : "them"}.`),
    field(`Type ${vm.settings.name} to confirm`, "confirm", { autocomplete: "off" }),
  ], "Delete permanently", async (f) => {
    if (f.get("confirm") !== vm.settings.name) throw new Error("The name does not match");
    await run(vm.url, { method: "DELETE" });
    if (location.hash === vm.href) go("#/");
  }, { danger: true });
};

const power = (vm, action) => post(`${vm.url}/power/${action}`);
export const forceStop = (vms) => ask(`Force stop ${vms.length === 1 ? fullName(vms[0]) : plural(vms.length, "machine")}`,
  "This is like cutting the power: anything unsaved is lost.", "Force stop", () => each(vms, "stop"));
/** Runs on all of them even if one fails, and then reports every failure. */
export async function each(vms, action) {
  const done = await Promise.allSettled(vms.map((v) => power(v, action)));
  const bad = done.map((r, i) => r.reason && `${fullName(vms[i])}: ${r.reason.message}`).filter(Boolean);
  if (bad.length) throw new Error(bad.join(". "));
}

const doing = (vm, action) => vm.home.tasks.some((t) => t.vm === vm.id && t.state === "running" && t.action === action);
/** The guest was asked to shut down and has not finished. */
export const leaving = (vm) => vm.status !== "stopped" && doing(vm, "shut down");
export const returning = (vm) => doing(vm, "restart");
/** Somebody said in the alerts that it is meant to be off, which ends its alert while it is still stopped, or silenced it. */
function known(vm) {
  const a = vm.home.alerts?.state === "ok" ? vm.home.alerts.data : null, of = (x) => /^vm_(stopped|memory):/.test(x.key) && Number(x.key.split(":")[1]) === vm.id;
  return Boolean(a?.ended?.some((x) => of(x) && x.ended >= vm.ended_by.at) || a?.alerts?.some((x) => of(x) && x.silenced_until));
}
/** Nobody asked for it, and nobody has started it since. After a day it is one more that is off. */
export const fallen = (vm) => Boolean(vm.ended && vm.ended_by) && vm.status === "stopped" && !vm.template && !vm.suspended && !waiting(vm) && !vm.restoring
  && Date.now() / 1000 - vm.ended_by.at < 86400 && !known(vm);
/** Its automatic start has not come yet, or failed and will be tried again. */
export const waiting = (vm) => vm.waiting && vm.status === "stopped";
/** With cards of the node, it does not start until all its memory is set aside. */
const aside = (vm) => vm.status !== "stopped" && vm.aside && state("busy", `Setting ${bytes(vm.aside.total)} of memory aside, ${pct(100 * vm.aside.done / vm.aside.total)}`);
export const vmLabel = (vm) => (!reached(vm.home) ? state("unknown", "Not reachable") : null) ?? moveLabel(vm) ?? (aside(vm) || null) ?? (vm.unread ? state("failed", vm.status === "stopped" ? "Cannot be read" : "Running, but cannot be read") : vm.template ? state("stopped", "Template") : waiting(vm) ? state("busy", "Waiting to start") : returning(vm) ? state("busy", "Restarting") : leaving(vm) ? state("busy", "Shutting down") : vm.problem ? state("failed", "Paused by an error") : vm.suspended ? state("paused", "Suspended") : fallen(vm) ? state("failed", "Stopped by itself") : vmState(vm.status));

/** Each one is { label, icon, run, danger, why }: `why` is what keeps it from being done now. */
export function actions(vm) {
  const all = limitTo(vm.home.limit, () => actionsHere(vm));
  // What was known of it is not enough to do anything.
  if (!reached(vm.home)) for (const a of Object.values(all)) a.why = `${vm.home.name} does not answer`;
  // Without its settings, its process can still be switched off.
  else if (vm.unread) for (const [k, a] of Object.entries(all)) if (!(["shutdown", "pause", "reset", "stop"].includes(k) || (k === "start" && vm.status === "paused"))) a.why = "Its files cannot be read";
  for (const a of Object.values(all)) a.enabled = !a.why && a.enabled !== false;
  return all;
}
/** Nobody heard why it paused. If it was its drive, resuming can damage its files without anybody noticing. */
const resumeAnyway = (vm) => openDialog(`Resume ${vm.settings.name}`, [
  h("p", {}, "It is not known why it paused. If it was only a lack of space, make some first, and nothing is lost."),
  h("p", {}, "If its drive failed, something that its system believes saved may be missing, and nobody would tell it. Then it is safer to stop it by force and start it."),
  h("p", {}, "Its drive is looked at first. If it does not answer, or stopped answering about then, the machine is not resumed."),
], "Resume", () => power(vm, "resume"), { danger: true });
function actionsHere(vm) {
  const live = vm.status !== "stopped", paused = vm.status === "paused", going = leaving(vm) || returning(vm);
  const still = vm.template ? "It is a template" : live ? "Shut it down first" : vm.suspended && "It is suspended";
  return allow({
    ...(paused ? { start: { label: "Resume", icon: "play", why: vm.problem_stays && "Its drive returned an error: it has to be stopped by force and started", run: () => (vm.problem_unknown ? resumeAnyway(vm) : attempt(power(vm, "resume"))) } }
      : !live && { start: { label: vm.suspended ? "Resume" : "Start", icon: "play", why: vm.template ? "Templates do not start: make a machine from it" : vm.export && "It is being exported: wait for its download, or cancel it", run: () => attempt(startWith(vm, () => power(vm, "start"))) },
        menu: { label: "Start in its boot menu", icon: "list", why: vm.suspended ? "It is suspended" : vm.template ? "Templates do not start: make a machine from it" : vm.export && "It is being exported: wait for its download, or cancel it", run: () => attempt((async () => { await power(vm, "start-menu"); menuWaits(vm); go(vm.href); })()) } }),
    ...(live && {
      ...(!paused && {
        shutdown: { label: "Shut down", icon: "power", why: going && "It is already on its way", run: () => attempt(power(vm, "shutdown")) },
        reboot: { label: "Restart", icon: "reset", why: going && "It is already on its way", run: () => attempt(power(vm, "reboot")) },
        pause: { label: "Pause", icon: "pause", why: vm.status !== "running" && "It is not running yet", run: () => attempt(power(vm, "pause")) },
        suspend: suspendAction(vm) }),
      reset: { label: "Reset…", icon: "reset", danger: true, run: () => ask(`Reset ${vm.settings.name}`, "This is like pressing its reset button: anything unsaved is lost. \"Restart\" shuts it down first.", "Reset", () => power(vm, "reset")) },
      stop: { label: "Force stop…", icon: "stop", danger: true, run: () => forceStop([vm]) } }),
    ...(waiting(vm) && { stop: { label: "Cancel automatic start", icon: "stop", run: () => attempt(power(vm, "stop")) } }),
    backup: vm.backup ? { label: "Cancel backup", icon: "stop", run: () => attempt(api(`${vm.url}/backups/cancel`, { method: "POST" })) }
      : { label: "Back up now", icon: "save", why: !vm.disks.length ? "It has no disks" : vm.sharing && "It shares its disks with another", run: () => backUp(vm) },
    trim: trimAction(vm),
    ...(everywhere("administrator", "vm-migrate") && { migrate: migrateAction(vm) }),
    edit: { label: "Settings…", icon: "edit", why: vm.template && "Turn it back into a machine first", run: () => editVm(vm) },
    ...(vm.security_fixed && vm.settings.firmware === "uefi" && !isArm(vm.settings) && { security: { label: "Firmware security…", icon: "edit", why: still || (vm.backup && "Wait for its backup") || (vm.clone && "Wait for its copy"), run: () => editSecurity(vm, vm.home.node) } }),
    ...templateActions(vm),
    export: exportAction(vm),
    remove: { label: "Delete…", icon: "trash", danger: true, why: live && "Shut it down first", run: () => attempt(deleteVm(vm)) },
  }, vm.id);
}
/** What needs the machine stopped goes together, so that the reason is said once. */
export function vmMenu(vm, open = true) {
  const a = actions(vm), own = fleet.own();
  const who = me().rules && vm.home === own && { label: "Who can do what?", icon: "search", run: () => attempt(why(own, undefined, vm.id)) };
  return [open && [{ label: "Open", icon: "open", run: () => go(vm.href) }], [a.start, a.menu, a.shutdown, a.reboot, a.pause, a.suspend, a.reset, a.stop], [a.backup, a.edit, a.migrate, a.trim, !vm.template && inMap(vm.home, vm.id), who], [a.linked, a.clone, a.export, a.template, a.guest, a.security, a.remove]]
    .map((g) => (g || []).filter(Boolean)).filter((g) => g.length).flatMap((g, i) => [...(i ? [null] : []), ...g]);
}
/** The one that makes most sense now. */
export function mainAction(vm, a = actions(vm)) {
  return vm.template ? a.linked : a.start ?? (leaving(vm) ? a.stop : a.shutdown);
}
export const mayOperate = (v) => reached(v.home) && limitTo(v.home.limit, () => can("operator", "vm-power", v.id));
