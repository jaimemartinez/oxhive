// What a machine gets of its node when others want the same: its importance, its guarantees and its limits.

import { btn, bytes, facts, field, h, openDialog, pct, redraw, select } from "./lib.js";
import { inFront, saveSettings } from "./together.js";
import { beyond, can, everywhere } from "./users.js";

const IMPORTANCE = { critical: "Critical", normal: "Normal", background: "Background" };
const MEANS = {
  critical: "Goes before the others: four times the processor of a normal machine for each core. It is never left without part of its memory, and if the node runs out of it, it is the last one to be stopped.",
  normal: "The same as any other machine with as many cores.",
  background: "Takes what the others leave: a quarter of the processor of a normal machine for each core. If the node runs out of memory, it is the first one to be stopped.",
};
const SHARE = { critical: 400, normal: 100, background: 25 };

/** What it costs, wherever it is chosen. The figures are in docs/RESOURCES.md. */
export const RETURNS = "If the node runs short, a machine that is not critical may be left with half of its memory, or what is guaranteed to it. Then a program that asks for much at once may wait some seconds: 3 to 4 for 2 GiB where it was measured.";

const cores = (hundredths) => `${(hundredths / 100).toLocaleString("en", { maximumFractionDigits: 1 })} ${hundredths === 100 ? "core" : "cores"}`;
const mayChange = () => everywhere("administrator", "vm-priority");

/** Of a machine or a container. */
export const connectionsField = (now) => field("Open connections of each card, at most", "connection_limit", { type: "number", min: 100, max: 4000000, required: false, value: now ?? "", placeholder: "An eighth of what the node can follow" }, undefined, "So that one does not leave the others without them.");
/** `c` is missing if nobody counts them. */
export const connectionsRow = (c) => c && ["Open connections", [`${c.limit.toLocaleString("en")} at most, for each card`,
  c.refused > 0 && h("small", { class: c.ago != null && c.ago < 600 ? "error" : undefined }, `${c.refused.toLocaleString("en")} refused since it started`)]];

/** The fields, for the dialog of its own and for the settings of the machine. */
export function resourceFields(r) {
  const now = r ?? {}, kind = select("Importance", "importance", Object.entries(IMPORTANCE), now.importance ?? "normal"), means = h("p", { class: "muted" });
  const share = field("Share of the processor", "cpu_share", { type: "number", min: 1, max: 10000, required: false, value: now.cpu_share ?? "" }, "for each core", "100 is a normal machine.");
  const sure = field("Always at least", "cpu_guaranteed", { type: "number", min: 0.01, max: 128, step: "any", required: false, value: now.cpu_guaranteed ? now.cpu_guaranteed / 100 : "", placeholder: "No guarantee" }, "cores of the node", "Whatever the others do. The work of its disks and its network comes out of them too: give more to one that reads or sends a lot. What it does not use is for the others.");
  const kept = field("Memory that is always its own", "memory_guaranteed", { type: "number", min: 1, step: 1, required: false, value: now.memory_guaranteed ?? "", placeholder: "No guarantee" }, "MiB", "While some machine has it, none starts on this node that would leave it without memory for all.");
  const limit = field("Never more than", "cpu_limit", { type: "number", min: 0.1, max: 128, step: "any", required: false, value: now.cpu_limit ? now.cpu_limit / 100 : "", placeholder: "No limit" }, "cores of the node");
  const speed = field("Its disks, never more than", "disk_limit", { type: "number", min: 1, max: 1000000, required: false, value: now.disk_limit ?? "", placeholder: "No limit" }, "MiB per second", "All its disks together.");
  const operations = field("Operations of its disks", "disk_operations", { type: "number", min: 50, max: 10000000, required: false, value: now.disk_operations ?? "", placeholder: "No limit" }, "per second", "All its disks together.");
  const net = field("Each network card, never more than", "network_limit", { type: "number", min: 1, max: 100000, required: false, value: now.network_limit ?? "", placeholder: "No limit" }, "Mbit per second", "Sending, and as many more receiving. After a pause, what fits in one second goes at once. Not on NAT nor on a bridge.");
  const open = connectionsField(now.connection_limit);
  const choice = kind.querySelector("select");
  const sync = () => { means.textContent = MEANS[choice.value]; share.querySelector("input").placeholder = SHARE[choice.value]; };
  choice.addEventListener("change", sync);
  sync();
  return [kind, means, sure, kept, limit, h("p", { class: "muted" }, "Without a limit it uses whatever is free. The work that the node does for its disks and its screen counts too."), speed, operations, net, open,
    h("details", { class: "more", open: Boolean(now.cpu_share) }, h("summary", {}, "With a number instead"), share)];
}

