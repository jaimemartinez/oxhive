// Where machines run: the rules between them, and which move is worth it. Each piece of advice says what is
// wrong, what is gained and what it costs. Nothing moves until somebody accepts it, or chooses that it is done by itself.

import { api, ask, attempt, btn, field, h, icon, openDialog, plural, redraw, run, select, state } from "./lib.js";
import { everywhere } from "./users.js";
import { menuButton, table } from "./widgets.js";
import { fleet, reached } from "./nodes.js";
import { moveGuarded } from "./ha.js";
import { EDIT, RESTART, guide, off, onLinux } from "./steps.js";

const and = (list) => (list.length > 1 ? `${list.slice(0, -1).join(", ")} and ${list.at(-1)}` : list[0] ?? "");
const may = () => everywhere("administrator", "availability-manage");
const KIND = [["apart", "Never on the same node"], ["together", "On the same node"], ["only", "Only on some nodes"], ["never", "On any node but some"]];

/** Never fails: without the service there is simply no advice. */
export async function loadBalance(N) {
  try { N.balance = await api(`${N.base}/balance`); } catch { N.balance = null; }
}

/** Every node of a cluster says the same, so only one of them tells it. */
export function balanceSign(N) {
  const ok = (F) => F.balance?.state === "ok" && F.balance.data.ready;
  const nodes = (F) => JSON.stringify(F.balance.data.nodes.map((n) => [n.id, n.name]));
  if (!ok(N) || fleet.list().find((F) => reached(F) && ok(F) && nodes(F) === nodes(N)) !== N) return null;
  const d = N.balance.data, act = { label: "See placement", href: `${N.link}/placement` };
  const broken = d.rules.filter((r) => r.must && d.unmet[r.id]);
  if (broken.length) return { level: "warn", title: broken.length === 1 ? `The rule “${broken[0].name}” is not met` : `${broken.length} rules between machines are not met`, detail: broken.map((r) => d.unmet[r.id]).join(" "), act };
  const [first] = d.proposals;
  return first ? { level: "note", title: first.title, detail: first.wrong, act } : null;
}

/** The machine as the node that has it now knows it, if that node is managed from here. */
const found = (identity) => fleet.list().filter(reached).flatMap((N) => N.vms).find((v) => v.identity === identity && !v.migration);

function moveDialog(S, d, p, done) {
  const name = (id) => d.nodes.find((n) => n.id === id)?.name ?? `node ${id}`;
  const people = h("div", { role: "status" });
  let read = false;
  /** Who would lose each machine where it goes. Nothing is accepted before this is on the screen. */
  const losing = (async () => {
    const all = await Promise.all(p.steps.map(async (s) => {
      try {
        const { people: who = "it is not known who would lose it, because its node has another version" } = await asked(s, name(s.to));
        return who && `${s.name}: ${who}.`;
      } catch (e) { return `${s.name}: it could not be asked who would lose it. ${e.message}`; }
    }));
    const some = all.filter(Boolean);
    people.replaceChildren(...some.map((t) => h("p", {}, state("warn", t))));
    return some.length > 0;
  })();
  losing.then(() => setTimeout(() => { read = true; }, 500));
  openDialog(p.title, [
    h("p", {}, p.wrong), h("p", {}, p.gains), h("p", {}, p.costs),
    p.steps.length > 1 && h("ol", {}, p.steps.map((s) => h("li", {}, `${s.name}, from ${name(s.from)} to ${name(s.to)}`))),
    people,
    h("p", { class: "muted" }, "Both nodes are asked again before anything moves. If a move fails, that machine stays where it was, as it was."),
  ], "Move", async () => {
    if (!read && await losing) {
      read = true;
      throw new Error("Read above who would lose it, and accept it again if that is right");
    }
    const [first] = p.steps;
    if (!first.protected && !found(first.identity)) throw new Error(`${first.name} is no longer where it was. Look at the advice again`);
    // From here on it goes by itself, in sight in the activity.
    attempt((async () => { for (const s of p.steps) await (s.protected ? moveGuarded(S, s, s.to) : move(s, name(s.to))); })().finally(done));
  }, { wide: true });
}
/** What both nodes answer about moving it. Nothing is changed. */
async function asked(s, to) {
  const vm = found(s.identity);
  if (!vm) throw new Error("It is no longer where it was");
  const target = (await api(`${vm.home.base}/nodes`)).nodes.find((n) => n.name === to);
  if (!target) throw new Error(`${vm.home.name} is not paired with ${to}`);
  return { vm, target, ...await api(`${vm.url}/migrate/check`, { method: "POST", body: { node: target.fingerprint } }) };
}
async function move(s, to) {
  const { vm, target, ...can } = await asked(s, to).catch((e) => { throw new Error(`${s.name} was not moved: ${e.message}`); });
  if (can.reasons.length || !can.live) throw new Error(`${s.name} was not moved: ${can.reasons.join(". ") || "it is switched off"}`);
  // What was asked is what is done, or it does not move.
  await run(`${vm.url}/migrate`, { method: "POST", body: { node: target.fingerprint, ..."stay" in can && { disks: can.stay ? "stay" : "copy" } } });
}
/** Why the button cannot do it from here. */
function cannot(d, p) {
  if (!may()) return "It needs an administrator";
  if (d.auto.order) return "Another machine is being moved";
  const away = p.steps.find((s) => !s.protected && !found(s.identity));
  if (away) { const n = d.nodes.find((x) => x.id === away.from)?.name; return `${n} is not managed from here. Do it from the web interface of ${n}`; }
  return p.steps.every((s) => s.checked) ? undefined : "Both nodes are being asked whether it can be done. It takes a minute or two";
}

