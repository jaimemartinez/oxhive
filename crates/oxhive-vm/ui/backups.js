// Backups: the list, their encryption, the second copy and the test restores.

import { api, ask, attempt, btn, bytes, date, duration, field, h, icon, openDialog, pct, plural, redraw, run, select, state } from "./lib.js";
import { apart, bothHours } from "./hours.js";
import { unlessChanged } from "./together.js";
import { WHY, editOwnRule, editPolicy, hoursText, keepText, protect, protectText } from "./retain.js";
export { editPolicy };
import { replicasText } from "./replicas.js";
import { changeText, chooseKind, choosePlace, goBack, leavePlace, placeText, pointText, received } from "./far.js";
import { comesProtected, heldNotes, isolate } from "./looks.js";
import { putBack } from "./putback.js";
import { generalSnapshots } from "./snapshots.js";
import { restoreNote } from "./security.js";
import { copiedField, readCopied, readyStorage } from "./storage.js";
import { can, counted, everywhere, less, lessHere, me } from "./users.js";
import { menuButton, meter, table } from "./widgets.js";
import { actions, nameOf, placeOf } from "./machines.js";
import { fleet } from "./nodes.js";
import { driveOf, guide, onLinux, withOptions } from "./steps.js";

/** Why a repository cannot be used, and since when if its drive does not answer. */
const whyNot = (r) => `${r.message}${r.silent_since ? `. Nothing has come from it since ${date(r.silent_since)}` : ""}`;
const post = (path, body) => run(path, { method: "POST", body });
export const backUp = (vm) => attempt(post(`${vm.url}/backups`));
const boxes = (N) => (N.containers?.state === "ok" ? N.containers.data : []);
/** What can be backed up now, machines and containers, each with how to do it. */
const ready = (N) => [
  ...N.vms.filter((v) => !v.template && !v.backup && !actions(v).backup.why).map((v) => ({ id: v.id, run: () => backUp(v) })),
  ...boxes(N).filter((c) => !c.backup && !c.busy && can("operator", "vm-backup", c.id)).map((c) => ({ id: c.id, run: () => backUp({ url: `${N.base}/containers/${c.id}` }) }))];
export const progress = (b) => (b.total ? Math.min(99, (b.done / b.total) * 100) : 0);
/** A copy of a running machine whose guest could not be put at rest. */
const cut = (b) => `Consistent as after a power cut${b.not_at_rest ? `: ${b.not_at_rest}` : ""}`;
// An older backup does not say why.
const cutNote = (b) => b.at_rest === false && h("p", { class: "muted" }, `Its files were not at rest when it was copied${b.not_at_rest ? `: ${b.not_at_rest}` : ""}. Its system will start as after a power cut.`);
/** One that has just been made waits, and that is not a fault. An older node does not say it. */
const unread = (b) => (b.check === "running" ? state("busy", "Being checked") : b.check ? state("stopped", "Not checked yet") : state("stopped", "Not verified"));
const verdict = (b) => (!b.verified ? unread(b) : b.verified.damaged ? state("failed", "Damaged") : state("running", "Verified"));
export const checked = (b) => [verdict(b), b.tpm && h("small", {}, "With its TPM: whoever has it opens what the machine encrypted with it"), b.verified?.shared_with && h("small", {}, `It shares a damaged piece with the backup of ${date(b.verified.shared_with)}`), b.kept_because && h("small", {}, b.locked_until && b.locked_until >= b.protected_until ? `Nobody can delete it until ${date(b.locked_until)}` : b.protected_until ? `Protected until ${date(b.protected_until)}` : "Cannot be deleted now"), b.at_rest === false && h("small", {}, cut(b)), b.rest_seconds >= 1 && h("small", {}, `Its files were at rest, after ${duration(b.rest_seconds)}`)].filter(Boolean);
// Numbers of machines are used again, so a backup says whose it is. An older node does not: it goes by the number.
const whose = (b) => b.of ?? "own";
const numbered = (vm, of) => vm.home.backups.items.filter((b) => b.vm === vm.id && whose(b) === of).sort((a, b) => b.created - a.created);
/** Those that are surely of this machine, the newest first. */
export const ownBackups = (vm) => numbered(vm, "own");
/** Those with its number made before machines had an identity. */
export const unknownBackups = (vm) => numbered(vm, "unknown");
export const earlierBackups = (vm) => numbered(vm, "earlier");
/** In words, when it is not of the machine that has its number now. */
const origin = (b, now) => {
  const it = `${b.container ? "container" : "machine"} ${b.vm}`;
  if (whose(b) === "earlier") return b.deleted ? `From an earlier ${it}, deleted on ${date(b.deleted)}` : `Of a ${it} that is not on this node`;
  if (!now) return `${it[0].toUpperCase()}${it.slice(1)}, ${b.deleted ? `deleted on ${date(b.deleted)}` : "not here any more"}`;
  return whose(b) === "unknown" ? `May be of an earlier ${it}` : null;
};

/** The points of the copy to another site are many and not what one looks for, so they are apart. A damaged one is always seen. */
function pointsApart(draw) {
  let on = false, last = "";
  const el = h("p", { class: "muted", hidden: true });
  return { el, rows(items) {
    const n = items.filter((b) => b.point && !b.verified?.damaged).length, now = `${n} ${on}`;
    if (now !== last) {
      last = now;
      el.hidden = !n;
      el.replaceChildren(on ? "With the points of the copy to the other site. " : `Apart from ${n === 1 ? "one point" : `${n} points`} of the copy to the other site. `, btn(on ? "Hide them" : "Show them", () => { on = !on; draw(); el.querySelector("button").focus(); }, "plain"));
    }
    return on ? items : items.filter((b) => !b.point || b.verified?.damaged);
  } };
}

