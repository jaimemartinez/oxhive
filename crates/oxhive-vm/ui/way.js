// The way to the node: the card that it is reached through, and how to put a second one that waits or works too.
// It is a part of the page "How it should be", because it is changed, confirmed and undone in the same way.

import { attempt, btn, h, openDialog, select, state } from "./lib.js";

const text = (v) => (v == null ? null : String(v));
const card = (c) => ({ name: String(c.name), cable: typeof c.cable === "boolean" ? c.cable : null, speed: Number(c.speed) || 0, why_not: text(c.why_not), not_lacp: text(c.not_lacp), joined: typeof c.joined === "boolean" ? c.joined : null });
const list = (l) => (Array.isArray(l) ? l : []);

/** What a node says, with the shape that is expected here. Null if it does not tell. */
export const wayOf = (w) => (w && typeof w === "object" ? { card: text(w.card), addresses: list(w.addresses).map(String), group: list(w.group).map(card), active: text(w.active), lacp: w.mode === "lacp", others: list(w.others).map(card), why_not: text(w.why_not) } : null);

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

/** `repair` shows the exact change and asks for it; `back` the one that undoes it. */
export function wayPanel(w, { waits, undo, repair, back }) {
  if (!w) return null;
  const facts = [["Address", w.addresses.join(", ") || "Not known"]], line = [];
  if (w.group.length) {
    const works = (c) => (!c.cable ? ["failed", "Without a cable"] : w.lacp ? (c.joined ? ["running", "Works"] : ["failed", "The switch does not work with it"]) : c.name === w.active ? ["running", "Works"] : ["paused", "Waits"]);
    facts.push(...w.group.map((c) => [c.name, state(...works(c))]));
  } else if (w.card) facts.push(["Card", w.card]);
  const free = w.others.filter((c) => !c.why_not);
  let why = null;
  if (undo) line.push(btn("Go back to one card…", () => attempt(back()), "", { disabled: waits }));
  else if (w.why_not) why = `A second card cannot be put from here: ${ends(w.why_not)}`;
  else if (!w.group.length) {
    if (free.length) line.push(btn("Use two cards…", () => choose(w, free, repair), "", { disabled: waits }));
    else why = w.others.length ? "None of the other cards can be used now:" : "This node has no other card. With two, it would still be reached if a card or a cable fails.";
  }
  const no = !undo && !w.why_not && !w.group.length ? w.others.filter((c) => c.why_not) : [];
  return h("section", { class: "panel" }, h("header", {}, h("h2", {}, "The way to the node")), h("dl", { class: "facts" }, facts.map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v)))),
    why && h("p", { class: "muted" }, why), no.length > 0 && h("ul", { class: "notes" }, no.map((c) => h("li", {}, `${c.name}: ${ends(c.why_not)}`))),
    waits && line.length > 0 && h("p", { class: "muted" }, "Another change waits to be confirmed first."), line.length > 0 && h("div", { class: "line" }, line));
}

function choose(w, free, repair) {
  const both = free.filter((c) => !c.not_lacp), no = free.filter((c) => c.not_lacp);
  const cards = select("Second card", "with", free.map((c) => [c.name, told(c)]), free[0].name);
  const mode = select("They work", "mode", [["backup", "One, and the other waits"], ...(both.length ? [["lacp", "Both at once (LACP)"]] : [])], "backup");
  const about = h("p", { class: "muted" });
  let ok = null;
  const sync = () => {
    const lacp = mode.querySelector("select").value === "lacp", c = free.find((x) => x.name === cards.querySelector("select").value);
    about.textContent = !lacp ? "Connect it to the same network as the first one. The switch needs no settings for this."
      : c?.not_lacp ? `This card cannot work at once with ${w.card}: ${ends(c.not_lacp)}` : "The switch needs both ports in one group of LACP before this. If it does not answer to LACP on both, all is put back.";
    if (ok) ok.disabled = lacp && Boolean(c?.not_lacp);
  };
  for (const x of [cards, mode]) x.addEventListener("change", sync);
  sync();
  ({ ok } = openDialog("Use two cards for the way to the node", [
    h("p", {}, `Today the node is reached only through ${w.card}. With a second card, the node goes on answering if a card, a cable or a port of the switch fails.`),
    cards, mode, about,
    !both.length && h("ul", { class: "notes" }, no.map((c) => h("li", {}, `${c.name} can only wait: ${ends(c.not_lacp)}`))),
    h("p", { class: "muted" }, "The address of the node does not change. Nothing is changed yet: next you see exactly what would be."),
  ], "See the change", async (f) => { const cards = { card: w.card, with: String(f.get("with")), mode: String(f.get("mode")) }; setTimeout(() => attempt(repair(cards))); }));
}
