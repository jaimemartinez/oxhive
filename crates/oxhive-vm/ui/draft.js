// Narrow rules in the place of a wide one, asked about what was seen before they stop anything.

import { api, attempt, btn, date, field, h, openDialog, plural, select } from "./lib.js";
import { covered } from "./seen.js";

const words = (text) => text.split(/[\s,]+/).filter(Boolean);
const some = (l) => (l.length > 5 ? `${l.slice(0, 5).join(", ")} and ${l.length - 5} more` : l.join(", "));
const same = (a, b) => JSON.stringify([a.from, a.to, a.services]) === JSON.stringify([b.from, b.to, b.services]);

/** `rules()` are those of now, `propose` shows a change and then makes it, `named` puts the names of the machines. */
export function drafts(S, { rules, exits, groups, source, propose, named }) {
  const short = (r) => `${source(r)} to ${r.to} on ${r.services.join(", ")}`;
  const call = (t) => named(`${t.from_vm ?? t.from.ip} to ${t.to_vm ?? t.to.ip} on ${t.service}`);
  const times = (t) => `${plural(t.days, "day")}, last on ${date(t.last)}`;

  async function narrow(wide) {
    const url = `${S.base}/networks/drafts/${encodeURIComponent(wide.name)}`;
    let view = await api(url);
    const body = h("div", { class: "draft" });
    const write = async (list) => {
      view = await api(url, { method: "PUT", body: { rules: list } });
      draw();
    };
    const free = (base, list) => {
      const taken = new Set([...rules(), ...exits(), ...list].map((r) => r.name));
      for (let n = 1; ; n++) {
        const name = n === 1 ? base : `${base}-${n}`;
        if (!taken.has(name)) return name;
      }
    };
    const line = (text, small, ...tools) => h("li", {}, h("span", {}, text, " ", small && h("small", { class: "muted" }, small)), ...tools.filter(Boolean));
    const button = (label, list, about) => btn(label, () => attempt(write(list())), "plain", about ? { "aria-label": about } : {});

    /** The one that lets in just this. */
    function only(t) {
      const group = t.from_vm && groups().find((g) => g.vms.length === 1 && g.vms[0] === t.from_vm);
      return { name: free("allowed", view.draft ?? []), from: group ? { group: group.name } : { cidr: t.from_vm ? `${t.from.ip}/32` : t.from.ip }, to: view.wide.to, services: [t.service] };
    }

    function draw() {
      // What was pressed is gone afterwards: the keyboard goes on from the one that takes its place.
      const at = [...body.querySelectorAll("button")].indexOf(document.activeElement);
      const { proposal, outcome, networks } = view, draft = view.draft ?? [];
      const what = networks.map((n) => {
        const about = n.shared ? ["It is between nodes. Its rules are written in it, and are not looked at here."] : [n.fault, !n.on && "What is seen is not kept here now.", ...covered(n, (m) => named(m.vm ?? m.name ?? m.card))].filter(Boolean);
        return [h("h3", {}, `Network ${n.network}`), about.map((t) => h("p", { class: "muted" }, t))];
      });
      const why = (p) => named([`Seen: ${some(p.seen)}, on ${plural(p.days, "day")}, last on ${date(p.last)}.`, p.never.length && `Never seen, and could too: ${some(p.never)}.`, p.uncalled.length && `Never called, and could be: ${some(p.uncalled)}.`].filter(Boolean).join(" "));
      const news = proposal.rules.filter((p) => !draft.some((r) => same(r, p.rule)));
      body.replaceChildren(...[
        h("p", {}, `Now ${short(view.wide)} gets in. It goes on like that until you change it: a draft stops nothing.`),
        view.stale && h("p", { class: "error" }, "The draft was for this rule as it was before, or for other groups, and it is not used any more."),
        what,
        h("h3", {}, "Proposed"),
        proposal.none && h("p", {}, `${proposal.none}.`),
        !proposal.none && !proposal.rules.length && h("p", {}, "Nothing was seen that only this rule lets in."),
        proposal.rules.length > 0 && !news.length && h("p", {}, "All that was proposed is in the draft."),
        news.length > 0 && h("ul", { class: "steps" }, news.map((p) => line(short(p.rule), why(p), button("Add", () => [...draft, { ...p.rule, name: free(p.rule.name, draft) }], `Add ${short(p.rule)} to the draft`)))),
        news.length > 1 && button("Add them all", () => news.reduce((l, p) => [...l, { ...p.rule, name: free(p.rule.name, l) }], draft)),
        proposal.left.length > 0 && h("details", {}, h("summary", {}, `${plural(proposal.left.length + proposal.left_more, "call")} not proposed`),
          h("ul", { class: "steps" }, proposal.left.map((l) => line(call(l.call), `${l.why}. ${times(l.call)}`)))),
        h("h3", {}, "Draft"),
        draft.length ? h("ul", { class: "steps" }, draft.map((r) => line(short(r), r.name, button("Remove", () => draft.filter((x) => x !== r), `Remove ${r.name} from the draft`)))) : h("p", {}, "There is none yet."),
        btn("Write a rule…", () => written(draft), "plain"),
        draft.length > 0 && button("Throw it away", () => [], "Throw the draft away"),
        outcome && draft.length > 0 && [h("h3", {}, "What it would have stopped"),
          h("p", {}, outcome.calls ? `${outcome.stopped.length + outcome.stopped_more} of ${plural(outcome.calls, "different call")} that were seen.` : "No call was seen that these rules would decide."),
          outcome.unknown > 0 && h("p", {}, `Of ${outcome.unknown} more it is not known: they are of a machine that is gone, of a protocol that has no rules, or of a part of a block.`),
          h("ul", { class: "steps" }, outcome.stopped.map((s) => line(call(s.call), times(s.call), button("Allow", () => [...draft, only(s.call)], `Allow ${call(s.call)}`))))],
      ].flat(9).filter(Boolean));
      ok.disabled = !draft.length;
      if (at >= 0) focusOn(at);
    }

    function focusOn(at) {
      const all = [...body.querySelectorAll("button")];
      all[Math.min(at, all.length - 1)]?.focus();
    }

    function written(draft) {
      const names = groups().map((g) => [g.name, g.name]);
      openDialog("New rule in the draft", [
        select("Who", "from", [...names, ["", "Some addresses"]], names[0]?.[0] ?? ""),
        field("Addresses, if it is not a group", "cidr", { required: false, placeholder: "192.0.2.0/24" }),
        select("May reach", "to", names, view.wide.to),
        field("On", "services", { placeholder: "tcp/5432, udp/5000-5010, icmp" }),
      ], "Add", (f) => {
        const cidr = f.get("cidr").trim();
        const from = f.get("from") ? { group: f.get("from") } : { [cidr.includes(":") ? "cidr6" : "cidr"]: cidr };
        return write([...draft, { name: free(`${from.group ?? "addresses"}-to-${f.get("to")}`.slice(0, 28), draft), from, to: f.get("to"), services: words(f.get("services").toLowerCase()) }]);
      });
    }

    const { ok } = openDialog(`Narrow ${wide.name}`, body, "Change the rule…", () => {
      const n = view.outcome ? view.outcome.stopped.length + view.outcome.stopped_more : 0;
      return propose(n ? `Stop ${plural(n, "call")} that ${n === 1 ? "was" : "were"} seen, and the rest that is not in the rules` : `Put ${plural(view.draft.length, "rule")} in the place of ${wide.name}`, (i) => {
        i.rules = [...i.rules.filter((r) => r.name !== wide.name), ...view.draft];
      }, true);
    }, { wide: true });
    draw();
    focusOn(0);
  }

  async function back() {
    const all = await api(`${S.base}/networks/past`);
    if (!all.length) return openDialog("Rules of other days", h("p", {}, "The rules were not changed in the last 35 days, or are the same as they were."), "Close", () => {}, { only: true });
    const about = h("div");
    const minus = (a, b) => a.filter((x) => !b.some((y) => JSON.stringify(x) === JSON.stringify(y)));
    const show = () => {
      const p = all[Number(chosen.querySelector("select").value)];
      const lines = (title, l, f) => (l.length ? [h("h3", {}, title), h("ul", { class: "steps" }, l.map((r) => h("li", {}, f(r))))] : []);
      const leave = (x) => `${x.from} may start with ${typeof x.to === "string" ? x.to : Object.values(x.to)[0]}${x.services?.length ? ` on ${x.services.join(", ")}` : ""}`;
      about.replaceChildren(...lines("They come back", minus(p.rules, rules()), short), ...lines("They go away", minus(rules(), p.rules), short),
        ...lines("Of what leaves, they come back", minus(p.exits ?? [], exits()), leave), ...lines("Of what leaves, they go away", minus(exits(), p.exits ?? []), leave));
    };
    const chosen = select("As they were until", "at", all.map((p, i) => [String(i), date(p.until)]), "0");
    chosen.addEventListener("change", show);
    show();
    openDialog("Go back to the rules of another day", [chosen, about, h("p", { class: "muted" }, "Groups, networks and machines stay as they are now.")], "Continue", (f) => {
      const p = all[Number(f.get("at"))];
      return propose(`Go back to the rules of ${date(p.until)}`, (i) => {
        i.rules = p.rules;
        // Without any before nor now, it stays absent.
        if (i.exits || p.exits) i.exits = p.exits ?? [];
      }, true);
    }, { wide: true });
  }
  return { narrow, back };
}
