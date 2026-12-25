// What a machine gets of its node when others want the same: its importance and its limits.

import { btn, bytes, field, h, openDialog, pct, run, select } from "./lib.js";
import { beyond, everywhere } from "./users.js";

const IMPORTANCE = { critical: "Critical", normal: "Normal", background: "Background" };
const MEANS = {
  critical: "Goes before the others: four times the processor of a normal machine for each core. If the node runs out of memory, it is the last one to be stopped.",
  normal: "The same as any other machine with as many cores.",
  background: "Takes what the others leave: a quarter of the processor of a normal machine for each core. If the node runs out of memory, it is the first one to be stopped.",
};
const SHARE = { critical: 400, normal: 100, background: 25 };

const cores = (hundredths) => `${(hundredths / 100).toLocaleString("en", { maximumFractionDigits: 1 })} ${hundredths === 100 ? "core" : "cores"}`;
const mayChange = () => everywhere("administrator", "vm-priority");

/** The fields, for the dialog of its own and for the settings of the machine. */
export function resourceFields(r) {
  const now = r ?? {}, kind = select("Importance", "importance", Object.entries(IMPORTANCE), now.importance ?? "normal"), means = h("p", { class: "muted" });
  const share = field("Share of the processor", "cpu_share", { type: "number", min: 1, max: 10000, required: false, value: now.cpu_share ?? "" }, "for each core, and 100 is a normal machine");
  const limit = field("Never more than", "cpu_limit", { type: "number", min: 0.1, max: 128, step: "any", required: false, value: now.cpu_limit ? now.cpu_limit / 100 : "", placeholder: "No limit" }, "cores of the node");
  const choice = kind.querySelector("select");
  const sync = () => { means.textContent = MEANS[choice.value]; share.querySelector("input").placeholder = SHARE[choice.value]; };
  choice.addEventListener("change", sync);
  sync();
  return [kind, means, limit, h("p", { class: "muted" }, "Without a limit it uses whatever is free. The work that the node does for its disks and its screen counts too."),
    h("details", { class: "more", open: Boolean(now.cpu_share) }, h("summary", {}, "With a number instead"), share)];
}

/** What the form says; nothing if it had no such fields. */
export function readResources(f) {
  if (!f.has("importance")) return {};
  return { resources: { importance: f.get("importance"), ...(f.get("cpu_share") && { cpu_share: Number(f.get("cpu_share")) }), ...(f.get("cpu_limit") && { cpu_limit: Math.round(Number(f.get("cpu_limit")) * 100) }) } };
}

/** An earlier version on its node would refuse them. */
const known = (vm) => vm.share !== undefined;
/** For the settings of a machine: whoever may not change them does not see fields that would be refused. */
export const resourceGroup = (vm) => known(vm) && mayChange() && h("fieldset", {}, h("legend", {}, "Priority and limits"), resourceFields(vm.settings.resources), h("p", { class: "muted" }, "These count at once, also while it runs."));

const edit = (vm) => openDialog(`Priority and limits of ${vm.settings.name}`, [resourceFields(vm.settings.resources), vm.status !== "stopped" && h("p", { class: "muted" }, "They count at once: nothing has to be restarted.")], "Save",
  (f) => run(vm.url, { method: "PUT", body: { ...vm.settings, ...readResources(f) } }));

/** The panel of the page of a machine. */
export function resourcePanel(find) {
  const el = h("section", { class: "panel" });
  let key = "";
  return { el, update(vm, reached) {
    el.hidden = !known(vm);
    if (el.hidden) return;
    const r = vm.settings.resources ?? {}, on = vm.status !== "stopped" && reached, s = on ? vm.share : null, kind = r.importance ?? "normal";
    // What moves by itself is redrawn only when it can be seen.
    const waited = s?.cpu_waited ?? null, held = s?.cpu_held ?? null;
    const now = JSON.stringify([vm.settings, vm.unread, on, s && { ...s, cpu_waited: waited === null ? null : Math.round(waited), cpu_held: held === null ? null : Math.round(held) }, reached, mayChange()]);
    if (now === key) return;
    const focused = el.contains(document.activeElement);
    key = now;
    const least = s?.cpu_least ?? null;
    const rows = [
      ["Importance", [IMPORTANCE[kind], r.cpu_share && h("small", {}, `With a share of ${r.cpu_share}, where 100 is a normal machine`)]],
      least !== null && ["Processor", [`At least ${cores(least)}`, h("small", {}, "if every machine wants all it can use")]],
      ["Limit of processor", r.cpu_limit ? cores(r.cpu_limit) : "None"],
      waited !== null && ["Waiting for the processor", [pct(waited), h("small", {}, "of the last seconds")]],
      held !== null && r.cpu_limit && ["At its limit", [pct(held), h("small", {}, "of the last seconds")]],
      s?.memory_ceiling && ["Memory with its process", [`At most ${bytes(s.memory_ceiling)}`, h("small", {}, "Past that only this machine is ended")]],
      s?.missing.length > 0 && ["Not limited", s.missing.map((m) => h("small", {}, m))],
    ].filter(Boolean);
    el.replaceChildren(h("header", {}, h("h2", {}, "Priority and limits"), btn("Change", () => edit(find() ?? vm), "plain", { why: !reached ? "Its node does not answer" : vm.unread ? "Its files cannot be read" : !mayChange() && beyond("administrator", "vm-priority") })),
      h("dl", {}, rows.map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v)))));
    if (focused) el.querySelector("button")?.focus();
  } };
}