/** Those of a machine that is not here, or that may not be, in one row that opens. `draw` is called when one does. */
function folded(draw, from, tools = () => "") {
  const open = new Set();
  const damaged = (g) => g.items.filter((b) => b.verified?.damaged).length, left = (g) => g.items.filter((b) => !b.verified && !b.check).length, waits = (g) => g.items.filter((b) => !b.verified && b.check).length;
  const day = (t) => new Date(t * 1000).toLocaleDateString("en", { dateStyle: "medium" });
  const days = (g) => { const [a, b] = [day(g.items.at(-1).created), day(g.created)]; return a === b ? a : `${a} to ${b}`; };
  /** What a group says in each column. In the others, nothing. */
  const says = {
    name(g) {
      return h("div", { class: "gathers" }, h("button", { type: "button", class: "fold", "aria-expanded": String(open.has(g.id)), "aria-label": `The ${g.items.length} backups of ${g.name}`, onclick: ({ currentTarget: it }) => { open.has(g.id) ? open.delete(g.id) : open.add(g.id); it.setAttribute("aria-expanded", String(open.has(g.id))); draw(); } }, icon("down")), h("div", { class: "alert-text" }, g.name, h("small", {}, `${g.items.length} backups. ${from(g)}`), h("small", { class: "only-narrow" }, days(g))));
    },
    created: days,
    state: (g) => (damaged(g) ? state("failed", `${damaged(g)} damaged`) : left(g) ? state("stopped", `${left(g)} not verified`) : waits(g) ? state("stopped", `${waits(g)} not checked yet`) : state("running", "All verified")),
    added: (g) => bytes(g.added),
    more: tools,
  };
  return {
    rows(items) {
      const groups = new Map(), out = [];
      for (const b of items) {
        if (!from(b)) { out.push(b); continue; }
        const id = `of ${whose(b)} ${b.vm} ${b.deleted ?? b.name}`;
        if (!groups.has(id)) out.push(id);
        groups.set(id, [...(groups.get(id) ?? []), b]);
      }
      return out.map((x) => {
        const list = groups.get(x)?.sort((a, b) => b.created - a.created);
        return !list ? x : list.length === 1 ? list[0] : { ...list[0], id: x, items: list, added: list.reduce((n, b) => n + (b.added ?? 0), 0) };
      });
    },
    inside: (g) => g.items && (open.has(g.id) ? g.items : []),
    columns: (list) => list.map((c) => ({ ...c, sig: (b) => (b.items ? JSON.stringify([b.items.map((x) => [x.id, x.verified, x.check]), from(b)]) : String((c.sig ?? c.value)(b))), cell: (b) => (b.items ? says[c.id]?.(b) ?? "" : c.cell ? c.cell(b) : String(c.value(b))) })),
  };
}

/** The backups of each machine or container that was deleted here and that this one can be rid of at once. */
function leftBehind(N) {
  const groups = new Map();
  for (const b of N.backups.items.filter((x) => whose(x) === "earlier" && x.deleted)) groups.set(`${b.vm} ${b.deleted}`, [...(groups.get(`${b.vm} ${b.deleted}`) ?? []), b]);
  const whole = (b) => b.verified && !b.verified.damaged;
  // The last whole one waits for the new machine to have another, so with only that there is nothing to do.
  return [...groups.values()].filter((g) => g.length > 1 || N.backups.items.some((b) => b.vm === g[0].vm && whose(b) === "own" && whole(b)));
}

/** First what would go and what stays, as the server says it. */
const deleteEarlier = (b) => attempt(api(`${b.url}/earlier`).then((p) => {
  const stay = p.items.filter((i) => i.fate !== "goes"), it = `${b.container ? "container" : "machine"} ${b.vm}`;
  const kept = stay.length > 0 && [h("p", {}, `${stay.length === 1 ? "One stays" : `${stay.length} stay`}:`), h("ul", {}, stay.map((i) => h("li", {}, `${date(i.created)}: ${WHY[i.fate] ?? i.fate}`))),
    stay.some((i) => ["whole", "unsure"].includes(i.fate)) && h("p", { class: "muted" }, `It can go once a ${it} that is here has a verified backup of its own. To be rid of it before, delete it by itself.`)];
  const about = h("p", {}, `They are of ${b.name}, the ${it} that was deleted on ${date(b.deleted)}${p.takes === null ? "" : `, and take ${bytes(p.takes)}`}. No rule deletes them. What the ${it} of now has is not touched.`);
  if (!p.goes) return show(`Backups of an earlier ${it}`, about, kept);
  openDialog(`Delete the backups of an earlier ${it}`, [about, h("p", {}, h("b", {}, `${plural(p.goes, "backup")} of ${p.items.length} ${p.goes === 1 ? "is" : "are"} deleted for good${p.freed === null ? ". How much that frees is not known, because one is damaged" : `, which frees ${bytes(p.freed)}`}.`)), kept,
    b.copy && h("p", { class: "muted" }, "Their second copies are not deleted.")], `Delete ${plural(p.goes, "backup")}`, () => run(`${b.url}/earlier`, { method: "DELETE" }), { danger: true });
}));

/** Only a person can know it: what may tell them is shown, the names they had above all. */
export function claim(vm) {
  const list = unknownBackups(vm), names = [...new Set(list.map((b) => b.name))], other = names.filter((n) => n !== vm.settings.name);
  openDialog(`Backups of machine ${vm.id}`, [
    h("p", {}, `${plural(list.length, "backup")} with the number ${vm.id} ${list.length === 1 ? "was" : "were"} made before machines had an identity. If a machine ${vm.id} was deleted once and ${vm.settings.name} took its number, some may be of the other one.`),
    h("ul", { class: "plan" }, list.slice(0, 12).map((b) => h("li", {}, h("div", { class: "grow" }, b.name, h("small", {}, date(b.created)))))),
    list.length > 12 && h("p", { class: "muted" }, `And ${list.length - 12} older.`),
    other.length > 0 && h("p", {}, `Some were made with another name: ${other.join(", ")}. It was renamed, or it is another machine.`),
    h("p", { class: "muted" }, "Once they are its own, they count as its backups, and the old automatic ones are deleted as the new ones are made. This cannot be undone. Until then they stay, and can be restored."),
  ], `All are of ${vm.settings.name}`, () => post(`${vm.url}/backups/claim`));
}

const notFreed = (x) => (x.created ? `The backup of ${x.name} from ${date(x.created)} cannot be read, and without knowing what it needs nothing is cleaned up. Delete it, and check the drive.` : `${x.why}.`);

