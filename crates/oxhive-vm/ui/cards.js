// Physical cards of the node, and groups of them that work as one.

import { attempt, btn, bytes, field, h, openDialog, plural, select, state } from "./lib.js";
import { menuButton, table } from "./widgets.js";
import { lessHere } from "./users.js";

const speed = (m) => (m >= 1000 ? `${m / 1000} Gb/s` : `${m} Mb/s`);
const LINK = "oxn-";

/** Why it cannot be in a group, if it cannot. The networks on it can go along. */
const takenIn = (N, i) => {
  const ours = new Set([...N.intent.networks, ...(N.before ?? [])].map((n) => n.name));
  if (i.needed) return "the node needs it";
  if (i.keeper) return `kept by ${i.keeper}`;
  const others = i.users.filter((u) => !ours.has(u));
  if (others.length) return `used by ${others.map((u) => (u.startsWith(LINK) ? `the group ${u.slice(LINK.length)}` : u)).join(", ")}`;
  return i.whole ? "" : "not allowed for networks";
};

/** Networks that are on any of `from` go to `to`. */
function moveIn(node, intent, from, to) {
  for (const n of intent.networks) {
    const on = n.kind.vlan?.interfaces;
    if (on && from.includes(on[node])) on[node] = to;
  }
}

/** The form of a group. `N` has what the node said of its networks, `chosen` are the cards that are already picked, and `done` gets a title and what has to be changed. */
export function groupForm(N, old, { chosen = [], done }) {
  const cards = N.interfaces.filter((i) => !i.group);
  const lost = (old?.cards ?? []).filter((c) => !cards.some((i) => i.name === c)).map((name) => ({ name, missing: true }));
  const names = new Set((N.intent.bonds ?? []).map((b) => b.name));
  let name = "main";
  for (let n = 2; names.has(name); n++) name = `main-${n}`;
  const can = (i) => old?.cards.includes(i.name) || !takenIn(N, i);
  const about = (i) => (i.missing ? "not on this node" : [i.facts.speed && speed(i.facts.speed), !i.carrier && "no link", i.facts.mac].filter(Boolean).join(", "));
  const box = (i) => {
    const mine = old?.cards.includes(i.name), why = !mine && takenIn(N, i);
    return h("label", {}, h("input", { type: "checkbox", name: "card", value: i.name, checked: mine || (!why && chosen.includes(i.name)), disabled: Boolean(why) }), h("span", {}, i.name, h("small", {}, why ? `Cannot be chosen: ${why}` : about(i))));
  };
  const mode = select("They work", "mode", [["backup", "One, and the others wait for it to fail"], ["lacp", "All at once (LACP)"]], old?.mode ?? "backup");
  const preferred = select("Preferred card", "preferred", [["", "Any"], ...[...cards.filter(can), ...lost].map((i) => [i.name, i.name])], old?.preferred ?? "");
  const note = h("p", { class: "muted" }, "The switch has to have those ports as one LACP group. Until then, only one card works.");
  const sync = () => { const lacp = mode.querySelector("select").value === "lacp"; preferred.hidden = lacp; note.hidden = !lacp; };
  mode.addEventListener("change", sync);
  sync();
  openDialog(old ? `Group ${old.name}` : "Group cards", [
    h("p", { class: "muted" }, "If a cable, a card or a switch fails, the networks go on through the others."),
    field("Name", "name", { maxlength: 11, pattern: "[a-z][a-z0-9\\-]*", title: "Lowercase letters, digits or hyphen, starting with a letter", autocomplete: "off", value: old?.name ?? name, readonly: Boolean(old) }),
    h("div", { class: "choices", role: "group", "aria-label": "Cards" }, [...cards.filter(can), ...lost, ...cards.filter((i) => !can(i))].map(box)), mode, preferred, note,
  ], "Continue", (f) => {
    const list = f.getAll("card");
    if (!list.length || (!old && list.length < 2)) throw new Error(old ? "Choose at least one card" : "Choose at least two cards");
    const next = { ...(old ?? { node: N.node }), name: f.get("name"), cards: list, mode: f.get("mode") };
    delete next.preferred;
    if (next.mode === "backup" && f.get("preferred")) {
      next.preferred = f.get("preferred");
      if (!list.includes(next.preferred)) throw new Error("The preferred card has to be one of the group");
    }
    return done(old ? `Change the group ${old.name}` : `Group ${list.join(" and ")}`, (i) => {
      const bonds = i.bonds ?? [];
      i.bonds = old ? bonds.map((b) => (b.name === old.name && b.node === old.node ? next : b)) : [...bonds, next];
      moveIn(N.node, i, list, LINK + next.name);
    });
  }, { wide: true });
}

