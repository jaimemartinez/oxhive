// The way to the node: the card that it is reached through, and how to put a second one that waits or works too.
// It is a part of the page "How it should be", because it is changed, confirmed and undone in the same way.

import { attempt, btn, h, openDialog, select, state } from "./lib.js";

const text = (v) => (v == null ? null : String(v));
const card = (c) => ({ name: String(c.name), cable: typeof c.cable === "boolean" ? c.cable : null, speed: Number(c.speed) || 0, why_not: text(c.why_not), not_lacp: text(c.not_lacp), joined: typeof c.joined === "boolean" ? c.joined : null });
const list = (l) => (Array.isArray(l) ? l : []);

/** What a node says, with the shape that is expected here. Null if it does not tell. */
export const wayOf = (w) => (w && typeof w === "object" ? { card: text(w.card), addresses: list(w.addresses).map(String), group: list(w.group).map(card), active: text(w.active), lacp: w.mode === "lacp", others: list(w.others).map(card), why_not: text(w.why_not),
  // One card that goes on speaking LACP in its group. `quiet`: the seconds without an answer when the group was made, if somebody measured it.
  one: w.one && typeof w.one === "object" ? { heard: w.one.heard !== false, quiet: Number.isFinite(w.one.quiet) ? w.one.quiet : null } : null } : null);

const speed = (c) => (c.speed ? (c.speed % 1000 ? `${c.speed} Mb/s` : `${c.speed / 1000} Gb/s`) : "");
const cable = (c) => (c.cable === null ? "off, so it is not known whether it has a cable" : c.cable ? "with a cable" : "without a cable");
const told = (c) => [c.name, cable(c), c.cable && speed(c)].filter(Boolean).join(", ");
const ends = (t) => `${t.replace(/\.$/, "")}.`;

/** What its cluster would do while the node is not reached, and what has to be accepted. */
export function apart(c, empty) {
  const g = c.cluster && typeof c.cluster === "object" ? c.cluster : null, machines = list(g?.machines).map(String), accept = text(g?.accept);
  if (!g) return { fields: null, accept: {}, refused: false };
  if (g.refused) return { fields: h("p", { class: "error" }, ends(String(g.refused))), accept: {}, refused: true };
  return { refused: false, accept: accept == null ? {} : { accept }, fields: [
    h("ul", { class: "notes" }, list(g.notes).map((n) => h("li", {}, ends(String(n))))),
    machines.length > 0 && h("p", {}, "Empty this node first: its machines go to other nodes, without stopping those that can. Afterwards, move them back if you want."),
    machines.length > 0 && h("div", { class: "line" }, btn("Empty this node first…", empty)),
    accept != null && h("label", { class: "check" }, h("input", { type: "checkbox", name: "accept", required: true }), h("span", {}, machines.length ? `Go on without emptying it. I accept that this can stop ${machines.length > 1 ? `${machines.slice(0, -1).join(", ")} and ` : ""}${machines.at(-1)}` : "I accept it, without knowing what the other nodes would do")),
  ] };
}

export const clock = (s) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
/** Tells how long the node may still be away. The time is of the server, that puts all back when it ends. */
export function counted(c) {
  const count = h("p", { class: "muted", role: "status" }), most = Number(c.wait) || 0;
  return { count, async wait(work) {
    if (!most) return work();
    const until = Date.now() + most * 1000, left = h("strong", { role: "timer" });
    const tell = () => {
      const s = Math.max(0, Math.round((until - Date.now()) / 1000));
      if (s) left.textContent = clock(s); else count.textContent = "It did not work in time, so all is being put back.";
    };
    count.replaceChildren("The node may not answer now. It is known whether the change works in ", left, " at most. If it does not, all is put back.");
    tell();
    const timer = setInterval(tell, 1000);
    try { return await work(); } finally { clearInterval(timer); count.replaceChildren(); }
  } };
}

/** The same as in src/alone.rs: with more, the server does not take the group away with protected machines here. */
const SOON = 8;
/** What stays as it is until somebody touches the switch, and what happens then: it has to be known before. */
function leaving(name, { heard, quiet }) {
  if (!heard) return [h("p", { class: "muted" }, `The switch does not speak LACP with ${name} any more, so the group can be taken away.`)];
  const took = quiet == null ? "It was not measured how long this switch makes a card wait" : `When the group was made, this node did not answer for ${quiet < 1 ? "less than a second" : `some ${quiet} s`}`;
  return [h("p", { class: "muted" }, `${name} is alone in its group, and goes on speaking LACP with the switch. It can stay so for good. To take the group away too:`), h("ul", { class: "notes" },
    h("li", {}, `${took}. ${quiet != null && quiet <= SOON ? "The next step fits in the 17 seconds that protected machines wait" : "Protected machines are ended at 17 seconds, so empty this node before the next step if it has any"}.`),
    h("li", {}, `In the switch, take the port of ${name} out of its group of LACP. The node does not answer for some 7 seconds when that is done, and half a minute more if the switch makes a port wait before it lets it speak.`),
    h("li", {}, "Then the group can be taken away from this page."))];
}