export function backupSigns(N) {
  const b = N.backups, copy = b.repositories?.copy, act = { label: "Open backups", href: `${N.link}/backups` };
  const one = (key, level, title, detail, more) => ({ key, level, path: "/backups", title, detail, act, ...more });
  // Slow is not broken: the page itself says it.
  if (b.late) return [];
  const hard = b.repositories?.drives?.hard_lines?.length ? [one("backups:drive", "warn", "Without the drive of the backups, no machine would start with the node", "Its service waits for that drive. The page has the lines to change.")] : [];
  if (b.error) return [...hard, one("backups", b.repositories?.first.state === "new" ? "warn" : "bad", b.repositories?.first.state === "new" ? "The backup repository has not been created yet" : "Backups are not available", b.error)];
  const bad = b.items.filter((x) => x.verified?.damaged), dead = b.items.filter((x) => x.trial?.outcome === "failed"), late = b.items.filter((x) => x.copy?.state === "failed");
  /** Another copy of what these are of, if it is still here. */
  const again = (list) => { const all = ready(N).filter((v) => list.some((x) => x.vm === v.id && whose(x) === "own")); return all.length ? { act: { label: "Back up now", run: () => all.forEach((v) => v.run()) }, also: act } : {}; };
  /** Whoever may ask for it, of those that they may. */
  const mend = (list) => { const all = list.filter((x) => can("operator", "vm-backup", x.vm)); return all.length ? { act: { label: "Repair", run: () => all.forEach((x) => attempt(post(`${N.base}/backups/${x.id}/verify`))) }, also: act } : {}; };
  const machines = N.vms.some((v) => v.disks.length && !v.template), contained = boxes(N).length > 0, both = [machines && "machines", contained && "containers"].filter(Boolean).join(" and ");
  const of = (list) => [...new Set(list.map((x) => x.name))].join(", "), behind = everywhere("administrator", "backups-manage") ? leftBehind(N) : [];
  const what = (groups) => [groups.some((g) => !g[0].container) && "machines", groups.some((g) => g[0].container) && "containers"].filter(Boolean).join(" and ");
  const first = b.repositories?.first, stopped = first?.waits && b.policy.every_hours !== null;
  return [
    ...hard,
    ...(stopped ? [one("backups:waits", "bad", "No automatic backup is being made", `The backups are kept in another place now, and ${first.previous_seen ? "those of before are not in it yet" : "nobody could look at those of before"}. Bring them, or leave them and begin from nothing.`)] : []),
    ...(b.hours?.error && b.policy.every_hours !== null ? [one("backups:hours", "warn", "The automatic backups begin at any hour", `${b.hours.error}.`)] : []),
    ...(b.hours?.short && b.policy.every_hours !== null ? [one("backups:short", "warn", `${plural(b.hours.short.machines.length, "machine")} had no turn in the last stretch: it is too short`, `${b.hours.short.machines.map((id) => nameOf(id, N) ?? `machine ${id}`).join(", ")}. Those go first in the next one.${b.hours.needs ? ` By how long the last ones took, one of each takes about ${duration(b.hours.needs)}.` : ""}`,
      everywhere("administrator", "backups-manage") ? { act: { label: "Change the hours…", run: () => editPolicy(N) } } : {})] : []),
    ...(behind.length ? [one(`backups:earlier:${behind.map((g) => `${g[0].vm}.${g[0].deleted}`).join(" ")}`, "note", behind.length === 1 ? `The backups of ${behind[0][0].name}, which was deleted, stay until somebody deletes them` : `The backups of ${behind.length} deleted ${what(behind)} stay until somebody deletes them`, `${plural(behind.flat().length, "backup")} of ${of(behind.flat())}, which added ${bytes(behind.flat().reduce((n, x) => n + (x.added ?? 0), 0))} when they were made. No rule deletes them.`,
      behind.length === 1 ? { act: { label: "Delete them…", run: () => deleteEarlier(behind[0][0]) }, also: act } : {})] : []),
    ...(bad.length ? [one("backups:damaged", "bad", `${plural(bad.length, "backup")} damaged, of ${of(bad)}`, "It cannot be trusted to restore anything. Repairing it takes what it lacks from the second copy, or from the disks of the machine where they are still the same. Check the drive of the backups too.", mend(bad))] : []),
    ...Object.entries(b.last_whole ?? {}).map(([id, x]) => one(`backups:last:${id}`, "warn", `The only whole backup of ${nameOf(Number(id), N) ?? `machine ${id}`} is from ${date(x.created)}`, "Those made after it are damaged or nobody has read them, so its rule keeps it although it is old. Make another one.", again([{ vm: Number(id), of: "own" }]))),
    ...Object.entries(b.held ?? {}).map(([id, x]) => one(`backups:held:${id}`, "bad", Number(id) ? x.backup ? `The last backup of ${nameOf(Number(id), N) ?? `machine ${id}`} looks like an attack` : `Some backups of ${nameOf(Number(id), N) ?? `machine ${id}`} may lack something` : "It is not known whether some backup looks like an attack", `${x.reasons.join(". ")}. No old backup is deleted by its rule until somebody decides.`, Number(id) && Number(id) <= 1_000_000 ? { act: { label: "See the signs", href: `${N.link}/backups/signs/${id}` }, also: act } : {})),
    ...(b.unreadable.length ? [one("backups:unreadable", "warn", `The record of ${plural(b.unreadable.length, "backup")} cannot be read`, "Nothing old is cleaned up until it is deleted.")] : []),
    ...(b.not_freed && !b.unreadable.length ? [one("backups:not-freed", "warn", "The space of the deleted backups is not freed", notFreed(b.not_freed))] : []),
    ...(dead.length ? [one("backups:trial", "bad", `A restored copy of ${of(dead)} did not start`, "It was tried without network. The original machine is not affected.")] : []),
    // Whole is one thing, and that it starts is another.
    ...(everywhere("administrator", "backups-manage") && b.trials && b.trials.every_days == null && !b.items.some((x) => x.trial) && b.items.some((x) => !x.container && x.verified && !x.verified.damaged) ? [one("backups:untried", "note", "Nobody has tried whether the backups start",
      "They are whole, and that does not say that a system starts from them. Oxhive can start each one by itself, apart and without network, and delete it afterwards.", { act: { label: "Test them by themselves…", run: () => editTrials(N, 7) }, also: act })] : []),
    ...(copy && ["absent", "error"].includes(copy.state) ? [one("backups:copy", "warn", "The second copy of the backups is not available", whyNot(copy))] : copy?.error || late.length ? [one("backups:copy", "warn", "The second copy of the backups is not complete", copy?.error ?? `Of ${of(late)}`)] : []),
    ...(b.location && b.policy.every_hours === null && both ? [one("backups:off", "note", `${both[0].toUpperCase()}${both.slice(1)} are not backed up by themselves`, b.beside_machines ? "Automatic backups are off, and the ones made by hand are on the same drive as the disks." : "Automatic backups are off.",
      everywhere("administrator", "backups-manage") ? { act: { label: "Turn on…", run: () => editPolicy(N) } } : {})] : [])];
}

const every = (n) => (n === 24 ? "every day" : n % 24 === 0 ? `every ${n / 24} days` : `every ${plural(n, "hour")}`);

