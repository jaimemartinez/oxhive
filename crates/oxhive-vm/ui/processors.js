// The kind of processor that a machine has: what each choice loses, where it lets it go, and which node holds the others back.

import { api, h, redraw } from "./lib.js";
import { group } from "./settings.js";

const several = (list) => list.join("; ");

/** Nothing from a node with an older Oxhive, or for whoever may not see the node. */
export const readProcessors = async (N) => { try { return await api(`${N.base}/processors`); } catch { return null; } };

const loses = (l) => {
  const words = l.loses.length ? `Of what this node has, the machine goes without ${several(l.loses)}.` : "Of what this node has, the machine loses nothing that programs usually use.";
  return [words, l.protections.length > 0 && `Some node lacks these protections against faults of processors, so the machine does not have them either: ${several(l.protections)}.`,
    // An older Oxhive does not say it.
    l.unseen?.length > 0 && `A system chooses some protections by the name of the processor that it sees. With this one, which is older than some of the nodes, it does not protect its programs from each other against ${several(l.unseen)}. What keeps the machines apart is done by the node.`].filter(Boolean).join(" ");
};
const bare = (n, name) => n.unprotected.length > 0 && `The processor of ${name} does not give machines what their systems need against ${several(n.unprotected)}: update its BIOS and its microcode.`;

/** What a choice means, in lines. */
export function aboutProcessor(p, chosen) {
  if (chosen === "node") return ["The machine has all that this node has. While it runs it can only move to a node with exactly the same processor and the same QEMU, so also not out of the way of an update of QEMU."];
  const l = chosen === "shared" ? p.shared : p.levels.find((x) => x.id === chosen);
  if (!l) return [chosen === "shared" ? "This processor is not of a kind that Oxhive knows, so the machine has all that this node has." : "This node cannot give that processor: the machine would not start here."];
  const holds = chosen === "shared" ? p.nodes.filter((n) => n.holds).map((n) => `${n.name} holds the others back. ${n.holds}.`) : [];
  return [loses(l), ...holds, chosen === "shared" ? "It is chosen again each time that the machine is switched on, so it goes up or down with the nodes."
    : l.not_in.length ? `The machine cannot start on ${several(l.not_in)}, not even when high availability takes it there.` : "", bare(p.node, "this node")].filter(Boolean);
}

const WINDOWS = "Windows will find another processor at its next start. It may ask to be activated again, and if its disk is encrypted with BitLocker it may ask for the recovery key: have it at hand before.";
/** `s`: none for a new machine. `windows()` says whether that is what it has inside. */
export function processorFields(p, s, windows = () => false) {
  if (!p?.able) return null;
  const was = s ? s.processor ?? "node" : "shared";
  const all = [["shared", `The best that all the nodes have${p.shared ? `: ${p.shared.text}` : ""}`], ["node", "All that this node has"], ...p.levels.map((l) => [l.id, l.text])];
  if (!all.some(([id]) => id === was)) all.push([was, `${was}, which this node cannot give`]);
  const choice = h("select", { name: "processor" }, all.map(([v, t]) => h("option", { value: v }, t))), about = h("div", { class: "hints", role: "status" });
  choice.value = was;
  const draw = () => about.replaceChildren(...aboutProcessor(p, choice.value).map((t) => h("p", { class: "muted" }, t)), ...(s && choice.value !== was && windows() ? [h("p", {}, WINDOWS)] : []));
  choice.addEventListener("change", draw);
  draw();
  const el = group("Kind of processor", h("label", {}, h("span", {}, "It has"), h("span", { class: "control" }, choice)), about);
  el.setAttribute("data-pc", "");
  return el;
}

const INSIDE = "It is itself a virtual machine, good to try Oxhive. Machines are slower on it, and a few may crash if they move there while they run: those that matter, move them switched off.";

const part = (n) => ({
  counts: n.holds ? `It holds the others back. ${n.holds}` : "It counts, and holds nobody back",
  maker: `Its processor is of ${n.maker}, and no running machine can go between Intel and AMD, with any platform. Machines move there switched off, and high availability starts them there again`,
  unprotected: `It does not count: its processor lacks protections that the machines here have, and they do not lose them because of it. No running machine goes there until its BIOS and its microcode are updated (${several(n.unprotected)})`,
  unknown: "Not known yet: update its Oxhive, or wait until it answers. Until then no running machine goes there with the processor that the nodes share",
})[n.part];

/** Under the list of nodes: what the machines have, and because of whom. */
export function processorsPanel(N) {
  const el = h("section", { class: "panel", hidden: true });
  let read = 0;
  return { el, async update() {
    if (Date.now() - read < 60_000) return;
    read = Date.now();
    const p = await readProcessors(N);
    el.hidden = !p?.able;
    if (!p?.able) return;
    const line = (key, name, processor, qemu, text) => h("li", { "data-key": key }, h("div", { class: "line" }, h("b", {}, name), h("span", { class: "muted" }, `${processor}, QEMU ${qemu}`)), text && h("p", {}, text));
    redraw(el, [h("header", {}, h("h2", {}, "Processor of the machines")),
      h("p", {}, p.shared ? `New machines have the best that all the nodes have: ${p.shared.text}. So they can go from one to another while they run. ${loses(p.shared)}` : "This processor is not of a kind that Oxhive knows, so machines have all that it has, and only go while they run to a node just like it."),
      h("ul", { class: "notes" }, line("this", p.node.name ?? "This node", p.node.processor, p.node.qemu, [bare(p.node, "this node"), p.node.inside && INSIDE].filter(Boolean).join(" ")),
        p.nodes.map((n) => line(n.name, n.name, n.processor ?? "Its processor is not known", n.qemu ?? "not known", [`${part(n)}.`, n.part === "counts" && bare(n, n.name), n.inside && INSIDE].filter(Boolean).join(" ")))),
      h("p", { class: "muted" }, "A machine that runs keeps the processor that it started with until it is switched off and on: restarting its system from inside is not enough.")]);
  } };
}