/** `repair` shows the exact change and asks for it; `back` the one that undoes it. */
export function wayPanel(w, { waits, undo, repair, back }) {
  if (!w) return null;
  const facts = [["Address", w.addresses.join(", ") || "Not known"]], line = [];
  if (w.group.length) {
    const works = (c) => (!c.cable ? ["failed", "Without a cable"] : w.lacp ? (c.joined ? ["running", "Works"] : ["failed", "The switch does not work with it"]) : c.name === w.active ? ["running", "Works"] : ["paused", "Waits"]);
    facts.push(...w.group.map((c) => [c.name, state(...works(c))]));
  } else if (w.card) facts.push(["Card", w.card]);
  const one = w.one && w.group.length === 1 ? w.group[0].name : null, free = w.others.filter((c) => !c.why_not && !(one && c.not_lacp));
  let why = null;
  if (w.one && !one) why = "The second card comes out of the group when the first one has a cable again.";
  else if (one) {
    if (free.length) line.push(btn("Use two cards…", () => choose(one, free, repair, true), "", { disabled: waits }));
    if (undo && !w.one.heard) line.push(btn("Take the group away…", () => attempt(back()), "", { disabled: waits }));
  } else if (undo) line.push(btn("Go back to one card…", () => attempt(back()), "", { disabled: waits }));
  else if (w.why_not) why = `A second card cannot be put from here: ${ends(w.why_not)}`;
  else if (!w.group.length) {
    if (free.length) line.push(btn("Use two cards…", () => choose(w.card, free, repair), "", { disabled: waits }));
    else why = w.others.length ? "None of the other cards can be used now:" : "This node has no other card. With two, it would still be reached if a card or a cable fails.";
  }
  const no = !undo && !w.why_not && !w.group.length ? w.others.filter((c) => c.why_not) : [];
  return h("section", { class: "panel" }, h("header", {}, h("h2", {}, "The way to the node")), h("dl", { class: "facts" }, facts.map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v)))),
    why && h("p", { class: "muted" }, why), one && leaving(one, w.one), no.length > 0 && h("ul", { class: "notes named" }, no.map((c) => h("li", {}, `${c.name}: ${ends(c.why_not)}`))),
    waits && line.length > 0 && h("p", { class: "muted" }, "Another change waits to be confirmed first."), line.length > 0 && h("div", { class: "line" }, line));
}

/** `only`: the card of today is in its group already, so the other one can only work at once with it. */
function choose(today, free, repair, only = false) {
  const both = free.filter((c) => !c.not_lacp), no = free.filter((c) => c.not_lacp);
  const cards = select("Second card", "with", free.map((c) => [c.name, told(c)]), free[0].name);
  const mode = select("They work", "mode", [...(only ? [] : [["backup", "One, and the other waits"]]), ...(both.length ? [["lacp", "Both at once (LACP)"]] : [])], only ? "lacp" : "backup");
  const about = h("p", { class: "muted" });
  let ok = null;
  const sync = () => {
    const lacp = mode.querySelector("select").value === "lacp", c = free.find((x) => x.name === cards.querySelector("select").value);
    about.textContent = !lacp ? "Connect it to the same network as the first one. The switch needs no settings for this."
      : c?.not_lacp ? `This card cannot work at once with ${today}: ${ends(c.not_lacp)}` : "The switch needs both ports in one group of LACP before this. If it does not answer to LACP on both, all is put back.";
    if (ok) ok.disabled = lacp && Boolean(c?.not_lacp);
  };
  for (const x of [cards, mode]) x.addEventListener("change", sync);
  sync();
  ({ ok } = openDialog("Use two cards for the way to the node", [
    h("p", {}, `Today the node is reached only through ${today}. With a second card, the node goes on answering if a card, a cable or a port of the switch fails.`),
    cards, mode, about,
    !both.length && h("ul", { class: "notes named" }, no.map((c) => h("li", {}, `${c.name} can only wait: ${ends(c.not_lacp)}`))),
    h("p", { class: "muted" }, "The address of the node does not change. Nothing is changed yet: next you see exactly what would be."),
  ], "See the change", async (f) => { const cards = { card: today, with: String(f.get("with")), mode: String(f.get("mode")) }; setTimeout(() => attempt(repair(cards))); }));
}
