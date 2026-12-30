// The page of a machine: its screen, its hardware, its snapshots and its backups.

import { api, ask, attempt, btn, bytes, date, facts, h, icon, mib, missing, openDialog, plural, redraw, state } from "./lib.js";
import { insideOf, markName, osMark } from "./marks.js";
import { copyText } from "./steps.js";
import { PROCESSORS, fitTo, isArm } from "./arm.js";
import { menuButton, meter } from "./widgets.js";
import { usagePanel } from "./usage.js";
import { createConsole } from "./console.js";
import { beyond, can, everywhere } from "./users.js";
import { movePanel } from "./migrate.js";
import { folderPanel } from "./folders.js";
import { exportPanel } from "./export.js";
import { adopt, fleet, reached, whereItWent } from "./nodes.js";
import { guarded, stoppedText } from "./ha.js";
import { cardLines, groupsNote } from "./networks.js";
import { systemLines } from "./guest.js";
import { isWindows, preparedLines } from "./guest-tools.js";
import { guestLines } from "./templates.js";
import { canMove, cure, diskMoveProgress, diskPlace, failedNotes, moveDisk, readyStorage } from "./storage.js";
import { confinementLines, securityLines } from "./security.js";
import { scheduledPanel } from "./scheduled.js";
import { snapshotsPanel, suspendedNotes } from "./snapshots.js";
import { awayNote, awayText, editReplica, lagState } from "./replicas.js";
import { backupMenu, checked, claim, earlierBackups, ownBackups, progress, unknownBackups } from "./backups.js";
import { devicePanel, devicesKey, startsFrom } from "./devices.js";
import { attachDisk, attachTo, changeBus, deleteDetached, detachDisk, discDialog, diskNumber, busName, otherBus, takers, unsettledNotes } from "./change.js";
import { farNote, nicName } from "./systems.js";
import { growDisk } from "./grow.js";
import { portRows } from "./ports.js";
import { holdsPanel } from "./holds.js";
import { isolatedNotes } from "./looks.js";
import { copiesNotes, sharedKey } from "./copies.js";
import { hadNotes } from "./had.js";
import { restoredKey, restoredNotes } from "./putback.js";
import { resourcePanel } from "./resources.js";
import { encryptButton } from "./encryption.js";
import { NAME, changes, diskFields, dropNext, editVm, post, readDisk } from "./settings.js";
import { actions, go, leaving, mainAction, nameOf, network, networks, returning, startRule, vmLabel, vmMenu, waiting } from "./machines.js";

const usage = (percent, text) => [h("span", {}, text), meter(percent)];

const ENDED = { node: "The node ran out of memory", early: "The node was running out of memory", limit: "There was no memory left for it", ceiling: "It took too much memory", outside: "It was ended from outside", failed: "The program that runs it failed" };

/** How full the node was when the system ended a machine, who had it, and what to do. */
function memoryBefore(S, vm) {
  const { by, memory: m } = vm.ended_by ?? {};
  if (!["node", "early", "limit"].includes(by)) return [];
  const had = m?.machines.map((x) => `${x.id === vm.id ? "this one" : S.vms.find((v) => v.id === x.id)?.settings.name ?? `machine ${x.id}`} ${bytes(x.memory)}`).join(", ");
  const rest = m ? m.used - m.all_machines : 0;
  return [
    m && ` Just before, ${bytes(m.used)} of the ${bytes(m.total)} of the node were in use.${had ? ` The machines with most of it: ${had}.` : ""}${rest > 0 ? ` Everything else on the node had ${bytes(rest)}.` : ""}`,
    by !== "limit" ? ` Before it is started again, shut down or move a machine, or give one less memory.${by === "node" ? " Its priority says which one is stopped first." : ""}`
      : " Before it is started again, raise that limit, shut down or move a machine, or give one less memory.",
  ].filter(Boolean);
}

