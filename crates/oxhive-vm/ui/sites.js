// Going on in this site with the machines of another: the plans, their rehearsal, and what each
// run did. Everything here is about machines that may still be running somewhere else, so each
// button says what happens there too.

import { api, ask, attempt, btn, date, duration, field, h, openDialog, plural, redraw, run, select, state } from "./lib.js";
import { unlessChanged } from "./together.js";
import { addSender } from "./far.js";
import { networkNames } from "./networks.js";
import { menuButton } from "./widgets.js";

const post = (path, body) => run(path, { method: "POST", body });
const WAYS = { rehearse: "Rehearsal", move: "Move without loss", take: "Takeover" };
const STATES = { waiting: ["", "Waiting"], asked: ["busy", "Shutting down there"], handed: ["busy", "Handed over"], returned: ["", "Goes on there"], starting: ["busy", "Starting"], ready: ["running", "Running"], failed: ["failed", "Failed"] };
const old = (s) => (s < 60 ? "less than a minute old" : `${duration(s)} old`);

/** What a run did or is doing, one line for each machine. */
function runView(r) {
  const gone = r.way === "rehearse" && r.ended;
  return h("div", {},
    h("ol", { class: "looks" }, r.machines.map((m) => h("li", { class: m.state === "failed" ? "strong" : "" },
      h("div", { class: "line" }, h("b", { class: "grow" }, m.name), state(...(gone && m.state === "ready" ? ["running", "Started"] : STATES[m.state] ?? ["", m.state]))),
      h("p", { class: "muted" }, [
        m.point && (r.way === "move" ? m.behind === 0 && "with everything that it had" : `from its copy of ${date(m.point)}, ${old(m.behind)}`),
        m.state === "asked" && m.asked && `asked to shut down on ${date(m.asked)}, and it has not yet`,
        m.running !== null && `started after ${duration(m.running)}`, m.guest && "its guest answered", m.vm && !gone && `machine ${m.vm} here`].filter(Boolean).join(", ")),
      m.note && h("p", { class: "muted" }, `${m.note}.`), m.why && h("p", { class: "error" }, `${m.why}.`)))),
    r.again > 0 && h("p", { class: "muted" }, "This server stopped in the middle, and it went on by itself."),
    r.error && h("p", { class: "error" }, `${r.error}.`));
}

/** A plan that was cut and does not go on by itself: what is off, why, and the way out. */
function cutNote(c, act, why) {
  const [one, many] = c.off.length === 1 ? ["is", "it"] : ["are", "them"];
  const off = `${c.off.join(", ")} ${one} off in both sites`;
  if (!c.why) return [`The plan ${c.plan} was cut when this server stopped, and ${off}. It goes on by itself in a moment.`];
  return [`The plan ${c.plan} was cut and ${off}. It did not go on by itself: ${c.why[0].toLowerCase()}${c.why.slice(1)}. Go on with the plan to start ${many} here, or give ${many} back to ${c.site} below. `,
    btn("Go on with it…", act, "plain", { why })];
}

/** One line for what a plan needs to know of itself: when it was last tried, and how it went. */
function lastRehearsal(name, runs) {
  const r = runs.find((r) => r.plan === name && r.way === "rehearse");
  if (!r) return h("span", { class: "state warn" }, "Never rehearsed: nobody knows whether it works");
  return r.ok ? state("running", `Rehearsed on ${date(r.started)}: everything was up in ${duration(r.seconds)}`) : state("failed", `The rehearsal of ${date(r.started)} failed`);
}

const row = (title, text, ...tools) => h("div", {}, h("h2", {}, title), h("span", { class: "grow" }, text), h("span", { class: "line" }, tools));

function openSite(s, done) {
  openDialog(`Use the copies of ${s.name}`, [
    h("p", {}, "They arrived encrypted and this node cannot read them. With their recovery key it can start their machines, and it can also read everything that is in them."),
    field("Recovery key or passphrase", "secret", { type: "password", autocomplete: "off" }),
    h("p", { class: "muted" }, `It is kept in this node. From then on ${s.name} asks this one before it starts one of those machines, so that they are never in both.`),
  ], "Open", async (f) => { await api(`/sites/${s.name}/key`, { method: "PUT", body: { secret: f.get("secret") } }); done(); });
}