/** What the form says; nothing if it had no such fields. */
export function readResources(f) {
  if (!f.has("importance")) return {};
  return { resources: { importance: f.get("importance"), ...(f.get("cpu_share") && { cpu_share: Number(f.get("cpu_share")) }), ...(f.get("cpu_guaranteed") && { cpu_guaranteed: Math.round(Number(f.get("cpu_guaranteed")) * 100) }), ...(f.get("memory_guaranteed") && { memory_guaranteed: Number(f.get("memory_guaranteed")) }),
    ...(f.get("cpu_limit") && { cpu_limit: Math.round(Number(f.get("cpu_limit")) * 100) }),
    ...(f.get("disk_limit") && { disk_limit: Number(f.get("disk_limit")) }), ...(f.get("disk_operations") && { disk_operations: Number(f.get("disk_operations")) }), ...(f.get("network_limit") && { network_limit: Number(f.get("network_limit")) }),
    ...(f.get("connection_limit") && { connection_limit: Number(f.get("connection_limit")) }) } };
}

/** An earlier version on its node would refuse them. */
const known = (vm) => vm.share !== undefined;
/** For the settings of a machine: whoever may not change them does not see fields that would be refused. */
export const resourceGroup = (vm) => known(vm) && mayChange() && h("fieldset", {}, h("legend", {}, "Priority, guarantees and limits"), resourceFields(vm.settings.resources), h("p", { class: "muted" }, "These count at once, also while it runs."));

export const editResources = (vm) => openDialog(`Priority, guarantees and limits of ${vm.settings.name}`, [resourceFields(vm.settings.resources), vm.status !== "stopped" && h("p", { class: "muted" }, "They count at once: nothing has to be restarted.")], "Save",
  (f) => saveSettings(vm, { ...vm.settings, ...readResources(f) }));

/** For one that keeps its free memory. An earlier version on its node has nothing to say. */
function kept(vm) {
  const node = vm.home?.node, old = node?.memory_returns_not_in;
  if (!node?.memory_returns || !old || vm.settings.arch) return null;
  if (vm.next?.give_back) return ["Goes back to the node from its next start"];
  const give = () => saveSettings(vm, { ...inFront(vm, true), give_back: true }, { at: vm.status !== "stopped" && "next-start" });
  return ["Stays with the machine", old.length ? h("small", {}, `If it went back to the node, the machine could not move while it runs to ${old.join(", ")}, where Oxhive is older or has not said its version`)
    : can("administrator", "vm-configure", vm.id) && !vm.unread && btn("Give it back to the node…", () => openDialog(`Free memory of ${vm.settings.name}`, [h("p", {}, RETURNS), h("p", {}, vm.status === "stopped" ? "From its next start, the memory that its system has free can be used by other machines." : "From its next start, the memory that its system has free can be used by other machines. It has to be shut down and started from here. Restarting from inside its system is not enough.")], "Give it back", give), "plain")];
}