const restoreBox = (b, url) => openDialog(`Restore ${b.name}`, [
  h("p", {}, `A new container is created as it was on ${date(b.created)}, with its volumes. No existing one is changed.`),
  h("p", { class: "muted" }, "Backups do not have the values of its secrets: write them again before starting it. If one of its volumes, or a container with its name, is still here, the restored one gets another name, and its published ports only if they are free."),
  comesProtected(),
], "Restore", () => post(`${url}/restore`, {}));

const still = (b, N) => N.vms.some((v) => v.id === b.vm) || fleet.vms().some((v) => v.settings.name === b.name);
/** What is seldom chosen: without opening it, it is as it was. */
const madeWith = (N) => h("details", { class: "more" }, h("summary", {}, "Another number, address or place"), h("div", { class: "fields inner" },
  field("Machine ID", "id", { type: "number", min: 100, max: 999999, required: false, placeholder: "Automatic" }),
  select("Network address", "address", [["", "The one it had"], ["new", "A new one"]], ""),
  h("p", { class: "muted" }, "Many systems lose their network with a new address. With the same one, the copy and the original cannot run at once on a bridge. With a new one, its guest agent gives it another identity and it is connected by itself."),
  copiedField(N, "Where they were")));
const restore = (b, url, N) => b.container ? restoreBox(b, url) : attempt(readyStorage(N).then(() => openDialog(`Restore ${b.name}`, [
  h("p", {}, `A new machine is created as it was on ${date(b.created)}. No existing machine is changed.`),
  still(b, N) && h("p", {}, "The original is still here, so this one starts with its network cards connected to nothing, except those in NAT. You connect it on its page when the original is off."),
  madeWith(N),
  comesProtected(),
  restoreNote(b),
  cutNote(b),
], "Restore", (f) => post(`${url}/restore`, { id: f.get("id") ? Number(f.get("id")) : null, new_address: f.get("address") === "new", locations: readCopied(f) }))));

const runIt = (b, N) => attempt(readyStorage(N).then(() => openDialog(`Start ${b.name} from its backup`, [
  h("p", {}, `A new machine runs in seconds as it was on ${date(b.created)}. It reads from the backup while its disks arrive; after that it is like any other. No existing machine is changed.`),
  madeWith(N),
  comesProtected(),
  h("p", { class: "muted" }, "Until its disks have arrived it is slower, it cannot be backed up nor moved, and this backup cannot be deleted. If the backups cannot be reached, the machine pauses and goes on when they return."),
  cutNote(b),
], "Start", (f) => post(`${b.url}/run`, { id: f.get("id") ? Number(f.get("id")) : null, new_address: f.get("address") === "new", locations: readCopied(f) }))));

/** Only to be read. */
function show(title, ...content) {
  const dlg = h("dialog", { class: "wide", "aria-label": title, onclose: () => dlg.remove() }, h("h2", {}, title), h("div", { class: "fields" }, content),
    h("div", { class: "actions" }, btn("Close", () => dlg.close(), "primary")));
  document.body.append(dlg);
  dlg.showModal();
}

// ---- Test restores ----

const TRIAL = { started: ["running", "Started"], failed: ["failed", "Did not start"], unfinished: ["warn", "Not done"] };
const trialState = (t) => (!t ? "" : t.outcome === "running" ? h("span", { class: "use" }, `Testing, ${pct(progress(t))}`) : state(...TRIAL[t.outcome]));
/** Not asked about: the original is not touched, and it can be cancelled. */
const tryIt = (b) => attempt(post(`${b.url}/trial`));
const result = (b) => show(`Test restore of ${b.name}`, h("p", {}, state(...TRIAL[b.trial.outcome])), h("p", {}, `${b.trial.detail}.`),
  h("p", { class: "muted" }, "It was restored to a temporary machine that nobody sees, without network, started for a while and deleted. That shows whether an operating system starts, not whether its services work."),
  h("p", { class: "muted" }, `Tested on ${date(b.trial.at)} with the backup of ${date(b.created)}.`),
  b.trial.screen && can("operator", "vm-console", b.vm) && [h("p", {}, "The last thing on its screen:"), h("img", { class: "shot", src: `/api${b.url}/trial/screen`, alt: "Screen of the temporary machine" })]);

/** The machine it was made from, if it is still there. */
const mine = (b, S) => b.of === "own" && S.vms.find((v) => v.id === b.vm);
export const backupMenu = (b, S) => [
  { label: "Restore…", icon: "reset", why: lessHere("operator", "vm-restore"), run: () => restore(b, b.url, b.home) },
  ...(b.container ? [] : [{ label: "Start from the backup…", icon: "play", why: lessHere("operator", "vm-restore") ?? lessHere("operator", "vm-power"), run: () => runIt(b, b.home) },
  { label: "Start without network…", icon: "play", why: lessHere("operator", "vm-restore") ?? lessHere("operator", "vm-power"), run: () => isolate(b, b.home) }]),
  ...(S && mine(b, S) ? [{ label: "Restore over the machine…", icon: "reset", why: less("administrator", "vm-put-back", b.vm), run: () => putBack(b, mine(b, S)) }] : []),
  ...(S && mine(b, S) ? [{ label: "Signs of an attack", icon: "alert", why: less("operator", "vm-backup", b.vm), run: () => { location.hash = `${S.link}/backups/signs/${b.vm}`; } }] : []),
  ...(S ? [{ label: "Browse files", icon: "search", why: less("operator", "vm-files", b.vm), run: () => { location.hash = `${S.link}/backups/${b.id}/files`; } }] : []),
  { label: b.verified?.damaged ? "Repair" : "Verify again", icon: "search", why: less("operator", "vm-backup", b.vm), run: () => attempt(post(`${b.url}/verify`)) },
  ...(b.container ? [] : [b.trial?.outcome === "running" ? { label: "Cancel test", icon: "stop", why: lessHere("operator", "vm-restore"), run: () => attempt(api(`${b.url}/trial/cancel`, { method: "POST" })) }
    : { label: "Test restore", icon: "play", why: lessHere("operator", "vm-restore"), run: () => tryIt(b) }]),
  ...(b.trial && b.trial.outcome !== "running" ? [{ label: "Result of the test…", icon: "log", run: () => result(b) }] : []),
  ...(b.copy?.reason ? [{ label: "Why it is not copied…", icon: "log", run: () => show(`Second copy of ${b.name}`, h("p", {}, `${b.copy.reason}.`)) }] : []),
  { label: "Protect…", icon: "save", why: less("administrator", "vm-delete-backups", b.vm), run: () => protect(b, S) },
  ...(S && mine(b, S) ? [{ label: "How long they stay…", icon: "edit", why: less("administrator", "vm-delete-backups", b.vm), run: () => editOwnRule(S, b.vm, b.name) }] : []),
  { label: "Delete…", icon: "trash", danger: true, why: less("administrator", "vm-delete-backups", b.vm) || b.kept_because, run: () => ask("Delete backup", `The copy of ${b.name} from ${date(b.created)} is deleted for good. Other backups are not affected${b.copy ? ", nor is its second copy" : ""}.`, "Delete", () => run(`${b.url}`, { method: "DELETE" })) },
];