/** Why it is off, as far as it is known, and what one asks before starting it again. */
function restPanel(S, url) {
  const el = h("section", { class: "rest", "aria-label": "Why it is off" });
  let key = "", seen = null, asked = "";
  const by = (t) => `by ${t.user}, ${date(t.ended)}`;
  function why(vm, t) {
    if (vm.suspended?.returning) return ["Off", "It goes on as it was in a snapshot."];
    if (vm.suspended) return ["Suspended", vm.unread || vm.suspended.lost || vm.suspended.astray ? "What to do is said above." : "It goes on where it was when it is resumed."];
    if (vm.template) return ["It is a template", "It does not start: new machines are made from it."];
    const away = awayText(S, vm.id);
    if (away) return ["Off in this site", away];
    if (waiting(vm)) return ["It starts by itself soon", "Its turn in the automatic start has not come yet."];
    if (t?.state === "error" && ["start", "restart"].includes(t.action)) return ["It could not start", t.message];
    if (vm.ended) return [ENDED[vm.ended_by?.by] ?? "The system ended it", [vm.ended, ...memoryBefore(S, vm)]];
    if (t?.action === "shut down") return ["Shut down", `Asked for ${by(t)}.`];
    if (vm.lost) return ["It arrived, but did not get to run", `${vm.lost.charAt(0).toUpperCase()}${vm.lost.slice(1)}.`];
    // Once the service starts again, only the tasks remember it.
    const last = S.tasks.find((x) => x.vm === vm.id && x.ended && (x.action === "stop by the system" || /start|resume/.test(x.action)));
    if (last?.action === "stop by the system" && last.id > (t?.id ?? 0)) return ["It was ended by the system or from outside", last.message];
    if (t?.action === "force stop") return ["Stopped by force", `Asked for ${by(t)}. The system had no time to close its files.`];
    if (t && ["start", "restart", "resume"].includes(t.action)) return ["It stopped by itself", `Nobody asked for it here after it was started ${by(t)}. It was shut down from inside, or it failed.`];
    if (!vm.security_fixed && vm.settings.firmware === "uefi") return ["It has never been started", vm.settings.iso ? `It will boot from ${vm.settings.iso}.` : vm.guest ? "Its system configures itself the first time." : "There is no disc in its drive. Put one in with Edit, or it finds nothing to boot from."];
    if (seen === false) return ["Off", "There is no record of it running here."];
    return ["Off", "Why it stopped is not remembered: Oxhive keeps the last 200 actions."];
  }
  return { el, update(vm) {
    const t = S.tasks.find((x) => x.vm === vm.id && x.ended && ["start", "restart", "resume", "shut down", "force stop"].includes(x.action));
    const last = ownBackups(vm).find((b) => !b.point), doubt = unknownBackups(vm).length;
    // When it was last measured says when it was on, also if nobody remembers why it stopped.
    const started = `${vm.id} ${t?.id}`;
    if (asked !== started) { asked = started; (async () => { for (const r of ["day", "year"]) { const d = await api(`${url}/metrics?range=${r}`), i = d.series?.cpu?.average.findLastIndex((v) => v !== null) ?? -1; if (i >= 0) { seen = { at: d.from + i * d.step, rough: d.step > 3600 }; key = ""; return; } } seen = false; key = ""; })().catch(() => {}); }
    const [title, detail] = why(vm, t), now = JSON.stringify([title, detail, last?.id, last?.verified, last?.check, doubt, seen, vm.disks.length]);
    if (now === key) return;
    key = now;
    redraw(el, [h("h2", {}, title), h("p", {}, ...[detail].flat()), h("dl", {},
      seen && !vm.template && h("div", {}, h("dt", {}, "Last seen on"), h("dd", {}, seen.rough ? new Date(seen.at * 1000).toLocaleDateString("en", { dateStyle: "medium" }) : date(seen.at))),
      vm.disks.length > 0 && h("div", {}, h("dt", {}, "Last backup"), h("dd", {}, S.backups.error ? "Not known" : last ? [date(last.created), ", ", checked(last)[0]] : doubt ? "None that is surely its own" : "None")))]);
  } };
}

