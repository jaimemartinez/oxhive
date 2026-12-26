// High availability: which machines would start on another node if theirs failed right now, and
// emptying a node for maintenance. What is not protected goes first, because nobody would guess it.

import { api, ask, attempt, btn, field, h, openDialog, plural, state } from "./lib.js";
import { everywhere } from "./users.js";
import { table } from "./widgets.js";
import { fleet, reached } from "./nodes.js";
import { EDIT, RESTART, guide, off, onLinux } from "./steps.js";

const PHASE = { draining: "Being emptied", ending: "Ending maintenance" };
/** `stay`: the containers that run on that node, which only it knows. They never leave by themselves. */
const phase = (m, stay) => (m.waits != null ? "Waiting for you" : m.phase !== "ready" ? PHASE[m.phase] ?? m.phase
  : !stay ? "No machines left on it" : stay.length ? `No machines left, but ${plural(stay.length, "container")} still ${stay.length > 1 ? "run" : "runs"} here` : "Empty: it can be switched off");
const and = (list) => (list.length > 1 ? `${list.slice(0, -1).join(", ")} and ${list.at(-1)}` : list[0] ?? "");
const missing = (title, text) => h("div", { class: "missing" }, h("h2", {}, title), h("p", {}, text));

/** Why a machine would not start on another node now, or nothing if it would. `d` is what `GET /ha` answers. */
function stuck(d, m) {
  if (m.could_start_on.length) return "";
  // The same for all of them: it is said once, with what to do.
  if (m.undecided) return "Too few nodes would be left to decide it";
  const own = d.here[m.id], alone = own?.identity === m.identity ? own.alone : null;
  return alone ?? (Object.entries(m.cannot).map(([node, why]) => `${node}: ${why}`).join(". ") || "No other node has said that it can");
}

/** Keeps what `haSign` needs. Unknown is not an answer: the sign goes away instead of staying old. */
export async function loadHa(N) {
  try { N.ha = await api(`${N.base}/ha`); } catch { N.ha = null; }
}

/** The nodes that are not emptied until a person decides, and why. `x` is what the service says. */
const waiting = (x) => x.nodes.filter((n) => x.maintenance[n.id]?.waits != null).map((n) => ({ id: n.id, note: x.maintenance[n.id].note, text: `On ${n.name}, ${x.maintenance[n.id].note}` }));

/** Whether it is `N` that tells what every node of its cluster knows: the one it is about, or the first. */
function tells(N, knows, about = () => false) {
  const all = fleet.list().filter((F) => reached(F) && F.ha?.ha.state === "ok" && knows(F.ha.ha.data));
  return (all.find((F) => about(F.ha.ha.data)) ?? all[0] ?? N) === N;
}

/** What a person has to act on, for the menu and the first screen. */
export function haSign(N) {
  const d = N.ha, isOf = (F, m) => F.ha?.here[m.id]?.identity === m.identity;
  if (!d) return null;
  if (d.ha.state !== "ok") {
    const marked = Object.values(d.here).filter((m) => m.marked);
    return marked.length ? { level: "bad", title: `${and(marked.map((m) => m.name))} may be starting on another node`, detail: "It is not known what the other nodes do, so this one ends here the machines that start elsewhere." } : null;
  }
  // Every node of a cluster says the same: each one tells its own, and this one the rest.
  const told = N.base ? fleet.own().ha?.ha.data?.problems ?? [] : [], wrong = d.ha.data.problems.filter((p) => !told.includes(p));
  if (wrong.length) return { level: "bad", title: "A machine that should start elsewhere needs a person", detail: wrong.join(". ") };
  const waits = waiting(d.ha.data).filter((w) => tells(N, (x) => x.maintenance[w.id]?.note === w.note, (x) => x.node === w.id));
  if (waits.length) return { level: "warn", title: "A node cannot be emptied without stopping a machine", detail: waits.map((w) => (w.id === d.ha.data.node ? w.note : w.text)).join(". ") };
  if (d.ha.data.machines.some((m) => m.undecided)) {
    const text = (x) => (x.warnings ?? []).join(". "), detail = text(d.ha.data);
    return tells(N, (x) => x.machines.some((m) => m.undecided) && text(x) === detail) ? { level: "warn", title: "If one more node failed, no machine would start elsewhere", detail } : null;
  }
  const alone = d.ha.data.machines.filter((m) => stuck(d, m) && (isOf(N, m) || (!N.base && !fleet.list().some((F) => F !== N && isOf(F, m)))));
  return alone.length ? { level: "warn", title: `${and(alone.map((m) => m.name))} would not start on another node now`, detail: alone.length === 1 ? stuck(d, alone[0]) : "" } : null;
}