/** Machines in the order in which they start, and what each network is here. */
async function editPlan(site, name, plan, revision, done, names) {
  const keep = unlessChanged(revision, async () => (await api("/sites")).revisions?.[name]);
  const here = (await networkNames(site.home).catch(() => [])).map((n) => `network:${n}`);
  const steps = new Map();
  plan?.steps.forEach((s, n) => s.machines.forEach((i) => steps.set(i, n + 1)));
  const waits = plan?.steps ?? [];
  const nameOf = (m) => `${m.name}${m.number ? ` (${m.number})` : ""}${m.replaced_by ? `, last copied on ${date(m.last)}` : ""}`;
  const age = byAge(site.machines, (m) => steps.has(m.identity));
  const line = (m) => select(nameOf(m), `m:${m.identity}`, [["", "Not in this plan"], ...[1, 2, 3, 4, 5, 6, 7, 8].map((n) => [n, `Step ${n}`])], steps.get(m.identity) ?? "");
  // A node of an earlier version does not give them names.
  const called = (m) => {
    const now = names?.[name]?.[m.identity], old = m.old_name !== m.name, step = line(m);
    if (!names || m.here) return step;
    const its = h("div", { class: "fields inner", hidden: !steps.has(m.identity) },
      field("Name here", `name:${m.identity}`, { required: false, maxlength: 63, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dots, hyphens and underscores", autocomplete: "off", placeholder: m.name, value: now?.name ?? (old && !m.old_name_of && !steps.has(m.identity) ? m.old_name : "") }),
      field("Number here", `number:${m.identity}`, { type: "number", min: 100, max: 999999, required: false, placeholder: m.number_free ? m.number : "The first free one", value: now?.number ?? "" }),
      (old || m.old_name_of) && h("p", { class: "muted" }, m.old_name_of ? `Machine ${m.old_name_of} is called ${m.old_name} here. To use that name, rename or delete that one first.` : `Its name was ${m.old_name}, and nobody has it here.`));
    step.addEventListener("change", (e) => { its.hidden = !e.target.value; });
    return h("div", {}, step, its);
  };
  const machines = h("fieldset", {}, h("legend", {}, "Machines"),
    age.now.map(called), older(age.past, age.open, age.past.map(called)),
    h("p", { class: "muted" }, "Those of a step start together, and the next step begins when they are up. Put first what the others need: names, users, databases."));
  const all = [...new Set(site.machines.flatMap((m) => m.networks))];
  const label = (k) => k.replace(/^bridge:/, "Bridge ").replace(/^network:/, "Network ");
  const networks = all.length > 0 && h("fieldset", {}, h("legend", {}, "Networks"),
    all.map((n) => (here.length && n.startsWith("network:") ? select(`${label(n)} of there is`, `n:${n}`, [["", "Without network"], ...here.map((x) => [x, label(x)])], plan?.networks?.[n] ?? (here.includes(n) ? n : ""))
      : field(`${label(n)} of there is`, `n:${n}`, { required: false, value: plan?.networks?.[n] ?? n, placeholder: "Without network", title: "bridge:NAME or network:NAME", autocomplete: "off" }))));
  openDialog(plan ? `Plan ${name}` : "New plan", [
    !plan && field("Name", "name", { maxlength: 40, pattern: "[A-Za-z0-9][A-Za-z0-9._-]*", title: "Letters, digits, dots, hyphens and underscores", autocomplete: "off" }),
    machines, networks,
    field("After each step wait", "wait", { type: "number", min: 0, max: 3600, value: waits[0]?.wait_seconds ?? 20 }, "seconds"),
    h("label", { class: "check" }, h("input", { type: "checkbox", name: "guest", checked: waits[0]?.wait_guest ?? false }), h("span", {}, "Wait also until the guests answer (they need a guest agent)")),
  ].filter(Boolean), "Save", async (f) => {
    const by = new Map();
    for (const m of site.machines) {
      const n = Number(f.get(`m:${m.identity}`));
      if (n) by.set(n, [...(by.get(n) ?? []), m.identity]);
    }
    if (!by.size) throw new Error("Choose at least one machine");
    const body = {
      site: site.name, networks: Object.fromEntries(all.map((n) => [n, f.get(`n:${n}`) ?? ""])),
      steps: [...by.keys()].sort((a, b) => a - b).map((n) => ({ machines: by.get(n), wait_seconds: Number(f.get("wait") || 0), wait_guest: f.has("guest") })),
    };
    if (names) {
      body.here = Object.fromEntries([...by.values()].flat().map((i) => {
        const kept = names[name]?.[i], here = f.has(`name:${i}`) ? { name: f.get(`name:${i}`) || null, number: Number(f.get(`number:${i}`)) || null } : kept;
        return [i, here];
      }).filter(([, x]) => x));
    }
    await keep((q) => api(`/plans/${name ?? f.get("name")}${q}`, { method: "PUT", body }));
    done();
  }, { wide: true });
}

const rehearse = (name) => openDialog(`Rehearse ${name}`, [
  h("p", {}, "Its machines start here from their last copies, without any network, and are deleted at the end. The ones of the other site do not notice."),
  h("p", { class: "muted" }, "It shows whether they start and how long it takes. It does not show whether people can reach them, because they have no network. While it lasts they need memory in this node."),
], "Rehearse", () => { attempt(post(`/plans/${name}/run`, { way: "rehearse" })); });

/** Who has them there and would not have them here. */
const losing = (machines) => {
  const all = machines.filter((m) => m.people && !m.here);
  return all.length > 0 && h("div", {}, h("p", {}, "Who has a machine is written in each site:"), h("ul", { class: "notes named" }, all.map((m) => h("li", {}, `${m.name}: ${m.people}.`))));
};

const move = (name, site, machines) => openDialog(`Move the machines of ${name} here`, [
  h("p", {}, `${site} shuts each one down, sends its last changes, and only then it starts here. Nothing is lost. They are off meanwhile.`),
  h("p", { class: "muted" }, `If one cannot be handed over, all of them go on in ${site}. There, each machine must have "The other site can ask for it" turned on.`),
  losing(machines),
].filter(Boolean), "Move them here", () => { attempt(post(`/plans/${name}/run`, { way: "move" })); }, { danger: true });

function take(name, site, machines) {
  const worst = Math.max(0, ...machines.filter((m) => !m.here).map((m) => m.behind));
  openDialog(`Take over the machines of ${name}`, [
    h("p", {}, `For when ${site} is gone. They start here from their last copies, and what they did after them is lost. The oldest of those copies is ${old(worst)}.`),
    h("p", {}, `If ${site} is still there, it cuts their network first and confirms it. Without that confirmation nothing starts here.`),
    h("label", { class: "check" }, h("input", { type: "checkbox", name: "off" }), h("span", {}, `I know that the server of ${site} is off, or that those machines are not running there`)),
    h("p", { class: "muted" }, "Only mark it if you have checked. If they were running there, there would be two of each, with the same addresses and different data."),
    losing(machines),
  ].filter(Boolean), "Take them over", (f) => { attempt(post(`/plans/${name}/run`, { way: "take", other_is_off: f.has("off") })); }, { danger: true });
}

/** Those of now, and apart the ones whose number was given later to another machine. One that is here,
 *  or that was taken, is never put away. */
function byAge(machines, wanted = () => false) {
  const old = (m) => Boolean(m.replaced_by) && !m.here && !m.taken;
  const past = machines.filter(old);
  return { now: machines.filter((m) => !old(m)), past, open: past.some(wanted) };
}
/** `ontoggle` is told whether it is open: the page is drawn again each minute. */
const older = (past, open, rows, ontoggle) => past.length > 0 && h("details", { open, ...(ontoggle && { ontoggle: (e) => ontoggle(e.target.open) }) }, h("summary", {}, `Show older (${past.length})`),
  h("p", { class: "muted" }, "Machines that are not there any more: another one has their number now."), rows);

/** Sites whose older machines somebody is looking at. */
const unfolded = new Set();

const NONE = "No other server keeps its copies here. This node makes a code for it; there, paste it in Backups, Second copy, and then set how far behind the copy of each machine may be.";

function machineRow(s, m, again) {
  const back = () => ask(`Give ${m.name} back`, `${s.name} can start it again, with what it had there. What it did here, if anything, is not in it.`, "Give it back",
    async () => { await post(`/sites/${s.name}/machines/${m.identity}/give-back`); again(); });
  return h("li", { "data-key": m.identity }, h("div", { class: "line" }, h("b", { class: "grow" }, m.name),
    m.here ? state("running", `Machine ${m.here} here`) : h("span", { class: "muted" }, `Its last copy is ${old(m.behind)}`),
    m.taken && !m.here && btn("Give it back…", back, "plain")),
    m.lacks && !m.here && h("p", { class: "error" }, `It could not start here. ${m.lacks}.`));
}

function siteView(s, again) {
  const close = () => ask(`Close the copies of ${s.name}`, "This node forgets their recovery key, and their machines cannot start here until somebody gives it again. The copies stay.", "Close them",
    async () => { await api(`/sites/${s.name}/key`, { method: "DELETE" }); again(); });
  const tools = s.open ? [s.machines.length > 0 && btn("New plan…", () => attempt(editPlan(s, null, null, undefined, again, s.names)), "plain"), btn("Close…", close, "plain")] : btn("Open…", () => openSite(s, again), "plain");
  const age = byAge(s.machines), rows = (all) => h("ol", { class: "looks" }, all.map((m) => machineRow(s, m, again)));
  const inside = !s.open ? h("p", { class: "muted" }, "Its copies are here, but nobody can use them until somebody gives their recovery key. Do it now: on the day of a disaster the key may be out of reach.")
    : s.machines.length ? [age.now.length > 0 && rows(age.now), older(age.past, unfolded.has(s.name), rows(age.past), (on) => { if (on) unfolded.add(s.name); else unfolded.delete(s.name); })]
      : !s.error && h("p", { class: "muted" }, "Nothing has arrived yet.");
  return h("section", { "data-key": s.name }, h("div", { class: "line" }, h("h2", { class: "grow" }, s.name), tools), s.error && h("p", { class: "error" }, `${s.error}.`), inside);
}

export function sitesPage(N) {
  const notes = h("ul", { class: "notes" }), now = h("section", {}), plans = h("div", { class: "rules plans" }), sites = h("div", {}), past = h("section", {});
  let seen = "";
  const load = async () => {
    const v = await api("/sites");
    const key = JSON.stringify({ ...v, sites: v.sites.map((s) => ({ ...s, machines: s.machines.map((m) => ({ ...m, behind: Math.floor(m.behind / 60) })) })) });
    if (key === seen) return;
    seen = key;
    v.sites.forEach((s) => { s.home = N; s.names = v.names; });
    const again = () => { seen = ""; attempt(load()); };
    const goOn = (c) => (c.way === "take" ? take : move)(c.plan, c.site, (v.sites.find((s) => s.name === c.site)?.machines ?? []).filter((m) => v.plans[c.plan]?.steps.some((s) => s.machines.includes(m.identity))));
    redraw(notes, v.cut ? [h("li", {}, cutNote(v.cut, () => goOn(v.cut), v.plans[v.cut.plan] ? null : "That plan was deleted"))] : []);
    redraw(now, v.running ? [h("div", { class: "line" }, h("h2", { class: "grow" }, `${WAYS[v.running.way]} of ${v.running.plan}`), btn("Cancel", () => attempt(api(`/plans/${v.running.plan}/cancel`, { method: "POST" })), "plain")), runView(v.running)] : []);
    const busy = v.running ? "A plan is running" : null;
    redraw(plans, Object.entries(v.plans).map(([name, p]) => {
      const site = v.sites.find((s) => s.name === p.site), mine = p.steps.flatMap((s) => s.machines), known = (site?.machines ?? []).filter((m) => mine.includes(m.identity));
      const why = busy ?? (known.length < mine.length ? "Some of its machines have no copy here" : known.some((m) => m.lacks && !m.here) ? "Some of its machines could not start here: see below what is missing" : null);
      const bring = why ?? (known.every((m) => m.here) ? "Its machines are already here" : null);
      const one = row(name, [`${plural(mine.length, "machine")} of ${p.site}. `, lastRehearsal(name, v.runs)],
        btn("Rehearse…", () => rehearse(name), "plain", { why }), btn("Move here…", () => move(name, p.site, known), "plain", { why: bring }), btn("Take over…", () => take(name, p.site, known), "plain", { why: bring }),
        menuButton(() => [
          { label: "Change…", icon: "edit", why: site ? busy : "Its site is not here", run: () => attempt(editPlan(site, name, p, v.revisions?.[name], again, v.names)) },
          { label: "Delete…", icon: "trash", danger: true, why: busy, run: () => ask(`Delete the plan ${name}`, "Its machines and their copies are not touched.", "Delete", async () => { await api(`/plans/${name}`, { method: "DELETE" }); again(); }) },
        ], `Actions for the plan ${name}`));
      one.dataset.key = name;
      return one;
    }));
    redraw(sites, v.sites.length ? v.sites.map((s) => siteView(s, again)) : [h("p", {}, NONE), btn("Keep the copies of another server…", () => attempt((async () => addSender(await api("/backups/received"), again))()), "primary")]);
    redraw(past, v.runs.length ? [h("h2", { class: "gap" }, "What was done"), ...v.runs.slice(0, 10).map((r) => h("details", { "data-key": `${r.plan} ${r.started}` }, h("summary", {}, `${WAYS[r.way]} of ${r.plan}, ${date(r.started)}: ${r.ok ? `done in ${duration(r.seconds)}` : "it failed"}`), runView(r)))] : []);
  };
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Machines of other sites"), h("p", { class: "muted" }, "To go on here if another site is lost, or to move its machines here")), h("div", { class: "tools" }, h("a", { class: "btn", href: "#/backups" }, "Back"))), notes, now, plans, sites, past],
    update: load,
  };
}