// ---- Repositories with a key ----

const LOSE = "If you lose both the passphrase and the recovery key, the backups are lost: nobody can recover them.";

/** The recovery key is shown once, and nothing exists until it is typed back. */
const create = (place, repo, again) => openDialog(place === "copy" ? "Create the second repository" : "Create an encrypted repository", [
  h("p", {}, `It is created in ${repo.location}${repo.free === null ? "" : `, with ${bytes(repo.free)} free`}. ${repo.far ? "" : "Make sure that its drive is connected."}`),
  h("p", {}, repo.far ? "It is encrypted with a passphrase that only this node has. A recovery key is made as well, for the day this node is lost: without it, nobody could read the copies then."
    : "It is encrypted with the passphrase in the file that the server was given. A recovery key is made as well, for the day that file is lost."),
  h("p", {}, h("b", {}, LOSE)),
  again && h("p", {}, "There was already a repository there. If its drive is only disconnected, cancel and connect it: the new one starts without any of its backups."),
], "Show the recovery key", async () => {
  const url = `/backups/key/${place}`;
  const { recovery } = await api(url, { method: "POST", body: { again } });
  openDialog("Recovery key", [
    h("p", {}, "Print it or write it down, and keep it away from this machine. It is not shown again."),
    h("pre", { class: "secret" }, recovery),
    field("Type it from your copy", "typed", { autocomplete: "off", spellcheck: "false" }),
    h("p", { class: "muted" }, `${LOSE} Nothing is created until the key matches.`),
  ], "Create", async (f) => {
    await run(url, { method: "PUT", body: { recovery: f.get("typed"), again } });
  }, { wide: true });
}, { danger: again });

/** The passphrase is written by the person on the node: it never passes through the browser. */
const passphrase = (N, file) => (onLinux(N) ? [`Write a long passphrase, in a single line, in a file that only the service can read. Run this, type it, and press Enter and Ctrl+D.`, `install -o oxhive -g oxhive -m 400 /dev/stdin ${file}`] : [`Write a long passphrase, in a single line, in the file ${file}. Only the user of the server should be able to read it.`]);
const mounted = (N, folder) => onLinux(N) && driveOf(N, folder) === null && [`This node has no drive in ${folder} yet, so the backups would go to the drive of the system. Connect the drive and mount it first, with a line in /etc/fstab that has the option nofail: with it, the node also starts when the drive is missing. Then open these steps again.`];
const own = (N, folder) => onLinux(N) && ["Make the folder on that drive, which has to be mounted, and give it to the service.", `install -d -o oxhive -g oxhive -m 700 ${folder}`];
const place = (N, name) => (onLinux(N) ? `/mnt/${name}` : `D:\\${name}`), keyFile = (N, name) => (onLinux(N) ? `/etc/oxhive/${name}.key` : `C:\\ProgramData\\oxhive\\${name}.key`);
const howToMove = (N) => guide("Keep the backups on another drive", ["Where they are now, a broken drive would take the machines and their backups at once. The ones already made stay in the old folder, and this page then offers to bring them."],
  [["New folder", "folder", place(N, "backups")]], ({ folder }) => [mounted(N, folder), own(N, folder), ...withOptions(N, ["--backup-dir", folder], folder)]);
const howToEncrypt = (N) => guide("Encrypt the backups", ["An encrypted repository is a new one, in another folder. This page then offers to create it and to bring these backups to it.", `${LOSE} Keep a copy of both away from this machine.`],
  [["New folder", "folder", place(N, "backups")], ["Passphrase file", "key", keyFile(N, "backups")]], ({ folder, key }) => [mounted(N, folder), own(N, folder), passphrase(N, key), ...withOptions(N, ["--backup-dir", folder, "--backup-key-file", key], folder)]);
const howToCopy = (N) => guide("Keep a second copy", ["Each backup is copied, encrypted, to another drive or to a network share that the system has mounted. If that drive is missing, the first backups go on as usual and this page says so.", SPACE],
  [["Folder", "folder", place(N, "second-copy")], ["Passphrase file", "key", keyFile(N, "second-copy")]], ({ folder, key }) => [mounted(N, folder), own(N, folder), passphrase(N, key), ...withOptions(N, ["--backup-copy-dir", folder, "--backup-copy-key-file", key], folder)]);
/** What earlier versions told to write. Oxhive does not change its own service: a person does. */
const howToFree = (N, list) => guide("Start without the drive of the backups", ["The service of Oxhive has lines that make it wait for that drive. If the drive is missing when this node starts, Oxhive does not start, and none of the machines does.", "Change only these lines. It counts from the next start of the node, and nothing has to be restarted now."], [], () => [
  ...[...new Set(list.map((x) => x.file))].flatMap((file) => [
    ["Open the lines of the service.", file.endsWith("/override.conf") ? "systemctl edit oxhive" : `nano ${file}`],
    ...list.filter((x) => x.file === file).map((x) => (x.then ? ["In the place of the first one, write the second.", x.now, x.then] : ["Delete this line.", x.now])),
    !file.endsWith("/override.conf") && ["Let the system read it again.", "systemctl daemon-reload"]])]);
const SPACE = "Nothing is ever deleted there automatically, not even what is deleted here, because the folder may be shared with other servers. When space runs short, delete old copies by hand.";

