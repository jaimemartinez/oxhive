// A backup restored over its own machine, and the decision that comes after it.

import { api, ask, attempt, btn, date, h, openDialog, pct, plural, run, sleep } from "./lib.js";
import { diskNumber } from "./change.js";
import { can, everywhere, less } from "./users.js";
import { signInAgain } from "./origin.js";
import { meter } from "./widgets.js";

export function putBack(b, vm) {
  const off = vm.status === "stopped", apart = vm.disks.some((d) => vm.home.storage.some((l) => l.several && l.name === d.place?.location)), power = less("operator", "vm-power", vm.id);
  const all = h("input", { type: "radio", name: "what", value: "all", checked: true }), some = h("input", { type: "radio", name: "what", value: "some" });
  const disks = vm.disks.map((d, i) => h("label", { class: "check" }, h("input", { type: "checkbox", name: "disk", value: diskNumber(vm, i), onchange: () => { some.checked = true; } }), h("span", {}, `Disk ${diskNumber(vm, i)}, ${d.size_gib} GiB`)));
  let cut = false;
  const { ok } = openDialog(`Restore over ${vm.settings.name}`, [
    h("p", {}, `The machine goes back to ${date(b.created)}. It keeps its number, name, network, processors and memory.`),
    !off && h("p", {}, "It is running, so it is shut down first."),
    h("fieldset", {}, h("legend", { class: "sr" }, "What to restore"),
      h("label", { class: "check" }, all, h("span", {}, "All its disks")),
      vm.disks.length > 1 && h("label", { class: "check" }, some, h("span", {}, "Only these disks")), vm.disks.length > 1 && disks),
    h("label", { class: "check" }, h("input", { type: "checkbox", name: "start", disabled: apart || !!power }), h("span", {}, "Start it now, in seconds", h("small", {}, apart ? "Not with disks that are kept in several nodes: start it when the restore ends." : power ?? "It runs from the backup while its disks arrive."))),
    h("p", {}, "What it has now is not deleted: it is set aside until you say whether the restored machine is good or you go back. Until then both take up space."),
  ], off ? "Restore" : "Shut down and restore", async (f) => {
    const which = f.get("what") === "some" ? f.getAll("disk").map(Number) : [];
    if (f.get("what") === "some" && !which.length) throw new Error("Choose at least one disk");
    const stopped = async () => (await api(vm.url)).status === "stopped";
    if (!await stopped()) {
      if (power) throw new Error(power);
      await run(`${vm.url}/power/${cut ? "stop" : "shutdown"}`, { method: "POST" });
      let is = false;
      for (let i = 0; i < 120 && !(is = await stopped()); i++) await sleep(1000);
      if (!is) {
        cut = true;
        ok.textContent = "Cut its power and restore";
        throw new Error("It has not shut down in two minutes, and nothing was restored. If it does not answer, its power can be cut: what it has is set aside all the same");
      }
    }
    attempt(run(`${b.url}/put-back`, { method: "POST", body: { disks: which, start: f.get("start") !== null } }));
  });
}

/** What the page of a machine says while it is being restored, or until somebody decides. */
export function restoredNotes(vm) {
  if (vm.restoring) {
    const p = vm.restoring.total ? Math.min(99, (vm.restoring.done / vm.restoring.total) * 100) : 0;
    return [h("li", {}, h("div", { class: "line" }, h("span", { class: "grow" }, `A backup is being restored over this machine, ${pct(p)}`), meter(p),
      can("operator", "vm-backup", vm.id) && btn("Cancel", () => attempt(api(`${vm.url}/backups/cancel`, { method: "POST" })), "plain")))];
  }
  return [...arriving(vm), ...decide(vm)];
}

function arriving(vm) {
  const a = vm.arriving;
  if (!a) return [];
  const p = a.total ? Math.min(99, (a.done / a.total) * 100) : 0;
  if (a.from) return [h("li", {}, a.from.broken ? farBroken(a) : farLines(vm, a, p))];
  return [h("li", {}, h("div", { class: "line" }, h("span", { class: "grow" }, `Its disks are arriving from the backup of ${date(a.created)}, ${pct(p)}. Until they are here it cannot be backed up, copied nor moved.`), meter(p)),
    a.trouble && h("p", { class: "error" }, a.spoiled ? `They will not be whole: ${a.trouble}.` : a.full ? noRoom(a) : `They do not arrive now: ${a.trouble}. It goes on by itself when the backup can be read. Until then the machine may be paused.`))];
}

const noRoom = (a) => `They do not arrive now: ${a.trouble}. They go on by themselves when there is. If the machine writes meanwhile it is paused, and then somebody has to resume it.`;

function farLines(vm, a, p) {
  const { host, machine, needs_session: ended } = a.from, mine = everywhere("administrator");
  return [h("div", { class: "line" }, h("span", { class: "grow" }, `Its disks are arriving from ${host}, ${pct(p)}. Until they are here it cannot be backed up, copied nor moved, and what it writes needs the rest to be of use. Do not turn on ${machine} there.`), meter(p, true)),
    ended ? h("div", { class: "line" }, h("p", { class: "error grow" }, `The session with ${host} has ended. Until somebody signs in there again they do not arrive, and the machine may be paused. Nothing is lost.`),
      mine && !vm.home.base && btn("Sign in…", () => signInAgain(vm)), mine && vm.home.base && h("span", { class: "muted" }, "Sign in from the page of its own node"))
      : a.trouble && h("p", { class: "error" }, a.spoiled ? `They will not be whole: ${a.trouble}.` : a.full ? noRoom(a) : `They do not arrive now: ${a.trouble}. It goes on by itself when ${host} answers. Until then the machine may be paused.`)];
}

const farBroken = (a) => [h("p", { class: "error" }, `Its disks will not arrive: ${a.trouble ?? "they have changed there"}. What is here does not make a whole machine.`),
  h("p", {}, `While it runs, take out of it what was written here and you need: it stops as soon as it needs something that did not arrive. Then delete it, and bring ${a.from.machine} again with that one off.`)];

function decide(vm) {
  const r = vm.restored;
  if (!r) return [];
  const name = vm.settings.name, what = r.whole ? "This machine was" : `${plural(r.disks.length, "disk")} of this machine (${r.disks.join(", ")}) ${r.disks.length === 1 ? "was" : "were"}`;
  const off = vm.status === "stopped", mine = can("administrator", "vm-put-back", vm.id);
  return [h("li", {}, h("p", {}, `${what} restored on ${date(r.at)} to how it was on ${date(r.created)}. What it had before is still kept${mine ? ". Start it, check that it is well, and decide" : " until somebody who may restore over it decides"}.`),
    mine && h("div", { class: "tools" },
      btn("Keep the restored one…", () => ask(`Keep ${name} as restored`, "What it had before the restore is deleted for good.", "Keep it", () => run(`${vm.url}/restored/keep`, { method: "POST" }))),
      btn("Go back…", () => ask(`Go back to before the restore`, `${name} is again as it was before it was restored. What it did since then is lost, with the disks that were added. Its other settings stay as they are now, but firmware, Secure Boot and TPM are again those of before.`, "Go back", () => run(`${vm.url}/restored/back`, { method: "POST" })), "", { why: off ? null : "Shut the machine down first" })))];
}
export const restoredKey = (vm) => JSON.stringify([vm.restored, vm.restoring?.done, vm.arriving, vm.status === "stopped"]);
