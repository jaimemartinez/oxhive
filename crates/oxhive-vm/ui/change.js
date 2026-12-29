// Changes of a machine while it runs: its settings, its disc and its disks.

import { api, ask, attempt, btn, date, h, mib, openDialog, run, select } from "./lib.js";
import { code } from "./steps.js";
import { reached } from "./nodes.js";
import { saveSettings, withSeen } from "./together.js";
import { can } from "./users.js";
import { isWindows } from "./guest-tools.js";
import { ownBackups } from "./backups.js";
import { actions } from "./machines.js";

/** What people and the node call a disk. It does not change when another one goes. */
export const diskNumber = (vm, i) => vm.numbers?.[i] ?? i;

// ---- Settings ----

const list = (title, items) => items.length > 0 && h("div", {}, h("h3", {}, title), h("ul", { class: "plan" }, items.map((c) => h("li", {}, h("div", { class: "grow" }, c.text, c.why && h("small", {}, c.why))))));

/** At the foot of the settings: what changes at once and what waits, before saving. */
export function changePlan(vm, read) {
  const el = h("div", { class: "next", role: "status" });
  let turn = 0, timer = 0, old = false;
  const later = "What you change is used when it is shut down and started from here. Restarting from inside its system is not enough.";
  async function look(form) {
    const mine = ++turn;
    if (old || !form.checkValidity()) return;
    try {
      const { changes, cut_off } = await api(`${vm.url}/changes/check`, { method: "POST", body: withSeen(vm, read(new FormData(form)), true) });
      if (mine !== turn) return;
      const wait = changes.filter((c) => !c.now);
      el.replaceChildren(...[cut_off && h("ul", { class: "notes" }, h("li", { class: "bad" }, `This node cannot tell the cluster now: ${cut_off}. The tags that you take off stop giving access here at once. If this node fails before the cluster knows, they give it on the node that starts the machine, until this one is back.`)), list("Now", changes.filter((c) => c.now)), list("From its next start", wait), wait.length > 0 && h("p", { class: "muted" }, "It has to be shut down and started from here. Restarting from inside its system is not enough.")].filter(Boolean));
    } catch (e) {
      if (mine !== turn) return;
      // A node with an older version changes nothing while the machine runs.
      old = e.status === 404 || e.status === 405;
      el.replaceChildren(h("p", { class: old ? "" : "muted" }, old ? later : e.message));
    }
  }
  return {
    el,
    follow(form) {
      const soon = () => { clearTimeout(timer); timer = setTimeout(() => look(form), 300); };
      for (const e of ["input", "change", "click"]) form.addEventListener(e, soon);
      look(form);
    },
    async save(settings) {
      try { await saveSettings(vm, settings, { at: old ? "next-start" : "now" }); } catch (e) {
        if (!e.message.startsWith("Not changed: ")) throw e;
        // The rest is done, and this form does not know: saved again, it would add its new cards twice.
        openDialog("Not everything changed", h("p", {}, `${e.message}.`), "Close", async () => {}, { only: true });
      }
    },
  };
}

// ---- Disc ----

/** A box to go on in spite of what the node refused, once it has said why. The keyboard goes to it, because it is above the button. */
function insist(place, text, set) {
  if (place.firstChild) return;
  const box = h("input", { type: "checkbox", onchange: () => set(box.checked) });
  place.append(h("label", { class: "check" }, box, h("span", {}, text)));
  box.focus();
}

const putDisc = (vm, iso, force = false) => run(`${vm.url}/disc`, { method: "PUT", body: { iso, force } });