/** `wish` is what is chosen beforehand, where nothing was. */
function editTrials(S, wish = "") {
  const now = S.backups.trials.every_days;
  const keep = unlessChanged(S.backups.revisions?.trials, async () => (await api(`${S.base}/backups`)).revisions?.trials);
  const choices = [["", "Never"], [1, "Every day"], [7, "Every week"], [30, "Every 30 days"]];
  openDialog("Automatic test restores", [
    select("Test each machine", "every", choices.concat([null, 1, 7, 30].includes(now) ? [] : [[now, `Every ${now} days`]]), now ?? wish),
    h("p", {}, "The last verified backup is restored to a temporary machine without network, started and deleted, one machine at a time."),
    h("p", { class: "muted" }, "It is not done without enough free space and memory. It tells whether an operating system starts, not whether its services work."),
  ], "Save", (f) => keep((q) => run(`${S.base}/backups/trials${q}`, { method: "PUT", body: { every_days: f.get("every") ? Number(f.get("every")) : null } })));
}

// ---- Pages ----

export function backupsPage(S, nameOf) {
  const detail = h("p", { class: "muted" }), notes = h("ul", { class: "notes" }), rules = h("div", { class: "rules" });
  // Where they are kept, and with which keys, is for whoever decides about everything.
  const admin = everywhere("administrator", "backups-manage"), whole = me().rules;
  // The recovery key is only shown at the node that will use it.
  const there = (state) => (S.base && ["new", "absent"].includes(state) ? `. It is created from the web interface of ${S.name}` : "");
  const edit = () => editPolicy(S, nameOf);
  const draw = () => { const b = S.backups; list.set(groups.rows(points.rows(b.items)), b.late ? () => h("p", {}, "The backups have not answered yet.") : b.error ? () => h("p", {}, "The backups cannot be listed now.") : undefined); }, points = pointsApart(draw);
  const groups = folded(draw, (b) => origin(b, nameOf(b.vm)), (g) => {
    const b = g.items[0];
    return whose(b) !== "earlier" || !b.deleted ? "" : menuButton(() => [{ label: "Delete them…", icon: "trash", danger: true, why: lessHere("administrator", "backups-manage"), run: () => deleteEarlier(b) }], `Actions for the backups of ${b.name}, deleted on ${date(b.deleted)}`);
  });
  const list = table({
    label: "Backups", id: (b) => b.id, menu: (b) => backupMenu(b, S), inside: groups.inside,
    columns: groups.columns([
      { id: "name", label: "Machine", value: (b) => b.name, sig: (b) => `${nameOf(b.vm)} ${b.of} ${b.deleted}`,
        cell: (b) => { const from = origin(b, nameOf(b.vm)); return h("div", { class: from && "alert-text" }, from ? b.name : h("a", { href: placeOf(b.vm, S) }, b.name), from && h("small", { class: "origin" }, from), h("small", { class: "only-narrow" }, date(b.created))); } },
      { id: "created", label: "Made", hide: "narrow", value: (b) => b.created, cell: (b) => date(b.created) },
      { id: "state", label: "State", value: (b) => (!b.verified ? 1 : b.verified.damaged ? 2 : 0), sig: (b) => `${b.verified?.damaged} ${b.check} ${b.verified?.shared_with} ${b.protected_until} ${b.kept_because}`, cell: checked },
      { id: "copy", label: "Second copy", hide: "medium", value: (b) => b.copy?.state ?? "", cell: (b) => (b.copy ? state(...{ copied: ["running", "Copied"], pending: ["stopped", "Pending"], failed: ["failed", "Failed"] }[b.copy.state]) : "–") },
      { id: "trial", label: "Test restore", hide: "narrow", value: (b) => b.trial?.outcome ?? "", sig: (b) => (b.trial ? `${b.trial.outcome} ${Math.round(progress(b.trial))}` : ""), cell: (b) => trialState(b.trial) || "–" },
      { id: "kind", label: "Kind", hide: "medium", value: (b) => (b.point ? "Copy point" : b.automatic ? "Automatic" : "Manual") },
      { id: "size", label: "Disks", num: true, hide: "wide", value: (b) => b.size, cell: (b) => bytes(b.size) },
      { id: "read", label: "Data", num: true, hide: "medium", value: (b) => b.read, cell: (b) => bytes(b.read) },
      { id: "added", label: "Space added", num: true, hide: "wide", value: (b) => b.added, cell: (b) => (b.added === null ? "" : bytes(b.added)) },
      { id: "more", label: "", value: () => 0, cell: (b) => menuButton(() => backupMenu(S.backups.items.find((x) => x.id === b.id) ?? b, S), `Actions for ${b.id}`) },
    ]),
    empty: () => h("p", {}, ["There are no backups yet.", ready(S).length > 0 && [" ", btn(`Back up ${counted(ready(S).map((v) => v.id))} now`, () => ready(S).forEach((v) => v.run()), "plain")]]),
  });

  const row = (title, text, ...tools) => {
    const all = tools.flat(3).filter(Boolean);
    return h("div", {}, h("h2", {}, title), h("span", { class: "grow" }, text), all.length > 0 && h("span", { class: "line" }, all));
  };
  const running = (p) => h("span", { class: "use" }, `${p.backup || "Preparing"}, ${bytes(p.done)} of ${bytes(p.total)}`, meter(progress(p), true));
  const cancel = () => btn("Cancel", () => attempt(api(`${S.base}/backups/copy/cancel`, { method: "POST" })), "plain");

  function encryption(first) {
    const again = first.state === "absent";
    const text = { plain: "Off. Anyone who can read the folder can read the disks", ready: "On. Keep the passphrase and the recovery key away from this machine: without both, the backups are lost",
      new: "Ready to start: the encrypted repository has not been created yet", absent: "The repository is not there", error: "The repository cannot be opened" }[first.state];
    if (first.silent_since) return row("Encryption", `Its drive has not answered since ${date(first.silent_since)}`);
    return row("Encryption", `${text}${there(first.state)}`, admin && first.state === "plain" && btn("Set up…", () => howToEncrypt(S), "plain"),
      whole && !S.base && ["new", "absent"].includes(first.state) && first.encrypted && btn(again ? "Create another…" : "Create…", () => create("first", { ...first, location: S.backups.location }, again), "plain"));
  }
  function second(copy, items) {
    if (!copy) return row("Second copy", "None. Whatever destroys this folder takes every backup", whole && !S.base && btn("Set up…", () => chooseKind(S, () => howToCopy(S), chosen), "plain"));
    // The first one may take days, and what its key can do matters from the beginning.
    if (copy.running) return row("Second copy", [running(copy.running), copy.silent_since && h("small", {}, `Its drive has not answered since ${date(copy.silent_since)}.`), copy.far && h("small", {}, `${placeText(copy.far)}.`)], everywhere("operator", "backups-copy") && cancel());
    items = items.filter((b) => !b.point);
    const done = items.filter((b) => b.copy?.state === "copied").length;
    const text = { ready: `${S.backups.error ? "Connected, in" : items.length ? `${done} of ${items.length} copied to` : "Nothing to copy yet. The place is"} ${copy.location}${copy.free === null ? "" : `, ${bytes(copy.free)} free`}${copy.last ? `, up to date on ${date(copy.last)}` : ""}`,
      new: "Ready to start: its repository has not been created yet", absent: copy.silent_since ? "Its drive does not answer" : S.backups.error ? "Not connected" : `Not connected. ${done} of ${items.length} were copied`, error: "It cannot be opened", checking: "Checking" }[copy.state];
    const far = copy.far && whole && !S.base && [btn("Change…", () => choosePlace(S, copy, chosen), "plain"), btn("Stop…", () => leavePlace(copy), "plain")];
    return row("Second copy", [`${text}${there(copy.state)}`, copy.far && h("small", {}, `${placeText(copy.far)}.`)],
      copy.state === "ready" && [everywhere("operator", "backups-copy") && btn("Copy now", () => attempt(post(`${S.base}/backups/copy`)), "plain"), h("a", { class: "btn plain", href: `${S.link}/backups/copy` }, "Open")],
      whole && !S.base && (copy.state === "new" || copy.state === "absent" && !copy.far && !copy.silent_since) && btn(copy.state === "new" ? "Create…" : "Create another…", () => create("copy", copy, copy.state === "absent"), "plain"), far);
  }
  /** A new place has no repository yet: its recovery key comes next. */
  const chosen = (r) => { if (!r.exists) create("copy", { ...S.backups.repositories?.copy, location: "the place that you chose", free: null, far: r }, false); };
  const others = whole && !S.base ? received(S, row) : null;
  function previous(first) {
    if (first.bringing) return row("Previous backups", running(first.bringing), admin && cancel());
    if (!first.previous || !["ready", ...(first.waits ? ["plain"] : [])].includes(first.state)) return null;
    const text = first.previous_seen === false ? `It could not be seen whether there are backups in ${first.previous}` : `There are backups in ${first.previous}`;
    return row("Previous backups", first.waits ? [h("span", { class: "state failed" }, text), h("small", {}, "No automatic backup is made until they are here or you leave them. By hand they can be made.")] : text, admin && [
      btn("Bring them here…", () => openDialog("Bring the previous backups", [
        h("p", {}, `Those in ${first.previous} are copied to this repository and read back. It can be cancelled and continued.`),
        h("p", { class: "muted" }, "The old folder is left as it is: once you have checked the result, delete it yourself, above all if it was not encrypted."),
      ], "Bring them", () => { attempt(post(`${S.base}/backups/previous`)); }), "plain"),
      btn("Leave them…", () => ask("Leave the previous backups", `They stay in their folder, if it is still there, and this page stops offering them.${first.waits ? " Automatic backups begin here from nothing, so the first one of each machine is whole. Do this also if their drive is gone for good, or if you moved them here yourself." : ""}`, "Leave them", () => run(`${S.base}/backups/previous`, { method: "DELETE" })), "plain")]);
  }

  /** Machines with backups that may not be theirs. */
  const doubtful = () => S.vms.filter((v) => unknownBackups(v).length);
  /** Those that no rule here deletes: of machines that are not here, or of nobody knows which. */
  const staying = () => S.backups.items.filter((b) => whose(b) === "unknown" || (b.automatic && whose(b) === "earlier"));
  function unruled(all, vms) {
    const old = all.filter((b) => whose(b) === "unknown").length, why = [all.length > old && `of machines${all.some((b) => b.container) ? " or containers" : ""} that are not here`, old && "from before machines had an identity"].filter(Boolean).join(" or ");
    return row("Not under any rule", `${plural(all.length, "backup")} ${why}. ${all.length === 1 ? "It stays" : "They stay"} until somebody deletes ${all.length === 1 ? "it" : "them"}${vms.length ? " or says whose they are" : ""}`, admin && vms.slice(0, 5).map((v) => btn(`${v.settings.name}…`, () => claim(v), "plain", { "aria-label": `Say whose the backups of machine ${v.id} are` })), vms.length > 5 && h("span", { class: "muted" }, `and ${vms.length - 5} more machines`));
  }

  let key = "";
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Backups"), detail)), notes, rules, points.el, list.el],
    update() {
      const b = S.backups, r = b.repositories, copy = r?.copy, own = Object.keys(b.own_rules ?? {}).length;
      detail.textContent = b.location ? `Stored in ${b.location}` : b.late ? "Waiting for the list" : b.error ? "Not available" : "Of the machines you can use";
      const warnings = [
        ...(b.error && r?.first.state !== "new" ? [b.error] : []),
        ...(b.error && copy?.state === "ready" ? ["The second copy is connected: machines can be restored from it."] : []),
        ...(r?.drives?.hard_lines?.length ? [["Without the drive of the backups, this node would start none of its machines.", admin && btn("See what to change…", () => howToFree(S, r.drives.hard_lines), "plain")]] : []),
        ...(b.beside_machines ? [["The backups are on the same drive as the machines: if it broke, both would be lost.", admin && btn("Use another drive…", () => howToMove(S), "plain")]] : []),
        ...(copy && ["absent", "error"].includes(copy.state) ? [`Second copy: ${whyNot(copy)}`] : copy?.error ? [`Second copy: ${copy.error}`] : []),
        ...(copy?.same_drive ? ["The second copy is on the same drive as the first, or its drive is not mounted: a broken drive would take both."] : []),
        ...b.unreadable.map((id) => `The record of backup ${id} cannot be read. Nothing is cleaned up until it is deleted.`),
        ...(b.not_freed && !b.unreadable.length ? [`The space of the deleted backups is not freed. ${notFreed(b.not_freed)}`] : [])];
      const seen = [warnings, S.containers.data?.length > 0, b.held, b.replicas, r, b.policy, own, b.trials, b.items.map((x) => x.copy?.state), doubtful().map((v) => [v.id, v.settings.name, unknownBackups(v).length]), staying().map(whose)], now = JSON.stringify(seen);
      if (now !== key) {
        const at = [...rules.querySelectorAll(".btn")].indexOf(document.activeElement);
        key = now;
        redraw(notes, [...heldNotes(S, nameOf), ...warnings.map((w) => h("li", {}, h("div", { class: "line" }, w)))]);
        redraw(rules, [
          row("Automatic", b.policy.every_hours ? `${r?.first.waits ? "Stopped until you decide about the previous backups. Then every" : "Every"} machine${S.containers.data?.length ? " and container" : ""}, ${every(b.policy.every_hours)}${hoursText(b.hours)}${b.hours?.next_at && apart(b.hours.zone, b.hours.next_at) ? ` (next: ${bothHours(b.hours.next_at, b.hours.zone)})` : ""}, keeping ${keepText(b.policy.keep)}${protectText(b.policy.protect_days)}${own ? `. ${plural(own, "machine")} with a rule of ${own === 1 ? "its" : "their"} own` : ""}` : "Off", admin && btn("Change…", edit, "plain")),
          row("Automatic snapshots", ...generalSnapshots(S, nameOf, admin)),
          r && encryption(r.first), r && previous(r.first), r && second(copy, b.items), replicasText(S, nameOf) && row("The other site", replicasText(S, nameOf)), others?.el,
          staying().length > 0 && unruled(staying(), doubtful()),
          b.trials && row("Test restores", b.trials.every_days ? `Each machine, ${every(b.trials.every_days * 24)}` : "Only by hand", admin && btn("Change…", () => editTrials(S), "plain")),
        ]);
        if (at >= 0 && !rules.contains(document.activeElement)) rules.querySelectorAll(".btn")[at]?.focus();
      }
      draw();
    },
  };
}