/** What the maintenance of a node is at, in words, or nothing. */
export const emptying = (N) => { const d = N.ha?.ha.data, m = d?.maintenance[d.node]; return m ? phase(m, N.ha.containers) : null; };
/** For the menu of a node, wherever it is listed. */
export function maintenanceAction(N) {
  const d = N.ha?.ha.data, again = () => loadHa(N);
  if (emptying(N)) return { label: "End maintenance", icon: "play", run: () => attempt(api(`${N.base}/ha/maintenance/${d.node}`, { method: "DELETE" }).then(again)) };
  return { label: "Empty for maintenance…", icon: "exit", run: () => attempt(maintenanceDialog(N, again)),
    why: N.ha?.ha.state === "absent" ? "High availability is not running on it. Availability says how to turn it on" : N.ha && N.ha.ha.state !== "ok" ? "High availability does not answer on it" : undefined };
}

/** Empties the node of `S`: only it can ask its machines where they could go. */
export async function maintenanceDialog(S, done) {
  const plan = await api(`${S.base}/ha/plan`, { method: "POST" });
  const list = (items) => h("ul", { class: "notes named" }, items.map((x) => h("li", {}, x)));
  const steps = plan.steps.length ? h("ol", {}, plan.steps.map((s) => h("li", {}, s.text))) : h("p", {}, "No machine has to move.");
  const risky = plan.risks.length > 0;
  openDialog(`Empty ${S.name}`, [
    h("p", {}, plan.summary), plan.blockers.length > 0 && list(plan.blockers), steps, list([...plan.risks, ...plan.warnings]),
    risky && !plan.blockers.length && h("label", { class: "check" }, h("input", { type: "checkbox", name: "accept", required: true }), h("span", {}, "I accept these risks")),
    h("p", { class: "muted" }, plan.blockers.length ? "Nothing has been touched. Solve what is above and ask for the plan again." : "Nothing has been touched yet. The machines move one at a time, and you can end the maintenance at any moment."),
  ], plan.blockers.length ? "Close" : "Start maintenance", async (f) => {
    if (plan.blockers.length) return;
    await api(`${S.base}/ha/maintenance`, { method: "POST", body: { plan: plan.id, accept_risk: risky && f.get("accept") === "on" } });
    done?.();
  }, { wide: true });
}

const howTo = () => guide("Turn on high availability", ["Do it on every node of the cluster. Nothing changes for the machines until you choose which ones start elsewhere.",
  "From then on, a protected machine is ended here within 20 seconds if this service is closed, because another node may be starting it."], [], () => [
  ["Open the configuration and add the service.", EDIT, `[[modules]]\nname = "ha"\ncommand = "oxhive-ha"\nargs = ["serve", "--cluster-dir", "/var/lib/oxhive/cluster"]\nhealth_url = "http://127.0.0.1:8095/healthz"`], RESTART]);
/** What is missing here to have it, with the next step of the way. */
function start(S) {
  if (!onLinux(S)) return off("This node cannot have it", "Machines can only be ended in time on Linux, and without that two nodes could run the same one. Those of this node stay off if it fails, until somebody starts them.");
  const c = S.cluster, few = c?.data && c.data.nodes.length < 3, admin = everywhere("administrator", "availability-manage"), to = (path, label) => h("a", { class: "btn", href: `${S.link}${path}` }, label);
  const next = c?.state !== "ok" || few ? to("/cluster", few ? "Open cluster" : "Make a cluster") : admin && btn("How to turn it on…", howTo);
  return off("This node cannot do it yet", "If a node fails, another one can start its machines by itself. It takes a cluster of three nodes or more, storage locations that several of them see, and this service on each one.",
    c?.state !== "ok" ? "The first thing missing is the cluster." : few ? `The cluster has ${plural(c.data.nodes.length, "node")}: with fewer than three, nobody can decide when one fails.` : "The cluster is there. The service is missing.", null, next, to("/storage", "Look at the storage"));
}