/** `now` returns the last answer of the module; `propose` shows what a change does before making it. */
export function physicalCards({ now, propose, admin }) {
  const past = new Map();

  /** From what it had carried the last time. */
  function rate(i) {
    const t = Date.now(), p = past.get(i.name), { received, sent } = i.facts;
    if (p?.of === i) return p.text;
    let text = "";
    const s = p && (t - p.t) / 1000;
    if (s > 0 && received >= p.received && sent >= p.sent) text = `${bytes((received - p.received) / s)}/s in, ${bytes((sent - p.sent) / s)}/s out`;
    past.set(i.name, { of: i, t, received, sent, text });
    return text;
  }
  const status = (i) => {
    if (i.problems.length) return ["failed", "Needs attention"];
    if (!i.up) return ["stopped", "Off"];
    if (!i.carrier) return i.users.length || i.needed ? ["warn", "No link"] : ["stopped", "No link"];
    return i.facts.member && !i.facts.member.working ? ["paused", "Waiting"] : ["running", "Working"];
  };
  const usedBy = (i) => {
    const group = i.users.find((u) => u.startsWith(LINK));
    const list = [i.needed && "the node", group ? `group ${group.slice(LINK.length)}` : i.users.join(", ")].filter(Boolean);
    return list.join(", ") || "Free";
  };
  const taken = (i) => takenIn(now(), i), move = (intent, from, to) => moveIn(now().node, intent, from, to), dialog = (old) => groupForm(now(), old, { done: propose });
  const bondOf = (i) => now().intent.bonds?.find((b) => b.node === now().node && b.name === i.group);
  const remove = (b) => {
    const to = b.preferred ?? b.cards.find((c) => now().interfaces.some((i) => i.name === c && i.carrier)) ?? b.cards[0];
    return propose(`Undo the group ${b.name}`, (i) => {
      i.bonds = i.bonds.filter((x) => x.name !== b.name || x.node !== b.node);
      move(i, [LINK + b.name], to);
    }, true);
  };
  const lacks = lessHere("administrator", "networks-manage");
  const menu = (i) => (i.group && bondOf(i) ? [
    { label: "Edit…", icon: "edit", why: lacks, run: () => dialog(bondOf(i)) },
    { label: "Undo the group…", icon: "trash", danger: true, why: lacks, run: () => attempt(remove(bondOf(i))) },
  ] : []);

  const list = table({
    label: "Physical cards", id: (i) => i.name, sort: "name", menu,
    columns: [
      { id: "name", label: "Card", value: (i) => i.group ?? i.name, sig: (i) => JSON.stringify([i.group, i.facts.mac, i.facts.driver, bondOf(i)]),
        cell: (i) => [i.group ?? i.name, h("small", {}, i.group ? `Group of ${plural(bondOf(i)?.cards.length ?? 0, "card")}, ${bondOf(i)?.mode === "lacp" ? "all at once" : "one at a time"}` : [i.facts.driver, i.facts.mac].filter(Boolean).join(", "))] },
      { id: "state", label: "State", value: (i) => status(i)[1], sig: (i) => JSON.stringify([status(i), i.problems]), cell: (i) => [state(...status(i)), ...i.problems.map((p) => h("small", {}, p))] },
      { id: "speed", label: "Speed", num: true, hide: "narrow", value: (i) => (i.carrier && i.facts.speed) || 0, cell: (i) => (i.carrier && i.facts.speed ? speed(i.facts.speed) : "") },
      { id: "users", label: "Used by", value: usedBy, sig: (i) => JSON.stringify([usedBy(i), i.keeper]), cell: (i) => [usedBy(i), i.keeper && h("small", {}, `Kept by ${i.keeper}`)] },
      { id: "traffic", label: "Traffic", hide: "medium", value: rate },
      { id: "errors", label: "Errors", num: true, hide: "narrow", value: (i) => i.facts.errors, sig: (i) => JSON.stringify([i.facts.errors, i.facts.recent?.errors]),
        cell: (i) => h("span", { title: i.facts.recent ? `${i.facts.recent.errors} lately, ${i.facts.errors} since the card was found` : "" }, i.facts.errors.toLocaleString("en")) },
      { id: "more", label: "", value: (i) => i.group ?? "", cell: (i) => (i.group ? menuButton(() => menu(now().interfaces.find((x) => x.name === i.name) ?? i), `Actions for the group ${i.group}`) : "") },
    ],
    empty: () => h("p", {}, "This node has no network cards that can be seen"),
  });
  const tool = h("span");
  let why = null;
  return {
    el: list.el,
    tool,
    update() {
      const all = now().interfaces, free = all.filter((i) => !i.group && !taken(i)).length;
      const text = free > 1 ? "" : `It needs two cards that nothing else uses, and this node has ${free || "none"}`;
      if (admin && text !== why) { why = text; tool.replaceChildren(btn("Group cards…", () => dialog(), "", { why: text || undefined })); }
      list.set(all);
    },
  };
}