/** What is in the second repository, which may be all that is left. */
export function copiesPage(S) {
  const detail = h("p", { class: "muted" }), notes = h("ul", { class: "notes" });
  const url = (b) => `${S.base}/backups/copy/${b.id}`;
  const then = async (work) => { await work; await load(); };
  const menu = (b) => [
    { label: "Restore…", icon: "reset", why: lessHere("operator", "vm-restore"), run: () => restore(b, url(b), S) },
    { label: "Verify", icon: "search", why: lessHere("operator", "backups-copy"), run: () => attempt(then(post(`${url(b)}/verify`))) },
    { label: "Delete…", icon: "trash", danger: true, why: lessHere("administrator", "backups-manage") || b.kept_because, run: () => ask("Delete second copy",
      `The copy of ${b.name} from ${date(b.created)} is deleted for good from ${place}. If the first repository still has that backup, it is copied again the next time.${S.backups.repositories?.copy?.far ? "" : " If other servers use this folder, make sure that it is not one of theirs."}`,
      "Delete", () => then(run(url(b), { method: "DELETE" }))) },
  ];
  let place = "";
  let copied = [];
  const draw = () => list.set(groups.rows(points.rows(copied))), points = pointsApart(draw);
  const groups = folded(draw, (b) => (whose(b) === "earlier" ? origin(b, true) : null));
  const list = table({
    label: "Second copies", id: (b) => b.id, menu, inside: groups.inside,
    columns: groups.columns([
      { id: "name", label: "Machine", value: (b) => b.name, sig: (b) => `${b.of} ${b.deleted}`, cell: (b) => (whose(b) === "earlier" ? h("div", { class: "alert-text" }, b.name, h("small", { class: "origin" }, origin(b, true))) : b.name) },
      { id: "vm", label: "ID", num: true, value: (b) => b.vm ?? "" },
      { id: "created", label: "Made", value: (b) => b.created, cell: (b) => date(b.created) },
      { id: "state", label: "State", value: (b) => (!b.verified ? 1 : b.verified.damaged ? 2 : 0), sig: (b) => `${b.verified?.damaged} ${b.check} ${b.verified?.shared_with} ${b.protected_until} ${b.locked_until} ${b.kept_because}`, cell: checked },
      { id: "size", label: "Disks", num: true, hide: "medium", value: (b) => b.size, cell: (b) => bytes(b.size) },
      { id: "read", label: "Data", num: true, hide: "narrow", value: (b) => b.read, cell: (b) => bytes(b.read) },
      { id: "added", label: "Space added", num: true, hide: "narrow", value: (b) => b.added, cell: (b) => bytes(b.added) },
      { id: "more", label: "", value: () => 0, cell: (b) => menuButton(() => menu(b), `Actions for ${b.id}`) },
    ]),
    empty: () => h("p", {}, "Nothing has been copied yet."),
  });
  const changed = (c) => (c.changes ?? []).map((x) => h("li", {}, changeText(x)))
    .concat((c.points ?? []).map((p) => h("li", {}, h("div", { class: "line" }, h("span", {}, pointText(p)), me().rules && !S.base && btn("Go back to before that…", () => goBack(S.backups.repositories.copy.far, p, load), "plain")))));
  async function load() {
    const c = await api(`${S.base}/backups/copy`);
    place = c.location;
    detail.textContent = `Stored in ${c.location}`;
    redraw(notes, changed(c).concat(c.unreadable.map((id) => h("li", {}, `The record of ${id} cannot be read. The next copy repairs it if the first repository still has it.`))));
    copied = c.items;
    draw();
  }
  /** Until there is a repository that opens, there is no list: that is said, and not that it is empty. */
  function waits(copy) {
    const text = { new: "Its repository has not been created yet, so nothing has been copied.", absent: whyNot(copy), error: copy.message, checking: "The place is being looked at." }[copy.state];
    detail.textContent = `In ${copy.location}`;
    redraw(notes, [h("li", {}, h("div", { class: "line" }, text, copy.state === "new" && me().rules && !S.base && btn("Create it…", () => create("copy", copy, false), "plain")))]);
    // Deleted by somebody, it does not open either, and what there was may still be below.
    if (copy.far?.lock && ["absent", "error"].includes(copy.state)) attempt(api(`${S.base}/backups/copy`).then((c) => notes.append(...changed(c),
      ...(c.changes?.length && !c.points?.length ? [h("li", {}, "The passphrase that this node has opens nothing of what was there. If there were copies, go back to Backups, press Change… and write the passphrase or the recovery key that they had.")] : []))));
  }
  let was = null;
  const about = h("p", { class: "muted" });
  const inside = h("div", {}, about, points.el, list.el);
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Second copy of the backups"), detail), h("div", { class: "tools" }, h("a", { class: "btn", href: `${S.link}/backups` }, "Back"))),
      notes, inside],
    async update() {
      const copy = S.backups.repositories?.copy, now = `${copy?.state} ${copy?.message}`, ready = !copy || copy.state === "ready";
      inside.hidden = !ready;
      about.textContent = `${copy?.far ? "What is deleted here stays there, unless the place has a rule of its own." : SPACE} A copy is only read back when you verify it.`;
      if (now === was) return;
      was = now;
      if (ready) await load(); else waits(copy);
    },
  };
}
