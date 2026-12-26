// Rules for what may leave the machines, the same in a network of this node and in one between nodes.

import { field, h, openDialog, select } from "./lib.js";

const words = (text) => text.split(/[\s,]+/).filter(Boolean);
const LABEL = { maxlength: 32, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore", autocomplete: "off" };

/** Where it lets them go, in words. */
export const goal = (r) => (r.to === "anywhere" ? "Anywhere" : r.to === "nowhere" ? "Nowhere" : r.to.group ?? r.to.cidr ?? r.to.cidr6);
export const inWords = (r) => (r.to === "nowhere" ? `${r.from} may not begin anything` : `${r.from} may begin with ${r.to === "anywhere" ? "anybody" : goal(r)} on ${r.services.join(", ")}`);

export const COLUMNS = [
  { id: "from", label: "Who", value: (r) => r.from },
  { id: "to", label: "May go to", value: goal },
  { id: "services", label: "On", value: (r) => (r.services ?? []).join(", ") },
];
export const EMPTY = "Without these rules, machines begin whatever they want. Write one, and the machines of its group only begin what their rules say.";

/** `taken` are the names of all the other rules. `save` gets the rule and a title for the change. */
export function exitDialog({ title, label, groups, taken, old, notes = [], save }) {
  const names = groups.map((g) => [g.name, g.name]);
  const group = typeof old?.to === "object" ? old.to.group : undefined;
  const kind = !old ? "group" : typeof old.to === "string" ? old.to : group ? "group" : "cidr";
  const to = select("May go to", "kind", [["group", "A group"], ["cidr", "Some addresses"], ["anywhere", "Anywhere"], ["nowhere", "Nowhere"]], kind);
  const target = select("Group", "to", names, group ?? names[0][0]);
  const cidr = field("Addresses", "cidr", { placeholder: "192.0.2.0/24 or 2001:db8::/32", value: old?.to?.cidr ?? old?.to?.cidr6 ?? "" });
  const services = field("On", "services", { placeholder: "tcp/443, udp/53, icmp", value: (old?.services ?? []).join(", ") });
  const parts = [[target, ["group"]], [cidr, ["cidr"]], [services, ["group", "cidr", "anywhere"]]];
  const choice = to.querySelector("select");
  // What is hidden is disabled too, so that it does not block the form.
  const sync = () => parts.forEach(([el, when]) => {
    el.hidden = !when.includes(choice.value);
    el.querySelectorAll("input, select").forEach((x) => { x.disabled = el.hidden; });
  });
  choice.addEventListener("change", sync);
  sync();
  openDialog(title, [
    select("Who", "from", names, old?.from ?? names[0][0]), to, target, cidr, services,
    field("Name", "name", { ...LABEL, required: false, readonly: Boolean(old), placeholder: "Optional", value: old?.name ?? "" }),
    h("p", { class: "muted" }, "From the first rule of a group on, its machines only begin what their rules say. What is open goes on, and they answer whoever may reach them. They always get their address and find their neighbours, and they may ask this node for names. Other DNS servers need a rule with udp/53."),
    h("p", { class: "muted" }, "The rule looks at addresses and ports, not at names or programs. A version of Oxhive from before these rules does not apply them: with it, the machines begin anything again."),
    ...notes.map((n) => h("p", { class: "muted" }, n)),
  ], label, (f) => {
    const what = f.get("kind"), at = (f.get("cidr") ?? "").trim();
    const next = { name: f.get("name").trim(), from: f.get("from"), to: what === "group" ? { group: f.get("to") } : what === "cidr" ? { [at.includes(":") ? "cidr6" : "cidr"]: at } : what };
    if (what !== "nowhere") next.services = words(f.get("services").toLowerCase());
    if (!next.name) {
      const base = `${next.from}-to-${what === "group" ? f.get("to") : what === "cidr" ? "addresses" : what}`.slice(0, 28);
      next.name = base;
      for (let n = 2; taken.includes(next.name); n++) next.name = `${base}-${n}`;
    }
    return save(next, inWords(next));
  });
}