export const discDialog = (vm) => attempt((async () => {
  const isos = await api(`${vm.home.base}/isos`), now = vm.settings.iso;
  const names = [...new Set([...isos.map((i) => i.name ?? i), now].filter(Boolean))];
  let force = false;
  const more = h("div");
  const { form, ok } = openDialog(`Disc of ${vm.settings.name}`, [select("In the drive", "iso", [["", "No disc"], ...names.map((n) => [n, n])], now ?? ""), more], "Save", async (f) => {
    const iso = f.get("iso") || null;
    if (iso === now && !force) return;
    try { await putDisc(vm, iso, force); } catch (e) {
      // Only once it has refused: by force, what it was reading fails.
      if (/by force/.test(e.message)) insist(more, "Take it out anyway. A program that is reading it will fail; the disks are not affected.", (on) => { force = on; });
      throw e;
    }
  });
  form.addEventListener("change", () => { ok.disabled = false; });
})());

// ---- Disks ----

export function detachDisk(vm, i) {
  const n = diskNumber(vm, i), on = vm.status !== "stopped";
  let sure = false;
  const more = h("div");
  openDialog(`Detach disk ${n}`, [
    h("p", {}, `${vm.settings.name} stops seeing it, and nothing in it is deleted. It stays below, in Detached disks, to attach it again here or to another machine.`),
    on && h("p", {}, "Unmount it inside the machine first: what its system has not written yet would be lost."), more], "Detach", async () => {
    try { await run(`${vm.url}/disks/${n}/detach`, { method: "POST", body: { sure } }); } catch (e) {
      if (/is using it in|not known whether/.test(e.message)) insist(more, "Detach it anyway, and lose what is not written", (on) => { sure = on; });
      throw e;
    }
  });
}

const BUSES = { virtio: "VirtIO", sata: "SATA", pvscsi: "VMware PVSCSI" };
export const busName = (bus) => BUSES[bus] ?? bus;

/** What a disk would be instead of what it is. From VirtIO, back to the controller that its machine brought from another platform. */
export const otherBus = (vm, d) => { const bus = d.bus !== "virtio" ? "virtio" : vm.controllers?.[0] ?? "sata"; return { bus, name: busName(bus) }; };

export function changeBus(vm, i) {
  const n = diskNumber(vm, i), was = busName(vm.disks[i].bus), to = otherBus(vm, vm.disks[i]), win = isWindows(vm);
  const seen = vm.disks.some((d, k) => k !== i && d.bus === "virtio");
  const save = win && actions(vm).backup, last = win && ownBackups(vm)[0];
  const { dlg } = openDialog(`Change disk ${n} to ${to.name}`, to.bus !== "virtio" ? [
    h("p", {}, to.bus === "sata" ? "Almost any system starts from SATA without more drivers, but it is slower, and the disk is only detached with the machine off."
      : `It is the controller that the machine brought from another platform, so its system has the driver. It is slower, and the disk is only detached with the machine off.`),
    win && to.bus === "pvscsi" && h("div", {}, h("p", {}, "Windows stops loading that driver so early once it has started without it. If it starts now, run this inside as an administrator before you shut it down:"), code("reg delete HKLM\\SYSTEM\\CurrentControlSet\\Services\\pvscsi\\StartOverride /f")),
    !win && h("p", {}, "A Linux that calls its disks /dev/vda in its settings has to find them by their UUID.")]
    : [h("p", {}, "VirtIO is faster, but the system inside needs its driver from the moment it starts."),
      ...(win ? [h("div", { class: "line" }, h("p", {}, "Tried with Windows 10 and 11 and Windows Server 2016 to 2025, each just installed, and never with BitLocker: have a backup first. ", last ? `The last one is from ${date(last.created)}.` : "It has none on this node."),
        // It has to end before the disk can change.
        !vm.backup && btn("Back up now", () => { dlg.close(); save.run(); }, "plain", { why: save.why })),
        h("p", {}, "Windows stops with INACCESSIBLE_BOOT_DEVICE if it does not load the driver from its first moment. First:"),
        h("ol", { class: "steps order" }, [
          `Install the VirtIO drivers inside it (virtio-win-guest-tools), with its disk still on ${was}.`,
          "Add another disk of 1 GiB to the machine, connected as VirtIO, and start Windows with it. It has to appear in the device manager without a warning.",
          ["With that disk there, run this inside as an administrator. If Windows once started without any VirtIO disk, it stopped loading the driver so early, and this undoes it. If it cannot find the key, nothing was wrong.", code("reg delete HKLM\\SYSTEM\\CurrentControlSet\\Services\\viostor\\StartOverride /f")],
          ["Shut Windows down completely. This command does it, without the fast startup:", code("shutdown /s /t 0")],
          "Change this disk. The small one can go once Windows has started.",
        ].map((s) => h("li", {}, ...[s].flat()))),
        !seen && h("p", { class: "error" }, "This machine has no other VirtIO disk now, so Windows may not have loaded the driver yet."),
        h("p", {}, "With BitLocker, have its recovery key at hand: it may ask for it.")]
        : [h("p", {}, "Almost every Linux has it. One that calls its disks /dev/sda in its settings has to find them by their UUID.")]),
      h("p", {}, "Nothing is written in the disk. If the system does not start, change it back to ", was, ".")],
  `Change to ${to.name}`, () => run(`${vm.url}/disks/${n}/bus`, { method: "POST", body: { bus: to.bus } }), { wide: true });
}