function ruleDialog(S, d, old, done) {
  const box = (name, id, text, on) => h("label", {}, h("input", { type: "checkbox", name, value: id, checked: on }), h("span", {}, text));
  // Of one that is not known now, the name that it had.
  const machines = { ...Object.fromEntries(Object.entries(old?.machines ?? {}).map(([i, name]) => [i, { name, lost: true }])), ...d.machines };
  const node = (id) => d.nodes.find((n) => n.id === id)?.name;
  const title = field("Name", "name", { maxlength: 60, value: old?.name ?? "", autocomplete: "off", placeholder: "Database copies apart" });
  const kind = select("These machines run", "kind", KIND, old?.kind ?? "apart");
  const who = h("div", { class: "choices" }, Object.entries(machines).sort((a, b) => a[1].name.localeCompare(b[1].name, "en", { numeric: true }))
    .map(([i, m]) => box("machine", i, `${m.name}${m.lost ? ", not found now" : ` on ${node(m.node) ?? "another node"}`}`, Boolean(old?.machines[i]))));
  const places = h("div", { class: "choices" }, d.nodes.map((n) => box("node", n.id, n.name, Boolean(old?.nodes.includes(n.id)))));
  const where = h("div", { class: "fields inner" }, h("p", {}, "Nodes"), places);
  const force = select("If it cannot be met", "must", [["", "Run them anyway: it is a preference"], ["1", "Leave a machine off rather than break it"]], old?.must ? "1" : "");
  const about = h("p", { class: "muted" }), out = h("div", { class: "fields inner", role: "status" });
  const read = (f) => {
    const k = f.get("kind"), rule = { id: old?.id ?? `r${Date.now().toString(36)}`, name: f.get("name").trim(), kind: k, must: f.get("must") === "1",
      machines: Object.fromEntries(f.getAll("machine").map((i) => [i, machines[i].name])), nodes: ["only", "never"].includes(k) ? f.getAll("node").map(Number) : [] };
    return [...d.rules.filter((r) => r.id !== rule.id), rule];
  };
  const { form, ok } = openDialog(old ? `Change ${old.name}` : "Add a rule", [title, kind, h("p", {}, "Machines"), who, where, force, about, h("p", { class: "muted" }, "It does not stop a person: anybody who may start or move a machine can still do it anywhere, and then the rule is shown as not met."), out], "Save", async (f) => {
    await api(`${S.base}/balance/rules`, { method: "PUT", body: { rules: read(f), version: d.version } });
    done();
  }, { wide: true });
  let turn = 0, timer;
  async function check() {
    const mine = ++turn, f = new FormData(form), k = f.get("kind"), least = k === "apart" || k === "together" ? 2 : 1;
    where.hidden = least === 2;
    // Two machines that run apart are better than one that is off.
    about.textContent = f.get("must") !== "1" ? "Protected machines start where it is met whenever there is room, and the moves that would meet it are advised."
      : k === "together" ? "Even so, if they do not fit on one node they run on two: a rule to be together never leaves a machine off." : "If a node fails and the rest cannot meet it, a protected machine stays off until they can.";
    if (f.getAll("machine").length < least || least === 1 && !f.getAll("node").length) {
      ok.disabled = true;
      out.replaceChildren(h("p", { class: "muted" }, least === 2 ? "Choose at least two machines." : "Choose at least one machine and one node."));
      return;
    }
    const rules = read(f);
    // The name may still be missing, and what matters is the rest.
    rules.at(-1).name ||= "This rule";
    let r;
    try { r = await api(`${S.base}/balance/rules/check`, { method: "POST", body: { rules } }); } catch (e) { r = { refused: e.message }; }
    if (mine !== turn) return;
    ok.disabled = Boolean(r.refused);
    const wrong = r.unmet?.[rules.at(-1).id], list = (l) => h("ul", { class: "notes named" }, l.map((x) => h("li", {}, x)));
    out.replaceChildren(...(r.refused ? [h("p", { class: "error" }, r.refused)] : [
      h("p", {}, wrong ? `${wrong} Saving it moves nothing and stops nothing.` : "It is met now."),
      wrong && r.moves.length > 0 && h("p", {}, `This would be advised: ${r.moves.join(". ")}.`),
      r.warnings.length > 0 && list(r.warnings)].filter(Boolean)));
  }
  form.addEventListener("input", () => { clearTimeout(timer); ok.disabled = true; timer = setTimeout(check, 300); });
  check();
}