export function haPage(S) {
  const title = h("p", { class: "muted" }), notes = h("ul", { class: "notes named" }), out = h("div");
  let d = null, read = 0, shown = "";
  const change = async (path, options) => { try { await api(`${S.base}${path}`, options); } finally { read = 0; } };
  const reload = (work) => attempt(work.then(() => draw(true)));
  /** Machines of this node, with what is known only here. */
  const here = () => Object.entries(d.here).map(([id, m]) => ({ id: Number(id), ...m }));
  const known = () => d.ha.data?.machines ?? [];
  const named = (id) => known().find((m) => m.id === id)?.name ?? `Machine ${id}`;
  const isKnown = (m) => known().some((k) => k.id === m.id && k.identity === m.identity);
  const why = (m) => stuck(d, m);
  // Only the node where it is says it.
  const risk = (m) => (d.here[m.id]?.identity === m.identity && d.here[m.id].risk) || "";

  const protect = (m) => openDialog(`Start ${m.name} elsewhere if this node fails`, [
    h("p", {}, m.alone ? "If it fails, it is started again on this node. It would not start on another one:" : "If this node fails, another one that sees its disks starts it. What the guest had not written to its disks is lost, as in a power cut."),
    m.alone && h("p", { class: "error" }, `${m.alone}.`),
    h("p", { class: "muted" }, "In exchange, this node has to stay in contact with the others: this machine is ended here within 20 seconds if this node is cut off, because another one may be starting it."),
    field("Start order", "order", { type: "number", min: 0, max: 1000, value: 0 }),
    h("p", { class: "muted" }, "Those with lower numbers start first."),
  ], "Start it elsewhere", async (f) => { await change(`/ha/machines/${m.id}`, { method: "PUT", body: { order: Number(f.get("order")) } }); draw(true); }, { wide: true });
  const release = (m) => ask(`Keep ${m.name} off if its node fails`, "It keeps running where it is. If its node fails, it stays off until somebody starts it.", "Keep it off",
    async () => { await change(`/ha/machines/${m.id}`, { method: "DELETE" }); draw(true); });

  const keep = (m) => everywhere("administrator", "availability-manage") && btn("Keep it off instead…", () => release(m), "plain");
  const choose = (m) => everywhere("administrator", "availability-manage") && !d.missing && d.ha.state === "ok" && (m.running ? btn("Start it elsewhere…", () => protect(m), "plain") : h("span", { class: "muted" }, "It has to be running to choose it"));
  const covered = table({
    label: "Machines that start elsewhere", id: (m) => m.id, sort: "elsewhere",
    columns: [
      { id: "name", label: "Machine", value: (m) => m.name, cell: (m) => (d.here[m.id]?.identity === m.identity ? h("a", { href: `${S.link}/vm/${m.id}` }, m.name) : m.name) },
      { id: "elsewhere", label: "If its node failed now", value: (m) => (why(m) ? 0 : 1), sig: (m) => `${why(m)} ${m.could_start_on} ${risk(m)}`,
        cell: (m) => h("div", { class: "alert-text" }, why(m) ? [state("failed", "It would stay off"), !m.undecided && h("small", {}, why(m))] : state("running", `It would start on ${and(m.could_start_on)}`), risk(m) && h("small", {}, `${risk(m)}.`), h("div", { class: "only-narrow" }, keep(m))) },
      { id: "text", label: "Now", hide: "narrow", value: (m) => m.text, cell: (m) => h("div", { class: "alert-text" }, m.text) },
      { id: "order", label: "Order", num: true, hide: "medium", value: (m) => m.order },
      { id: "act", label: "", hide: "narrow", value: () => 0, cell: (m) => keep(m) },
    ],
    empty: () => h("p", {}, "No machine starts elsewhere if its node fails. Choose it above, for each machine."),
  });
  const bare = table({
    label: "Machines that stay off if this node fails", id: (m) => m.id, sort: "name",
    columns: [
      { id: "name", label: "Machine", value: (m) => m.name, cell: (m) => h("a", { href: `${S.link}/vm/${m.id}` }, m.name) },
      { id: "why", label: "Could another node start it?", value: (m) => m.alone ?? "", sig: (m) => `${m.alone} ${d.missing} ${d.ha.state} ${m.running}`, cell: (m) => h("div", { class: "alert-text" }, m.alone ?? "Yes, any that has the same storage locations", h("div", { class: "only-narrow" }, choose(m))) },
      { id: "act", label: "", hide: "narrow", value: () => 0, sig: (m) => `${d.missing} ${d.ha.state} ${m.running}`, cell: (m) => choose(m) },
    ],
    empty: () => h("p", {}, here().length ? "None: every machine of this node starts elsewhere." : "There are no machines on this node."),
  });
  const upkeepSig = (n) => `${n.id === d.ha.data.node} ${n.maintenance} ${n.id in d.ha.data.maintenance} ${d.ha.data.maintenance[n.id]?.waits}`;
  function upkeep(n) {
    if (!everywhere("administrator", "availability-manage")) return null;
    if (n.maintenance || n.id in d.ha.data.maintenance) {
      const end = btn("End maintenance", () => reload(change(`/ha/maintenance/${n.id}`, { method: "DELETE" })), "plain"), waits = d.ha.data.maintenance[n.id]?.waits;
      if (waits == null) return end;
      const name = named(waits);
      return h("div", { class: "tools" }, btn("Shut it down…", () => ask(`Shut down ${name}?`, `${name} cannot leave ${n.name} without stopping now. It is shut down and started on another node. If you do nothing, it goes on running and this is tried again.`, "Shut down and start elsewhere", async () => {
        await change(`/ha/maintenance/${n.id}/restart`, { method: "POST", body: { machine: waits } });
        draw(true);
      }), "plain"), end);
    }
    // Only a node can ask its own machines where they could go.
    const b = n.id === d.ha.data.node && btn("Empty for maintenance…", async () => { b.disabled = true; await attempt(maintenanceDialog(S, () => { read = 0; draw(true); })); b.disabled = false; }, "plain");
    return b;
  }
  const nodes = table({
    label: "Nodes", id: (n) => n.id, sort: "name",
    columns: [
      { id: "name", label: "Node", value: (n) => n.name },
      { id: "state", label: "State", value: (n) => `${n.alive} ${n.maintenance} ${n.text}`, sig: (n) => `${n.alive} ${n.maintenance} ${n.text} ${JSON.stringify(d.ha.data.maintenance[n.id])} ${d.containers?.length} ${upkeepSig(n)}`, cell: (n) => {
        const m = d.ha.data.maintenance[n.id];
        return h("div", { class: "alert-text" }, m ? state("paused", phase(m, n.id === d.ha.data.node ? d.containers : null)) : n.alive ? state("running", "Working") : state("failed", "Not seen"), h("small", {}, m?.waits != null ? `${named(m.waits)} cannot leave without stopping it` : m?.note || n.text), h("div", { class: "only-narrow" }, upkeep(n)));
      } },
      { id: "act", label: "", hide: "narrow", value: () => 0, sig: upkeepSig, cell: (n) => upkeep(n) },
    ],
    empty: () => h("p", {}, "No nodes"),
  });

  function truth() {
    const loose = here().filter((m) => !isKnown(m)), names = (l) => and(l.map((m) => m.name)), list = [];
    const stay = d.containers ?? [];
    if (stay.length) list.push(`Containers do not start on another node: if this one fails, ${names(stay)} ${stay.length > 1 ? "stay" : "stays"} off until it is back.`);
    // With the service off, the page already says why below.
    if (d.missing && d.ha.state !== "absent") list.push(`${d.missing}.`);
    if (d.ha.state !== "ok") {
      const marked = here().filter((m) => m.marked);
      list.push("If this node fails, all its machines stay off until somebody starts them.");
      if (marked.length) list.push(`May be starting on another node: ${names(marked)}, because this one does not know what the others do. ${marked.length > 1 ? "They are" : "It is"} ended here within seconds, and can only start again when that is working.`);
      return list;
    }
    if (loose.length) list.push(`If this node fails, ${names(loose)} ${loose.length > 1 ? "stay" : "stays"} off until somebody starts ${loose.length > 1 ? "them" : "it"}.`);
    list.push(...waiting(d.ha.data).map((w) => w.text));
    const alone = known().filter((m) => why(m) && !m.undecided);
    if (alone.length) list.push(`Set to start elsewhere, but with nowhere to do it now: ${names(alone)}.`);
    return [...list, ...[...d.ha.data.problems, ...(d.ha.data.warnings ?? [])].map((p) => `${p}.`)];
  }

  function draw(now) {
    if (now) return update();
    const kind = d.ha.state, bar = (text) => h("div", { class: "bar" }, h("h2", {}, text));
    if (kind !== shown) {
      shown = kind;
      const none = kind === "absent" ? start(S) : missing("It is not known what would happen if this node failed", d.ha.message ?? "");
      out.replaceChildren(...(kind === "ok" ? [bar("Stay off if this node fails"), bare.el, bar("Start elsewhere if their node fails"), covered.el, bar("Nodes"), nodes.el] : [none, bar("Stay off if this node fails"), bare.el]));
    }
    const all = known(), safe = all.filter((m) => !why(m)).length;
    title.textContent = kind !== "ok" || !all.length ? "No machine would start on another node" : `${safe} of ${plural(all.length, "machine")} would start on another node now`;
    const lines = truth();
    if (notes.dataset.key !== lines.join("\n")) { notes.dataset.key = lines.join("\n"); notes.replaceChildren(...lines.map((l) => h("li", {}, l))); }
    bare.set(here().filter((m) => !isKnown(m)));
    if (kind === "ok") { covered.set(all); nodes.set(d.ha.data.nodes); }
  }

  async function update() {
    if (Date.now() - read < 3000) return;
    read = Date.now();
    try {
      d = await api(`${S.base}/ha`);
      draw();
    } catch (e) {
      title.textContent = "It is not known what would happen if a node failed";
      if (!d) notes.replaceChildren(h("li", {}, e.message));
    }
  }
  return { el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Availability"), title)), notes, out], update };
}