const attach = (vm, x, to) => run(`${vm.url}/detached/${x.disk.number}/attach`, { method: "POST", body: { to } });
export const attachDisk = (vm, x) => attempt(attach(vm, x, null));

/** The machines that can get one of its disks. */
export const takers = (vm) => vm.home.vms.filter((v) => v.id !== vm.id && !v.template && can("administrator", "vm-configure", v.id));

export function attachTo(vm, x) {
  const others = takers(vm);
  openDialog(`Attach disk ${x.disk.number} to another machine`, [
    select("Machine", "to", others.map((v) => [v.id, `${v.settings.name} (${v.id})`]), others[0]?.id),
    h("p", {}, `It becomes a disk of that machine, with what it has inside, and is no longer of ${vm.settings.name}.`)], "Attach", (f) => attach(vm, x, Number(f.get("to"))));
}

export const deleteDetached = (vm, x) => ask(`Delete disk ${x.disk.number}`, `Its ${x.disk.size_gib} GiB and everything in them are deleted. This cannot be undone. To keep it, leave it detached.`, "Delete permanently",
  () => run(`${vm.url}/detached/${x.disk.number}`, { method: "DELETE" }));

/** What was asked of the system inside and it has not done, or has undone by itself. */
export function unsettledNotes(vm) {
  const u = vm.unsettled;
  if (!u || !reached(vm.home)) return [];
  const name = (of) => (/^disk\d+$/.test(of) ? `disk ${of.slice(4)}` : `network card ${vm.settings.networks.findIndex((c) => `net${c.slot ?? 0}` === of) + 1 || ""}`);
  const again = (of) => /^disk\d+$/.test(of) && btn("Try again", () => detachDisk(vm, Math.max(0, vm.numbers.indexOf(Number(of.slice(4))))), "plain");
  const less = [u.cores && `Its system uses ${u.cores} of its ${vm.settings.cores} cores. Turn on the others inside it, or restart it.`, u.memory_mib && (u.memory_mib > vm.settings.memory_mib ? `Its system has not given back all the memory yet: it has ${mib(u.memory_mib)}, and it should have ${mib(vm.settings.memory_mib)}.` : `Its system uses ${mib(u.memory_mib)} of the ${mib(vm.settings.memory_mib)} of memory that it was given. The rest may have to be turned on inside it. Restarting it from here finishes it.`)].filter(Boolean);
  return [...less.map((t) => h("li", { class: "plain" }, h("p", {}, t))), ...u.leaving.map((of) => h("li", { class: "plain" }, h("p", {}, `Its system was asked to let go of ${name(of)} and has not done it, so it is still connected. Restarting it finishes it.`), again(of) && h("div", { class: "line" }, again(of)))),
    ...u.absent.map((of) => h("li", { class: "plain" }, h("p", {}, `Its system took out ${name(of)}. It comes back when it is shut down and started from here.`)))];
}
