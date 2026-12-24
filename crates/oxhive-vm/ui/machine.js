// The page of a machine: its screen, its hardware, its snapshots and its backups.

import { api, ask, attempt, btn, bytes, date, field, h, icon, mib, missing, openDialog, pct, plural, run, state } from "./lib.js";
import { menuButton, meter } from "./widgets.js";
import { usagePanel } from "./usage.js";
import { createConsole } from "./console.js";
import { beyond, can } from "./users.js";
import { movePanel } from "./migrate.js";
import { reached, whereItWent } from "./nodes.js";
import { cardLines } from "./networks.js";
import { systemLines } from "./guest.js";
import { guestLines } from "./templates.js";
import { canMove, diskMoveProgress, diskPlace, moveDisk, readyStorage } from "./storage.js";
import { securityLines, snapshotNote } from "./security.js";
import { backupMenu, checked, progress } from "./backups.js";
import { NAME, diskFields, editVm, post, readDisk } from "./settings.js";
import { actions, go, leaving, mainAction, nameOf, network, networks, returning, startRule, vmLabel, vmMenu, waiting } from "./machines.js";

const usage = (percent, text) => [h("span", {}, text), meter(percent)];

/** `show` puts something else in its place. */
export function vmPage(S, id, show) {
  const url = `${S.base}/vms/${id}`;
  let was = null, gone = 0;
  const title = h("h1"), status = h("span"), tools = h("div", { class: "tools" });
  const con = can("operator") ? createConsole(url) : { el: h("section", { class: "console" }, h("div", { class: "screen" }, "Your role does not include the console")), setRunning() {}, stop() {} };
  const use = usagePanel(`${url}/metrics`, () => {
    const vm = find() ?? was, on = Boolean(vm) && vm.status !== "stopped" && reached(S), m = vm?.settings;
    return { machine: true, on, cpu: on ? vm.cpu_percent : null, coresText: `of ${plural(m?.cores ?? 0, "core")}`, memory: on ? vm.memory_used : null, total: (m?.memory_mib ?? 0) * 2 ** 20, cards: m?.networks.length ?? 0 };
  });
  const copies = h("section", { class: "panel" });
  let copiesKey = "";
  const diskMove = h("div"), why = h("ul", { class: "notes" });
  const move = movePanel();
  const system = h("section", { class: "panel" });
  let systemKey = "";
  const hardware = h("section", { class: "panel" }), disks = h("section", { class: "panel" }), snaps = h("section", { class: "panel" });
  let last = "", snapKey = "", list = [], links = null, linkKey = "";
  const find = () => S.vms.find((v) => v.id === id);
  const panel = (title, action) => h("header", {}, h("h2", {}, title), action);
  const lines = (pairs) => h("dl", {}, pairs.map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v))));

  function draw(vm) {
    const s = vm.settings, off = vm.status === "stopped" && !vm.template, a = actions(vm);
    const main = mainAction(vm, a);
    const button = (x, kind = "") => btn([icon(x.icon), x.label], x.run, kind, { why: x.why });
    title.textContent = s.name;
    status.replaceChildren(vmLabel(vm));
    tools.replaceChildren(button(main, off || vm.status === "paused" ? "primary" : ""), menuButton(() => vmMenu(find() ?? vm, false)));
    hardware.replaceChildren(panel("Hardware", btn("Edit", () => editVm(vm), "plain", { why: a.edit.why })), lines([
      ["Processor", plural(s.cores, "core")], ["Memory", mib(s.memory_mib)], ["Firmware", s.firmware === "uefi" ? "UEFI" : "Legacy BIOS"], ...securityLines(vm),
      ["ISO image", s.iso ?? "None"], ["Boots from", s.boot === "disk" ? "Disk" : "ISO image"], ["Automatic start", s.autostart ? startRule(s.autostart) : "No"],
      ...(s.networks.length ? [] : [["Network", networks(s)]]),
      ...s.networks.flatMap((c, i) => [
        [s.networks.length > 1 ? `Network card ${i + 1}` : "Network", [network(c), h("small", { class: "num" }, vm.macs[i])]],
        ...cardLines(c), ...(c.forwards ?? []).map((f) => [`Port ${f.host}`, `to ${f.guest} in the machine`])]),
      ...guestLines(vm, links, (x) => nameOf(x, S)),
    ]));
    const add = () => attempt((async () => { await readyStorage(S); openDialog("Add disk", diskFields(16, S), "Add", (f) => post(`${url}/disks`, readDisk(f))); })());
    const grow = (d, i) => openDialog(`Grow disk ${i}`, [h("p", {}, "Afterwards, grow the partition from inside the machine."),
      field("New size", "size", { type: "number", min: d.size_gib + 1, max: 16384, value: d.size_gib + 10 }, "GiB")], "Grow",
    (f) => post(`${url}/disks/${i}/resize`, { size_gib: Number(f.get("size")) }));
    const diskBusy = (v) => (!reached(S) ? `${S.name} does not answer` : v.disk_move ? "Wait until its disk is moved" : v.migration && "It is being moved to another node");
    const small = (d) => [d.bus === "sata" ? "SATA" : "VirtIO", diskPlace(S, d)].filter(Boolean).join(", ");
    const diskMenu = (d, i) => [
      { label: "Grow…", icon: "plus", why: diskBusy(vm) || (vm.template ? "Turn it back into a machine first" : !off && "Shut it down first"), run: () => grow(d, i) },
      { label: "Move…", icon: "open", why: diskBusy(vm) || (!canMove(S) && "There is only one storage location. Add another in Storage"), run: () => attempt(moveDisk(vm, i)) },
    ];
    disks.replaceChildren(panel("Disks", btn("Add", add, "plain", { why: !can("administrator") ? beyond("administrator") : vm.template ? "Turn it back into a machine first" : !off ? "Shut it down first" : vm.disks.length >= 5 && "It already has 5 disks, the most a machine can have" })),
      vm.disks.length ? h("ul", {}, vm.disks.map((d, i) => h("li", {}, h("span", { class: "grow" }, `Disk ${i}`, h("small", {}, small(d))), h("span", { class: "num" }, `${d.size_gib} GiB`),
        can("administrator") && menuButton(() => diskMenu(d, i), `Actions for disk ${i}`)))) : h("p", { class: "muted" }, "No disks"), diskMove);
  }

  function drawSystem(vm) {
    system.hidden = vm.status === "stopped";
    const key = JSON.stringify([vm.agent, vm.settings.networks.length]);
    if (system.hidden || key === systemKey) return;
    systemKey = key;
    const { rows, note } = systemLines(vm);
    system.replaceChildren(panel("Guest"), rows.length ? lines(rows) : "", note ? h("p", { class: "muted" }, note) : "");
  }

  function drawCopies(vm) {
    const mine = S.backups.items.filter((b) => b.vm === id), b = vm.backup;
    const key = JSON.stringify([b, mine.map((x) => [x.id, x.verified, x.trial?.outcome, x.copy]), vm.disks.length]);
    if (key === copiesKey) return;
    const focused = copies.contains(document.activeElement);
    copiesKey = key;
    const x = actions(vm).backup;
    copies.replaceChildren(panel("Backups", btn(b ? "Cancel" : "Back up now", x.run, "plain", { why: x.why })),
      ...(b ? [h("p", { class: "use" }, ...usage(progress(b), b.total ? `${bytes(b.done)} of ${bytes(b.total)}` : "Preparing"))] : []),
      mine.length ? h("ul", {}, mine.slice(0, 6).map((c) => h("li", {}, h("span", { class: "grow" }, date(c.created), h("small", {}, checked(c))), menuButton(() => backupMenu(c), `Actions for ${c.id}`))))
        : b ? "" : h("p", { class: "muted" }, "None yet"),
      mine.length > 6 ? h("p", {}, h("a", { href: `${S.link}/backups` }, `All ${mine.length}`)) : "");
    if (focused) copies.querySelector("button")?.focus();
  }

  function drawSnaps(vm) {
    const off = vm.status === "stopped" && !vm.template, no = !reached(S) ? `${S.name} does not answer` : !can("operator") && beyond("operator");
    const add = () => openDialog("Take snapshot", field("Name", "name", { maxlength: 40, ...NAME, placeholder: "before-upgrade", autocomplete: "off" }), "Take", (f) => post(`${url}/snapshots`, { name: f.get("name") }));
    const items = (x) => {
      const one = `${url}/snapshots/${encodeURIComponent(x.name)}`;
      return [
        { label: "Restore…", icon: "reset", why: no || (vm.template ? "Turn it back into a machine first" : !off && "Shut it down first"), run: () => ask(`Restore ${x.name}`, `The disks return to that point and everything written since then is lost.${snapshotNote(vm)}`, "Restore", () => post(`${one}/rollback`)) },
        { label: "Delete…", icon: "trash", danger: true, why: no || (vm.template && "Turn it back into a machine first"), run: () => ask(`Delete ${x.name}`, "Only the snapshot is deleted: the current disks do not change.", "Delete", () => run(one, { method: "DELETE" })) },
      ];
    };
    snaps.replaceChildren(panel("Snapshots", btn("Take", add, "plain", { why: no || (vm.template ? "Turn it back into a machine first" : !vm.disks.length && "It has no disks") })),
      list.length ? h("ul", {}, list.map((x) => h("li", {}, h("span", { class: "grow" }, x.name, h("small", {}, date(x.created))), menuButton(() => items(x), `Actions for ${x.name}`))))
        : h("p", { class: "muted" }, "None yet"));
  }

  /** It is no longer here: if it was moved, the page goes with it. */
  function follow() {
    const to = whereItWent(S, id, was), there = to?.node?.vms.find((v) => v.id === id);
    if (!to) { go(S.base ? S.home : "#/"); return; }
    if (there) { location.replace(there.href); return; }
    gone ||= Date.now();
    con.setRunning(false, "");
    tools.replaceChildren();
    status.replaceChildren(state("busy", `Moved to ${to.name}`));
    if (to.node && Date.now() - gone < 20000) return;
    show(missing(`${was?.settings.name ?? `Machine ${id}`} is now on ${to.name}`, to.node ? `${to.name} does not show it yet.` : `${to.name} is not managed from here: use its own web interface, or let this node manage it there, in Paired nodes.`));
  }

  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("div", { class: "line" }, title, status), h("p", { class: "muted" }, `Machine ${id}${S.base ? ` on ${S.name}` : ""}`)), tools), why,
      h("div", { class: "detail" }, h("div", {}, con.el, use.el), h("aside", {}, move.el, system, hardware, disks, snaps, copies))],
    stop: con.stop,
    async update() {
      const vm = find();
      if (!vm) { follow(); return; }
      [was, gone] = [vm, 0];
      const off = vm.status === "stopped" || !reached(S);
      con.setRunning(!off, reached(S) ? "Powered off" : "Not reachable");
      use.el.hidden = !reached(S);
      if (reached(S)) use.update();
      if (why.textContent !== (vm.problem ?? "")) why.replaceChildren(...(vm.problem ? [h("li", {}, vm.problem)] : []));
      const moved = vm.disk_move ? `${vm.disk_move.done} ${reached(S)}` : "";
      if (diskMove.dataset.key !== moved) { diskMove.dataset.key = moved; diskMove.replaceChildren(...(vm.disk_move ? [diskMoveProgress(vm, can("administrator") && reached(S))] : [])); }
      // Interactive parts are redrawn only if something changed, so focus is not lost.
      // The machines there are decide the links.
      const among = `${S.vms.map((v) => v.id)}`;
      if (among !== linkKey) { linkKey = among; links = await api(`${url}/links`).catch(() => { linkKey = ""; return links; }); }
      const key = JSON.stringify([S.state, S.limit, vm.status, vm.settings, vm.macs, vm.disks, waiting(vm), leaving(vm), returning(vm), vm.template, vm.guest, Boolean(vm.clone), Boolean(vm.disk_move), canMove(S), links, vm.tpm_lost, vm.migration?.stage, vm.migration?.decide, vm.security_fixed]);
      if (key !== last) { last = key; draw(vm); }
      drawSystem(vm);
      drawCopies(vm);
      move.update(vm);
      const tasks = S.tasks.filter((t) => t.vm === id && t.state !== "running").length ? S.tasks.find((t) => t.vm === id && t.state !== "running").id : 0;
      const now = `${key} ${tasks}`;
      if (now === snapKey) return;
      snapKey = now;
      list = vm.disks.length ? await api(`${url}/snapshots`).catch(() => { snapKey = ""; return list; }) : [];
      drawSnaps(vm);
    },
  };
}