/** The panel of the page of a machine. */
export function resourcePanel(find) {
  const el = h("section", { class: "panel" });
  // What was guaranteed the last time, and until when a new one may not have been reached.
  let key = "", sure, settles = 0;
  return { el, update(vm, reached) {
    el.hidden = !known(vm);
    if (el.hidden) return;
    const r = vm.settings.resources ?? {}, on = vm.status !== "stopped" && reached, s = on ? vm.share : null, kind = r.importance ?? "normal";
    // What moves by itself is redrawn only when it can be seen.
    const waited = s?.cpu_waited ?? null, held = s?.cpu_held ?? null;
    const had = sure;
    sure = on ? r.cpu_guaranteed ?? 0 : undefined;
    if (had !== undefined && sure > had) settles = Date.now() + 60000;
    const soon = sure > 0 && Date.now() < settles;
    const now = JSON.stringify([vm.settings, vm.next, vm.home?.node?.memory_returns_not_in, vm.status === "stopped", vm.unread, soon, on, s && { ...s, memory_available: s.memory_available && s.memory_available >> 26, cpu_waited: waited === null ? null : Math.round(waited), cpu_held: held === null ? null : Math.round(held) }, reached, mayChange()]);
    if (now === key) return;
    const focused = el.contains(document.activeElement);
    key = now;
    const least = s?.cpu_least ?? null;
    // Of a running machine, the one that counts; undefined if it is not known.
    const cards = s ? s.network_limit : r.network_limit ?? null;
    const rows = [
      ["Importance", [IMPORTANCE[kind], r.cpu_share && h("small", {}, `With a share of ${r.cpu_share}, where 100 is a normal machine`)]],
      least !== null && ["Processor", [`At least ${cores(least)}`, h("small", {}, "if every machine wants all it can use")]],
      (r.cpu_guaranteed || r.memory_guaranteed) && ["Guaranteed", [h("span", {}, [r.cpu_guaranteed && cores(r.cpu_guaranteed), r.memory_guaranteed && `${bytes(r.memory_guaranteed * 1048576)} of memory`].filter(Boolean).join(" and ")),
        s?.broken?.length > 0 ? s.broken.map((m) => h("small", { class: "error" }, `Not kept now. ${m}`)) : h("small", {}, soon ? "Just changed. If the node is full, it takes about a minute to have all of it" : on ? "Kept" : "It counts while it runs")]],
      ["Limit of processor", r.cpu_limit ? cores(r.cpu_limit) : "None"],
      waited !== null && ["Waiting for the processor", [pct(waited), h("small", {}, "of the last seconds")]],
      held !== null && r.cpu_limit && ["At its limit", [pct(held), h("small", {}, "of the last seconds")]],
      (r.disk_limit || r.disk_operations) && ["Limit of its disks", [r.disk_limit && h("span", {}, `${r.disk_limit.toLocaleString("en")} MiB per second`), r.disk_operations && h(r.disk_limit ? "small" : "span", {}, `${r.disk_operations.toLocaleString("en")} operations per second`)]],
      (cards || r.network_limit) && ["Limit of each card", [cards ? `${cards.toLocaleString("en")} Mbit per second` : cards === null ? "None" : "Not known",
        cards && h("small", {}, "sending, and as many more receiving. After a pause, what fits in one second goes at once"), cards !== (r.network_limit ?? null) && h("small", {}, r.network_limit ? `${r.network_limit.toLocaleString("en")} Mbit per second is chosen, and does not count now` : "None is chosen, and that does not count now")]],
      connectionsRow(s?.connections) ?? (r.connection_limit && ["Open connections", `${r.connection_limit.toLocaleString("en")} at most, for each card`]),
      !vm.settings.give_back && kept(vm) && ["Free memory", kept(vm)],
      vm.settings.give_back && ["Free memory", ["Goes back to the node", s?.memory_available != null && h("small", {}, `Its system can still give ${bytes(s.memory_available)} to its programs`),
        s?.memory_returned > 0 && h("small", {}, `The node is short, so it was asked for ${bytes(s.memory_returned)} back. A program that asks for much at once may wait some seconds for them`), s?.memory_silent && h("small", {}, s.memory_silent)]],
      s?.memory_ceiling && ["Memory with its process", [`At most ${bytes(s.memory_ceiling)}`, h("small", {}, "Past that only this machine is ended")]],
      s?.missing.length > 0 && ["Not limited", s.missing.map((m) => h("small", {}, m))],
    ].filter(Boolean);
    redraw(el, [h("header", {}, h("h2", {}, "Priority, guarantees and limits"), btn("Change…", () => editResources(find() ?? vm), "plain", { why: !reached ? "Its node does not answer" : vm.unread ? "Its files cannot be read" : !mayChange() && beyond("administrator", "vm-priority") })),
      facts(rows)]);
    if (focused && !el.contains(document.activeElement)) el.querySelector("button")?.focus();
  } };
}