const hour = (m) => `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;
const minutes = (t) => { const [a, b] = t.split(":").map(Number); return a * 60 + b; };
/** The least and the most that was expected of these moves. The least is only known if there were others like them. */
function expected(made) {
  const sum = (k) => made.reduce((n, m) => n + m[k], 0), most = sum("promised");
  if (made.some((m) => m.least === undefined)) return `at least ${lasted(most)}`;
  const [a, b] = [lasted(sum("least")), lasted(most)];
  return a === b ? a : `${a.split(" ")[1] === b.split(" ")[1] ? a.split(" ")[0] : a} to ${b}`;
}
const lasted = (s) => (s < 90 ? `${s} s` : `${Math.round(s / 60)} min`);

function wayDialog(S, d, done) {
  const a = d.auto, from = field("From, in UTC", "from", { type: "time", value: hour(a.from ?? 60) }), to = field("To, in UTC", "to", { type: "time", value: hour(a.to ?? 300) });
  const hours = h("div", { class: "fields inner" }, from, to), about = h("p", { class: "muted" });
  const guarded = h("div", { class: "fields inner" }, h("label", { class: "check" }, h("input", { type: "checkbox", name: "protected", checked: a.protected }), h("span", {}, "Also move the protected machines")),
    h("p", { class: "muted" }, "While one moves it has no protection: if its node failed then, it would stay off until that node is back."),
    field("Leave alone those that their last move stopped for more than", "pause", { type: "number", min: 0.1, max: 60, step: 0.1, value: a.pause / 1000 }, "s"),
    h("p", { class: "muted" }, "Those only move by themselves for a rule that must be met, or for another machine to start."));
  const { form } = openDialog("Who moves the machines", [
    select("A move that is advised", "way", [["", "Is made when somebody accepts it"], ["hours", "Is made by itself at certain hours"], ["always", "Is made by itself at any time"]], a.itself ? a.from === null ? "always" : "hours" : ""), hours, guarded, about,
  ], "Save", async (f) => {
    const way = f.get("way"), some = way === "hours";
    await api(`${S.base}/balance/way`, { method: "PUT", body: { itself: way !== "", from: some ? minutes(f.get("from")) : null, to: some ? minutes(f.get("to")) : null, protected: way !== "" && f.get("protected") === "on", pause: Math.round(Number(f.get("pause")) * 1000) } });
    done();
  }, { wide: true });
  const look = () => {
    const way = new FormData(form).get("way");
    hours.hidden = way !== "hours"; guarded.hidden = way === "";
    about.textContent = way === "" ? "What is under way ends. Nothing else begins until somebody accepts it."
      : "One move at a time in the whole cluster, and then ten minutes of rest, or an hour if it is for too much work. A machine that has moved stays for a day where it is. Nothing begins with a node in maintenance or without news, or while high availability is starting something. After three failures in a row it stops for a day.";
  };
  form.addEventListener("input", look);
  look();
}

const howTo = () => guide("Turn on placement", ["Do it on every node of the cluster. At first it only tells: it moves no machine by itself unless you choose it later."], [], () => [
  ["Open the configuration and add the service.", EDIT, `[[modules]]\nname = "balance"\ncommand = "oxhive-balance"\nargs = ["serve", "--cluster-dir", "/var/lib/oxhive/cluster"]\nhealth_url = "http://127.0.0.1:8098/healthz"`], RESTART]);
function start(S) {
  const c = S.cluster, lone = c?.state !== "ok";
  return off("This node cannot do it yet", "Rules say which machines go together, apart or only on some nodes. With the figures of every node, it also says which machine is worth moving when one has too much work.",
    lone ? "The first thing missing is the cluster, which is where the nodes agree on the rules." : "The cluster is there. The service is missing.", null,
    lone ? h("a", { class: "btn", href: `${S.link}/cluster` }, "Make a cluster") : onLinux(S) && everywhere("administrator") && btn("How to turn it on…", howTo));
}

export function balancePage(S) {
  const title = h("p", { class: "muted" }), notes = h("ul", { class: "notes named" }), advice = h("div"), out = h("div"), tools = h("div", { class: "tools" });
  const past = h("div"), spare = h("div");
  let d = null, read = 0, shown = "", drawn = "";
  const again = () => { read = 0; return update(); };
  const change = (path, options) => api(`${S.base}/balance${path}`, options).finally(again);
  const node = (id) => d.nodes.find((n) => n.id === id)?.name ?? `node ${id}`;
  const text = (r) => {
    const who = and(Object.entries(r.machines).map(([i, name]) => d.machines[i]?.name ?? name)), on = and(r.nodes.map(node));
    return { apart: `${who} on different nodes`, together: `${who} on the same node`, only: `${who} only on ${on}`, never: `${who} never on ${on}` }[r.kind];
  };
  const forget = (r) => ask(`Delete ${r.name}`, "The machines stay where they are. From now on they may start or be moved anywhere.", "Delete", () => change("/rules", { method: "PUT", body: { rules: d.rules.filter((x) => x.id !== r.id), version: d.version } }));
  const rules = table({
    label: "Rules", id: (r) => r.id, sort: "name",
    columns: [
      { id: "name", label: "Rule", value: (r) => r.name },
      { id: "what", label: "What it says", hide: "narrow", value: text, cell: (r) => h("div", { class: "alert-text" }, text(r)) },
      { id: "state", label: "Now", value: (r) => (d.unmet[r.id] ? 0 : 1), sig: (r) => `${d.unmet[r.id]} ${text(r)}`, cell: (r) => h("div", { class: "alert-text" }, d.unmet[r.id] ? state(r.must ? "failed" : "warn", "Not met") : state("running", "Met"),
        h("div", { class: "only-narrow" }, text(r)), d.unmet[r.id] && h("small", {}, d.unmet[r.id])) },
      { id: "must", label: "If it cannot be", hide: "medium", value: (r) => (r.kind === "together" || !r.must ? "They run anyway" : "One stays off") },
      { id: "act", label: "", value: () => 0, sig: (r) => `${may()} ${r.name}`, cell: (r) => may() && menuButton(() => [
        { label: "Change…", icon: "edit", run: () => ruleDialog(S, d, d.rules.find((x) => x.id === r.id), again) },
        { label: "Delete…", icon: "trash", danger: true, run: () => forget(r) }], `Actions of ${r.name}`) },
    ],
    empty: () => h("p", {}, "No rules: each machine may run on any node."),
  });
  const both = (v) => (v ? `${Math.round(v[0])}%` : "Not known");
  const nodes = table({
    label: "Nodes", id: (n) => n.id, sort: "name",
    columns: [
      { id: "name", label: "Node", value: (n) => n.name },
      { id: "cpu", label: "Processor, last hour", num: true, value: (n) => n.cpu?.[0] ?? -1, cell: (n) => both(n.cpu) },
      { id: "memory", label: "Memory", num: true, value: (n) => n.memory?.[0] ?? -1, cell: (n) => both(n.memory) },
      { id: "news", label: "Last news", hide: "narrow", value: (n) => n.age ?? 1e9, sig: (n) => `${n.age === null} ${n.known} ${Math.floor(n.age / 60)}`,
        cell: (n) => (n.age !== null ? `${Math.floor(n.age / 60)} min ago` : n.known ? "Too old, or not heard since this service started" : "None: the service may be off there") },
    ],
    empty: () => h("p", {}, "No nodes"),
  });
  /** Only told: nothing here switches a node off. */
  function resting() {
    const r = d.rest;
    if (!r) return h("p", { class: "none" }, "Not worked out yet: it takes a few minutes.");
    if (r.hold) return h("p", { class: "none" }, `${r.hold}.`);
    const some = r.nodes.filter((n) => !n.needed.length), rest = r.nodes.filter((n) => n.needed.length);
    const worth = (n) => (n.kwh === null ? "" : `, up to ${Math.round(n.kwh)} kWh${n.money ? ` and ${n.money[0].toFixed(2)} ${n.money[1]}` : ""}`);
    return h("div", {}, h("p", {}, `With the machines where they are today, and of the last ${plural(r.days, "day")}. The others would have held everything, also with one more gone. Nothing is switched off: it is only what could have been saved.`),
      h("ul", { class: "notes named" }, some.map((n) => h("li", {}, h("strong", {}, n.name), ` could have rested ${plural(n.times, "time")}, ${Math.round(n.hours / n.times)} hours each on average${worth(n)}.`,
        n.unknown.length > 0 && ` Nobody has asked yet whether ${and(n.unknown)} can be moved.`)),
      rest.map((n) => h("li", {}, h("strong", {}, n.name), ` is needed: ${n.needed.join("; ")}.`))),
      some.length > 0 && some.some((n) => n.kwh === null) && h("p", { class: "muted" }, "To know the energy, write in Advice what the node takes with nothing to do."),
      some.length > 0 && h("p", { class: "muted" }, "Look too at what is not looked at here: backups kept only in that node, shared folders, and what it does for another site."));
  }
  const last = (e) => e.made.at(-1);
  const moves = table({
    label: "Moves made by themselves", id: (e) => e.n, sort: "ended",
    columns: [
      { id: "ended", label: "Ended", value: (e) => -e.ended, cell: (e) => new Date(e.ended * 1000).toLocaleString("en", { dateStyle: "medium", timeStyle: "short" }) },
      { id: "title", label: "Move", value: (e) => e.title, cell: (e) => h("div", { class: "alert-text" }, e.failed ? state("failed", `${e.title}: not done`) : e.title, h("small", {}, e.failed ? `${e.failed}.` : e.wrong)) },
      { id: "took", label: "It took", hide: "narrow", value: (e) => e.made.reduce((n, m) => n + m.took, 0), cell: (e) => (last(e) ? h("div", { class: "alert-text" }, lasted(e.made.reduce((n, m) => n + m.took, 0)), h("small", {}, `${expected(e.made)} expected`)) : "") },
      { id: "stopped", label: "Stopped for", hide: "medium", value: (e) => Math.max(0, ...e.made.map((m) => m.stopped ?? 0)), cell: (e) => (last(e) ? e.made.map((m) => (m.stopped === null ? "Not known" : `${(m.stopped / 1000).toFixed(1)} s`)).join(", ") : "") },
    ],
    empty: () => h("p", {}, "None yet"),
  });
  /** What it is doing without being asked, or why it is not doing anything. */
  function itself() {
    const a = d.auto, o = a.order, s = o?.proposal.steps[o.at];
    if (o) return h("div", { class: "alert-text" }, h("p", {}, h("strong", {}, s ? `${s.name} is being moved from ${node(s.from)} to ${node(s.to)}.` : o.proposal.title)), h("p", {}, o.proposal.wrong), h("p", {}, o.proposal.gains), h("p", { class: "muted" }, o.proposal.costs));
    // What no move solves is said below, with its reasons.
    if (!a.itself || !a.title && !a.waits && d.stuck.length) return null;
    return h("p", { class: "muted" }, a.title ? `${a.title} is next. ${a.waits ? `${a.waits}.` : "It begins in a moment."}` : a.waits ? `${a.waits.replace(/\.$/, "")}.` : "There is nothing to move.");
  }
  const limit = () => openDialog("When a node has too much work", [
    field("Processor in use", "limit", { type: "number", min: 50, max: 95, value: d.limit }, "%"),
    h("p", { class: "muted" }, "A move is advised if a node has been above this for the last hour and still is, and only to a node that stays well below it. For memory it is always 90 %."),
  ], "Save", (f) => change("/settings", { method: "PUT", body: { limit: Number(f.get("limit")) } }));

  function proposals() {
    const p = d.proposals, blind = d.nodes.filter((n) => !n.cpu).map((n) => n.name);
    const why = (x, i) => (i ? "It counts on the ones above being done first" : cannot(d, x));
    // The reason is written, since on a phone nothing shows it over the button.
    const rows = p.map((x, i) => h("li", { "data-key": x.key }, h("div", { class: "grow" }, h("strong", {}, x.title), h("p", {}, x.wrong), h("p", {}, x.gains), h("p", { class: "muted" }, x.costs), why(x, i) && h("p", {}, `Not from here now: ${why(x, i)}.`)),
      h("div", { class: "line" }, may() && btn("Put away", () => attempt(change("/dismiss", { method: "POST", body: { proposal: x.key } })), "plain", { title: "It is not advised again for 30 days" }),
        btn("Move…", () => moveDialog(S, d, x, again), "", { why: why(x, i) }))));
    const none = d.hold ?? (blind.length ? `Nothing is advised for now about ${and(blind)}: it takes about an hour of figures.` : "No move is worth it now.");
    return [h("div", { class: "bar" }, h("h2", {}, "Worth moving"), d.put_away > 0 && may() && btn(`Bring back ${plural(d.put_away, "piece")} of advice`, () => attempt(change("/restore", { method: "POST" })), "plain")),
      itself(),
      rows.length ? h("ul", { class: "advice" }, rows) : h("p", { class: "none" }, none),
      ...d.stuck.map((s) => h("div", { class: "alert-text" }, h("p", {}, h("strong", {}, s.title), " No move solves it:"), h("ul", { class: "notes named" }, s.why.map((w) => h("li", {}, w)))))].filter(Boolean);
  }

  function draw(a) {
    const kind = a.state === "ok" && !a.data.ready ? "starting" : a.state;
    d = a.data;
    const head = (t) => h("div", { class: "bar" }, h("h2", {}, t));
    if (kind !== shown) {
      shown = kind; drawn = "";
      tools.replaceChildren(...(kind === "ok" && may() ? [btn("Who moves them…", () => wayDialog(S, d, again)), btn("Limit of work…", limit), btn([icon("plus"), "Add a rule…"], () => ruleDialog(S, d, null, again), "primary")] : []));
      advice.replaceChildren();
      out.replaceChildren(...(kind === "ok" ? [head("Rules"), rules.el, head("Nodes"), nodes.el, head("Nodes that were not needed"), spare, past] : [kind === "absent" ? start(S) : off(kind === "starting" ? "It has just started" : "It is not known where machines should run", kind === "starting" ? "It is reading how the nodes are." : a.message ?? "The service does not answer.", "Machines go on as they were.")]));
    }
    const lines = (d?.problems ?? []).filter((l) => kind !== "starting" || l !== "It has just started");
    if (notes.dataset.key !== lines.join("\n")) { notes.dataset.key = lines.join("\n"); redraw(notes, lines.map((l) => h("li", {}, `${l}.`))); }
    if (kind !== "ok") { title.textContent = ""; return; }
    const broken = Object.keys(d.unmet).length;
    title.textContent = `${d.rules.length ? broken ? `${broken} of ${plural(d.rules.length, "rule")} not met` : `${plural(d.rules.length, "rule")}, all met` : "No rules"}. ${!d.auto.itself ? "Nothing moves by itself" : d.auto.from === null ? "Machines move by themselves" : `Machines move by themselves from ${hour(d.auto.from)} to ${hour(d.auto.to)} UTC`}`;
    const key = JSON.stringify([d.proposals, d.stuck, d.hold, d.put_away, d.nodes.map((n) => !n.cpu), d.auto.itself, d.auto.title, d.auto.waits, d.auto.order, d.proposals.map((p) => cannot(d, p))]);
    if (key !== drawn && !advice.contains(document.activeElement)) { drawn = key; redraw(advice, proposals()); }
    rules.set(d.rules);
    nodes.set(d.nodes);
    const idle = JSON.stringify(d.rest ?? null);
    if (spare.dataset.key !== idle) { spare.dataset.key = idle; redraw(spare, [resting()]); }
    const show = d.auto.itself || d.auto.log.length > 0;
    if (show !== past.hasChildNodes()) past.replaceChildren(...(show ? [head("Moves made by themselves"), moves.el] : []));
    moves.set(d.auto.log);
  }
  async function update() {
    if (Date.now() - read < 5000) return;
    read = Date.now();
    try { draw(S.balance = await api(`${S.base}/balance`)); } catch (e) { if (!d) notes.replaceChildren(h("li", {}, e.message)); }
  }
  return { el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Placement"), title), tools), notes, advice, out], update };
}