/** Only its screen, for a window of its own. */
export function screenPage(S, id) {
  const find = () => S.vms.find((v) => v.id === Number(id)), con = createConsole(`${S.base}/vms/${id}`, find);
  let was = null;
  return { el: [h("h1", { class: "sr" }, "Screen"), con.el], bare: true, stop: con.stop, update() {
    const vm = find(), to = !vm && was && whereItWent(S, Number(id), was), there = to?.node?.vms.find((v) => v.id === Number(id));
    was = vm ?? was;
    // If it was moved, its window goes with it.
    if (there) { location.replace(there.href.replace("/vm/", "/screen/")); return; }
    document.title = was?.settings.name ?? `Machine ${id}`;
    con.setRunning(Boolean(vm) && vm.status !== "stopped" && reached(S), to ? `It is now on ${to.name}` : !vm ? "This machine is no longer here" : reached(S) ? "Powered off" : "Not reachable");
  } };
}

/** `show` puts something else in its place. */
export function vmPage(S, id, show) {
  const url = `${S.base}/vms/${id}`;
  let was = null, gone = 0, arrived = "";
  const mark = h("span", { class: "of-os" }), title = h("h1"), about = h("p", { class: "muted" }), status = h("span"), tools = h("div", { class: "tools" });
  const con = can("operator", "vm-console", id) ? createConsole(url, () => find()) : { el: h("section", { class: "console" }, h("div", { class: "screen" }, "Your role does not include the console")), setRunning() {}, stop() {} };
  const rest = restPanel(S, url), note = h("section", { class: "panel", hidden: true });
  const use = usagePanel(`${url}/metrics`, () => {
    const vm = find() ?? was, on = Boolean(vm) && vm.status !== "stopped" && reached(S), m = vm?.settings;
    return { machine: true, on, cpu: on ? vm.cpu_percent : null, coresText: `of ${plural(m?.cores ?? 0, "core")}`, memory: on ? vm.memory_used : null, total: (m?.memory_mib ?? 0) * 2 ** 20, cards: m?.networks.length ?? 0 };
  });
  const copies = h("section", { class: "panel" });
  let copiesKey = "";
  const diskMove = h("div"), why = h("ul", { class: "notes" }), better = h("ul", { class: "notes" });
  const move = movePanel(), taken = exportPanel(), part = resourcePanel(() => find()), holds = holdsPanel(() => find()), shared = folderPanel(() => find());
  const system = h("section", { class: "panel" });
  let systemKey = "";
  const hardware = h("section", { class: "panel" }), disks = h("section", { class: "panel" }), snaps = snapshotsPanel(S, id), devices = h("section", { class: "panel" }), hours = scheduledPanel(S, id);
  let last = "", links = null, linkKey = "";
  const find = () => S.vms.find((v) => v.id === id);
  const panel = (title, action) => h("header", {}, h("h2", {}, title), action);

  /** Any node of the cluster may be the one that saw it. */
  const stoppedOf = (vm) => fleet.list().map((N) => reached(N) && stoppedText(guarded(N, vm.identity))).find(Boolean);
  const stoppedNotes = (vm) => { const t = stoppedOf(vm); return t ? [h("li", { class: "plain" }, `${t}.`)] : []; };

  function draw(vm) {
    const s = vm.settings, off = vm.status === "stopped" && !vm.template, a = actions(vm);
    const main = mainAction(vm, a);
    const button = (x, kind = "") => btn([icon(x.icon), x.label], x.run, kind, { why: x.why });
    title.textContent = s.name;
    redraw(mark, [osMark(vm)]);
    mark.title = markName(insideOf(vm));
    redraw(status, [vmLabel(vm)]);
    redraw(tools, [button(main, off || vm.status === "paused" ? "primary" : ""), menuButton(() => vmMenu(find() ?? vm, false))]);
    const fix = vm.problem && cure(vm), next = changes(vm), whys = [...(vm.problem ? [h("li", { class: "bad" }, vm.problem, fix && h("div", { class: "line" }, btn(fix.label, fix.run, "", { why: fix.why })))] : []), ...failedNotes(vm, a.edit.why), ...(vm.unread ? [h("li", { class: "bad" }, h("p", {}, `${vm.unread.why}.`), h("p", {}, `${vm.unread.cure}. Until then ${off ? "it does not start" : "it goes on running"}, and nothing of it is changed or deleted. It comes back by itself once its files can be read.`), h("p", {}, h("code", {}, vm.unread.file)), h("p", {}, "What is shown here is what could be known of it."))] : []), ...(next.length ? [h("li", { class: "plain" }, h("p", {}, `${off && !vm.suspended ? "It will start with" : "From its next start"}: ${next.join(", ")}.`),
      h("div", { class: "line" }, !off && btn("Restart now…", () => ask(`Restart ${s.name}`, "Its system is asked to shut down, and it starts again with the new settings.", "Restart", a.reboot.run), "plain", { why: a.reboot?.why ?? (!a.reboot && "Resume it first") }), btn("Forget the change", () => attempt(dropNext(vm)), "plain", { why: a.edit.why })))] : []), ...unsettledNotes(vm)];
    redraw(why, [...suspendedNotes(vm), ...whys, ...stoppedNotes(vm), ...isolatedNotes(vm), ...copiesNotes(vm, links?.original != null && nameOf(links.original, S) && h("a", { href: `${S.link}/vm/${links.original}` }, nameOf(links.original, S))), ...restoredNotes(vm), ...hadNotes(vm), groupsNote(vm, S.link)]);
    note.hidden = !s.note;
    redraw(note, [panel("Note"), h("p", { class: "note" }, s.note ?? "")]);
    about.textContent = [`Machine ${id}${S.base ? ` on ${S.name}` : ""}`, ...(s.tags ?? [])].join(", ");
    redraw(hardware, [panel("Hardware", btn("Edit…", () => editVm(find() ?? vm), "plain", { why: a.edit.why })), facts([
      ["Processor", isArm(s) ? [plural(s.cores, "core"), h("small", {}, PROCESSORS[s.arch])] : [plural(s.cores, "core"), h("small", {}, vm.level?.text ?? ((s.processor ?? "node") === "node" ? "All that its node has" : ""))]], ["Memory", mib(s.memory_mib)], ["Firmware", s.firmware === "uefi" ? "UEFI" : "Legacy BIOS"], ...preparedLines(vm), ...securityLines(vm), ...confinementLines(vm),
      ["Disc in the drive", [s.iso ?? "None", " ", btn(s.iso ? "Change or eject…" : "Insert…", () => discDialog(find() ?? vm), "plain", { why: a.edit.why })]], ["Boots from", startsFrom(vm)], ["Automatic start", s.autostart ? startRule(s.autostart) : "No"],
      ...(s.networks.length ? [] : [["Network", networks(s)]]),
      ...s.networks.flatMap((c, i) => [
        [s.networks.length > 1 ? `Network card ${i + 1}` : "Network", [network(c), h("small", { class: "num" }, vm.macs[i]), c.model && c.model !== "virtio" && h("small", {}, nicName(c.model))]],
        ...cardLines(c, vm.ipv6?.[i]), ...portRows(vm, i, a.edit.why)]),
      ...guestLines(vm, links, (x) => nameOf(x, S)),
    ])]);
    const add = () => attempt((async () => { await readyStorage(S); const { form } = openDialog("Add disk", diskFields(S, 16), "Add", (f) => post(`${url}/disks`, readDisk(f))); if (isArm(s)) fitTo(form, true); })());
    const n = (i) => diskNumber(vm, i), older = !vm.numbers && !off && "Shut it down first";
    const diskBusy = (v) => (!reached(S) ? `${S.name} does not answer` : v.unread ? "Its files cannot be read" : v.suspended ? "It is suspended" : v.disk_move ? "Wait until its disk is moved" : v.migration && "It is being moved to another node");
    const small = (d) => [busName(d.bus), diskPlace(S, d), d.encrypted && "encrypted"].filter(Boolean).join(", ");
    const inside = (d, i) => d.bus === "virtio" && !isWindows(vm) && vm.serials?.[i] && `/dev/disk/by-id/virtio-${vm.serials[i]}`;
    const diskMenu = (d, i) => [
      { label: "Grow…", icon: "plus", why: diskBusy(vm) || (vm.template ? "Turn it back into a machine first" : older), run: () => growDisk(vm, d, n(i), d.bus === "virtio" && vm.serials?.[i]) },
      { label: "Move…", icon: "open", why: diskBusy(vm) || (!canMove(S) && "There is only one storage location. Add another in Storage"), run: () => attempt(moveDisk(vm, i)) },
      vm.numbers && !isArm(s) && { label: `Change to ${otherBus(vm, d).name}…`, icon: "edit", why: diskBusy(vm) || (vm.template ? "Turn it back into a machine first" : !off ? "Shut it down first" : otherBus(vm, d).bus === "sata" && n(i) > 4 && "Only disks 0 to 4 have a place as SATA"), run: () => changeBus(vm, i) },
      // Its letter depends on the order in which its system finds them; this does not.
      inside(d, i) && { label: `Copy ${inside(d, i)}`, icon: "copy", run: () => copyText(inside(d, i)) },
      vm.numbers && { label: "Detach…", icon: "stop", why: diskBusy(vm) || (vm.template && "Turn it back into a machine first") || (!off && vm.stays?.[i]), run: () => detachDisk(vm, i) },
    ].filter(Boolean);
    const looseMenu = (x) => [
      { label: `Attach to ${s.name}`, icon: "plus", why: diskBusy(vm) || (vm.template && "Turn it back into a machine first"), run: () => attachDisk(vm, x) },
      { label: "Attach to another…", icon: "open", why: diskBusy(vm) || (!takers(vm).length && "There is no other machine on this node whose disks you may change"), run: () => attachTo(vm, x) },
      { label: "Delete…", icon: "trash", danger: true, why: diskBusy(vm), run: () => deleteDetached(vm, x) },
    ];
    const given = devicePanel(S, vm);
    devices.hidden = !given;
    devices.replaceChildren(...(given ?? []));
    const loose = vm.detached ?? [];
    // What a machine brought from another platform is there to start with, and not to stay.
    const brought = vm.disks.findIndex((d) => !["virtio", "sata"].includes(d.bus));
    redraw(disks, [panel("Disks", btn("Add…", add, "plain", { why: !can("administrator", "vm-configure", id) ? beyond("administrator", "vm-configure") : vm.unread ? "Its files cannot be read" : vm.template ? "Turn it back into a machine first" : (!off && isArm(s) && "Shut it down first: machines for ARM only change this when they start") || older || vm.disks.length >= 5 && "It already has 5 disks, the most a machine can have" })),
      vm.disks.length ? h("ul", {}, vm.disks.map((d, i) => h("li", {}, h("span", { class: "grow" }, `Disk ${n(i)}`, h("small", {}, small(d))), h("span", { class: "num" }, `${d.size_gib} GiB`),
        can("administrator", "vm-configure", id) && menuButton(() => diskMenu(d, i), `Actions for disk ${n(i)}`)))) : h("p", { class: "muted" }, "No disks"),
      ...(brought >= 0 && can("administrator", "vm-configure", id) ? [h("p", { class: "muted" }, `${busName(vm.disks[brought].bus)} is the controller that it brought from another platform. VirtIO is faster. `,
        btn("Change to VirtIO…", () => changeBus(vm, brought), "plain", { why: diskBusy(vm) || (vm.template ? "Turn it back into a machine first" : !off && "Shut it down first") }))] : []),
      ...[can("administrator", "vm-configure", id) && encryptButton(vm, diskBusy(vm) || (vm.backup && "Wait until its backup ends"))].filter(Boolean),
      ...(loose.length ? [h("h3", {}, "Detached disks"), h("ul", {}, loose.map((x) => h("li", {}, h("span", { class: "grow" }, `Disk ${x.disk.number}`, h("small", {}, [small(x.disk), `since ${date(x.since)}`].join(", "))), h("span", { class: "num" }, `${x.disk.size_gib} GiB`),
        can("administrator", "vm-configure", id) && menuButton(() => looseMenu(x), `Actions for detached disk ${x.disk.number}`))))] : []), diskMove]);
  }

  function drawSystem(vm) {
    system.hidden = vm.status === "stopped";
    const key = JSON.stringify([vm.agent, vm.settings.networks.length]);
    if (system.hidden || key === systemKey) return;
    systemKey = key;
    const { rows, note } = systemLines(vm);
    redraw(system, [panel("Guest"), rows.length ? facts(rows) : "", note ? h("p", { class: "muted" }, note) : ""]);
  }

  function drawCopies(vm) {
    const mine = ownBackups(vm).filter((x) => !x.point), copied = S.backups.replicas?.[id], place = S.backups.repositories?.copy ?? S.backups.second_place, doubt = unknownBackups(vm).length, before = earlierBackups(vm).length, b = vm.backup;
    const key = JSON.stringify([b, S.backups.away?.[id], vm.status, copied, place?.location ?? place, mine.map((x) => [x.id, x.verified, x.check, x.trial?.outcome, x.copy, x.protected_until, x.kept_because]), doubt, before, vm.disks.length]);
    if (key === copiesKey) return;
    const focused = copies.contains(document.activeElement);
    copiesKey = key;
    const x = actions(vm).backup;
    redraw(copies, [panel("Backups", btn(b ? "Cancel" : "Back up now", x.run, "plain", { why: x.why })),
      ...(b ? [h("p", { class: "use" }, ...usage(progress(b), b.total ? `${bytes(b.done)} of ${bytes(b.total)}` : "Preparing"))] : []),
      mine.length ? h("ul", {}, mine.slice(0, 6).map((c) => h("li", { "data-key": c.id }, h("span", { class: "grow" }, date(c.created), h("small", {}, checked(c))), menuButton(() => backupMenu(c, S), `Actions for ${c.id}`))))
        : b || doubt ? "" : h("p", { class: "muted" }, "None yet"),
      mine.length > 6 ? h("p", {}, h("a", { href: `${S.link}/backups` }, `All ${mine.length}`)) : "",
      !copied?.there && (copied || place) ? h("p", {}, copied ? lagState(copied) : "Not copied to the other site all the time", " ", can("administrator", "vm-replicate", id) && reached(S) && btn(copied ? "Change…" : "Copy it…", () => editReplica(S, id, vm.settings.name), "plain")) : "",
      awayNote(S, id, vm),
      doubt ? h("p", { class: "muted" }, `${doubt}${mine.length ? " more" : ""} may be of an earlier machine ${id}. `, everywhere("administrator", "backups-manage") && reached(S) && btn("Say whose they are…", () => claim(vm), "plain")) : "",
      before ? h("p", { class: "muted" }, h("a", { href: `${S.link}/backups` }, `${before} of another machine ${id}`)) : ""]);
    if (focused && !copies.contains(document.activeElement)) copies.querySelector("button")?.focus();
  }

  /** It is no longer here: if it was moved, the page goes with it. */
  async function follow() {
    // What was asked before it was made does not have it.
    if (!was || !gone) {
      const now = await api(`${S.base}/vms`);
      if (now.some((v) => v.id === id)) { S.vms = now; adopt(S); return; }
    }
    const to = whereItWent(S, id, was), there = to?.node?.vms.find((v) => v.id === id);
    if (!to) { go(S.base ? S.home : "#/"); return; }
    if (there) { location.replace(there.href); return; }
    gone ||= Date.now();
    con.setRunning(false, "");
    tools.replaceChildren();
    status.replaceChildren(state("busy", `Moved to ${to.name}`));
    if (to.node && Date.now() - gone < 20000) return;
    const name = was?.settings.name ?? `Machine ${id}`, now = JSON.stringify([name, to.name, Boolean(to.node), to.how, to.page]);
    // It is asked again each second: what is pressed there stays.
    if (now === arrived) return;
    arrived = now;
    const how = to.how && h("p", {}, `${to.how.replace(/\.$/, "")}.`);
    show(h("div", { class: "missing" }, h("h1", {}, `${name} is now on ${to.name}`), how, ...(to.node ? [h("p", {}, `${to.name} does not show it yet.`)] : [
      h("p", {}, `${to.name} is not managed from here, so the machine is used from the web interface of ${to.name}.${to.page ? " Its address is supposed: the one where it receives machines, with the port of this page." : ""}`),
      h("p", { class: "muted" }, `To see it here too, somebody has to allow it in ${to.name}: in Nodes, in the menu of this node, "What it may do here…".`)]),
    h("div", { class: "line" }, !to.node && to.page && h("a", { class: "btn primary", href: to.page, target: "_blank", rel: "noopener noreferrer" }, `Open ${name} on ${to.name}`), h("a", { class: "btn", href: `${S.link}/nodes` }, "Open Nodes"))));
  }

  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("div", { class: "line" }, mark, title, status), about), tools), why, better,
      h("div", { class: "detail" }, h("div", {}, con.el, rest.el, holds.el, use.el), h("aside", {}, move.el, taken.el, note, system, hardware, part.el, shared.el, disks, devices, snaps.el, hours.el, copies))],
    stop: con.stop,
    async update() {
      let vm = find();
      if (!vm) { await follow(); return; }
      [was, gone] = [vm, 0];
      const off = vm.status === "stopped" || !reached(S);
      con.setRunning(!off, reached(S) ? "Powered off" : "Not reachable");
      use.el.hidden = !reached(S);
      if (reached(S)) use.update();
      // Off, its screen says nothing: what one wants to know then goes in its place.
      con.el.hidden = !(rest.el.hidden = vm.status !== "stopped" || !reached(S));
      if (!rest.el.hidden) rest.update(vm);
      const moved = vm.disk_move ? `${vm.disk_move.done} ${reached(S)}` : "";
      if (diskMove.dataset.key !== moved) { diskMove.dataset.key = moved; redraw(diskMove, vm.disk_move ? [diskMoveProgress(vm, can("administrator", "vm-configure", id) && reached(S))] : []); }
      // Interactive parts are redrawn only if something changed, so focus is not lost.
      // The machines there are decide the links.
      const among = `${S.vms.map((v) => v.id)} ${Boolean(vm.sharing)} ${vm.copies?.count}`;
      if (among !== linkKey) { linkKey = among; links = await api(`${url}/links`).catch(() => { linkKey = ""; return links; }); vm = find() ?? vm; }
      const key = JSON.stringify([S.encryption?.state, restoredKey(vm), vm.was_in, vm.groups_unknown, vm.had, sharedKey(vm), stoppedOf(vm), devicesKey(vm), vm.aside, vm.suspended, vm.old_keys, vm.agent?.late, vm.protected, vm.isolated, S.state, S.limit, vm.unread, vm.status, vm.settings, vm.next, vm.damaged, vm.unchecked, vm.doubtful, vm.problem, vm.macs, vm.disks, vm.numbers, vm.serials, vm.detached, vm.changes, vm.unsettled, waiting(vm), leaving(vm), returning(vm), vm.template, vm.guest, isWindows(vm), Boolean(vm.clone), Boolean(vm.export), Boolean(vm.disk_move), canMove(S), links, vm.tpm_lost, vm.confinement, vm.migration?.stage, vm.migration?.decide, vm.security_fixed]);
      if (key !== last) { last = key; draw(vm); }
      farNote(vm, better);
      drawSystem(vm);
      part.update(vm, reached(S));
      holds.update(vm, reached(S));
      shared.update(vm, reached(S));
      drawCopies(vm);
      move.update(vm);
      taken.update(vm);
      const tasks = S.tasks.filter((t) => t.vm === id && t.state !== "running").length ? S.tasks.find((t) => t.vm === id && t.state !== "running").id : 0;
      await snaps.update(vm, `${key} ${tasks}`);
      await hours.update(vm);
    },
  };
}
