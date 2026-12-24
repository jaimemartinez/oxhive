// High availability: which machines would start on another node if theirs failed right now, and
// emptying a node for maintenance. What is not protected goes first, because nobody would guess it.

import { api, ask, attempt, btn, field, h, openDialog, plural, state } from "./lib.js";
import { everywhere } from "./users.js";
import { table } from "./widgets.js";

const PHASE = { draining: "Being emptied", ready: "Empty: it can be switched off", ending: "Ending maintenance" };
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

/** What a person has to act on, for the menu and the first screen. */
export function haSign(d) {
  if (!d) return null;
  if (d.ha.state !== "ok") {
    const marked = Object.values(d.here).filter((m) => m.marked);
    return marked.length ? { level: "bad", title: `${and(marked.map((m) => m.name))} may be starting on another node`, detail: "It is not known what the other nodes do, so this one ends here the machines that start elsewhere." } : null;
  }
  if (d.ha.data.problems.length) return { level: "bad", title: "A machine that should start elsewhere needs a person", detail: d.ha.data.problems.join(". ") };
  const waits = Object.values(d.ha.data.maintenance).find((m) => m.waits != null);
  if (waits) return { level: "warn", title: "A node cannot be emptied without stopping a machine", detail: waits.note };
  if (d.ha.data.machines.some((m) => m.undecided)) return { level: "warn", title: "If one more node failed, no machine would start elsewhere", detail: (d.ha.data.warnings ?? []).join(". ") };
  const alone = d.ha.data.machines.filter((m) => stuck(d, m));
  return alone.length ? { level: "warn", title: `${and(alone.map((m) => m.name))} would not start on another node now`, detail: alone.length === 1 ? stuck(d, alone[0]) : "" } : null;
}

/** Empties the node of `S`: only it can ask its machines where they could go. */
export async function maintenanceDialog(S, done) {
  const plan = await api(`${S.base}/ha/plan`, { method: "POST" });
  const list = (items) => h("ul", { class: "notes" }, items.map((x) => h("li", {}, x)));
  const steps = plan.steps.length ? h("ol", {}, plan.steps.map((s) => h("li", {}, s.text))) : h("p", {}, "No machine has to move.");
  const risky = plan.risks.length > 0;
  openDialog("Empty this node", [
    h("p", {}, plan.summary), plan.blockers.length > 0 && list(plan.blockers), steps, list([...plan.risks, ...plan.warnings]),
    risky && !plan.blockers.length && h("label", { class: "check" }, h("input", { type: "checkbox", name: "accept", required: true }), h("span", {}, "I accept these risks")),
    h("p", { class: "muted" }, plan.blockers.length ? "Nothing has been touched. Solve what is above and ask for the plan again." : "Nothing has been touched yet. The machines move one at a time, and you can end the maintenance at any moment."),
  ], plan.blockers.length ? "Close" : "Start maintenance", async (f) => {
    if (plan.blockers.length) return;
    await api(`${S.base}/ha/maintenance`, { method: "POST", body: { plan: plan.id, accept_risk: risky && f.get("accept") === "on" } });
    done?.();
  }, { wide: true });
}

export function haPage(S) {
  const title = h("p", { class: "muted" }), notes = h("ul", { class: "notes" }), out = h("div");
  let d = null, read = 0, shown = "";
  const change = async (path, options) => { try { await api(`${S.base}${path}`, options); } finally { read = 0; } };
  const reload = (work) => attempt(work.then(() => draw(true)));
  /** Machines of this node, with what is known only here. */
  const here = () => Object.entries(d.here).map(([id, m]) => ({ id: Number(id), ...m }));
  const known = () => d.ha.data?.machines ?? [];
  const named = (id) => known().find((m) => m.id === id)?.name ?? `Machine ${id}`;
  const isKnown = (m) => known().some((k) => k.id === m.id && k.identity === m.identity);
  const why = (m) => stuck(d, m);

  const protect = (m) => openDialog(`Start ${m.name} elsewhere if this node fails`, [
    h("p", {}, m.alone ? "If it fails, it is started again on this node. It would not start on another one:" : "If this node fails, another one that sees its disks starts it. What the guest had not written to its disks is lost, as in a power cut."),
    m.alone && h("p", { class: "error" }, `${m.alone}.`),
    h("p", { class: "muted" }, "In exchange, this node has to stay in contact with the others: this machine is ended here within 20 seconds if this node is cut off, because another one may be starting it."),
    field("Start order", "order", { type: "number", min: 0, max: 1000, value: 0 }),
    h("p", { class: "muted" }, "Those with lower numbers start first."),
  ], "Start it elsewhere", async (f) => { await change(`/ha/machines/${m.id}`, { method: "PUT", body: { order: Number(f.get("order")) } }); draw(true); }, { wide: true });
  const release = (m) => ask(`Keep ${m.name} off if its node fails`, "It keeps running where it is. If its node fails, it stays off until somebody starts it.", "Keep it off",
    async () => { await change(`/ha/machines/${m.id}`, { method: "DELETE" }); draw(true); });

  const covered = table({
    label: "Machines that start elsewhere", id: (m) => m.id, sort: "elsewhere",
    columns: [
      { id: "name", label: "Machine", value: (m) => m.name, cell: (m) => (d.here[m.id]?.identity === m.identity ? h("a", { href: `${S.link}/vm/${m.id}` }, m.name) : m.name) },
      { id: "elsewhere", label: "If its node failed now", value: (m) => (why(m) ? 0 : 1), sig: (m) => `${why(m)} ${m.could_start_on}`,
        cell: (m) => h("div", { class: "alert-text" }, why(m) ? [state("failed", "It would stay off"), !m.undecided && h("small", {}, why(m))] : state("running", `It would start on ${and(m.could_start_on)}`)) },
      { id: "text", label: "Now", hide: "narrow", value: (m) => m.text, cell: (m) => h("div", { class: "alert-text" }, m.text) },
      { id: "order", label: "Order", num: true, hide: "medium", value: (m) => m.order },
      { id: "act", label: "", value: () => 0, cell: (m) => everywhere("administrator") && btn("Keep it off instead…", () => release(m), "plain") },
    ],
    empty: () => h("p", {}, "No machine starts elsewhere if its node fails. Choose it above, for each machine."),
  });
  const bare = table({
    label: "Machines that stay off if this node fails", id: (m) => m.id, sort: "name",
    columns: [
      { id: "name", label: "Machine", value: (m) => m.name, cell: (m) => h("a", { href: `${S.link}/vm/${m.id}` }, m.name) },
      { id: "why", label: "Could another node start it?", value: (m) => m.alone ?? "", cell: (m) => h("div", { class: "alert-text" }, m.alone ?? "Yes, any that has the same storage locations") },
      { id: "act", label: "", value: () => 0, sig: (m) => `${d.missing} ${d.ha.state} ${m.running}`,
        cell: (m) => everywhere("administrator") && !d.missing && d.ha.state === "ok" && (m.running ? btn("Start it elsewhere…", () => protect(m), "plain") : h("span", { class: "muted" }, "It has to be running to choose it")) },
    ],
    empty: () => h("p", {}, "None: every machine of this node starts elsewhere."),
  });
  const nodes = table({
    label: "Nodes", id: (n) => n.id, sort: "name",
    columns: [
      { id: "name", label: "Node", value: (n) => n.name },
      { id: "state", label: "State", value: (n) => `${n.alive} ${n.maintenance} ${n.text}`, sig: (n) => `${n.alive} ${n.maintenance} ${n.text} ${JSON.stringify(d.ha.data.maintenance[n.id])}`, cell: (n) => {
        const m = d.ha.data.maintenance[n.id];
        return h("div", { class: "alert-text" }, m ? state("paused", m.waits != null ? "Waiting for you" : PHASE[m.phase] ?? m.phase) : n.alive ? state("running", "Working") : state("failed", "Not seen"), h("small", {}, m?.waits != null ? `${named(m.waits)} cannot leave without stopping it` : m?.note || n.text));
      } },
      { id: "act", label: "", value: () => 0, sig: (n) => `${n.id === d.ha.data.node} ${n.maintenance} ${n.id in d.ha.data.maintenance} ${d.ha.data.maintenance[n.id]?.waits}`, cell: (n) => {
        if (!everywhere("administrator")) return null;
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
      } },
    ],
    empty: () => h("p", {}, "No nodes"),
  });

  function truth() {
    const loose = here().filter((m) => !isKnown(m)), names = (l) => and(l.map((m) => m.name)), list = [];
    if (d.missing) list.push(`${d.missing}.`);
    if (d.ha.state !== "ok") {
      const marked = here().filter((m) => m.marked);
      list.push("If this node fails, all its machines stay off until somebody starts them.");
      if (marked.length) list.push(`${names(marked)}: may be starting on another node, because this one does not know what the others do. ${marked.length > 1 ? "They are" : "It is"} ended here within seconds, and can only start again when that is working.`);
      return list;
    }
    if (loose.length) list.push(`${names(loose)}: if this node fails, ${loose.length > 1 ? "they stay" : "it stays"} off until somebody starts ${loose.length > 1 ? "them" : "it"}.`);
    list.push(...d.ha.data.nodes.map((n) => [n.name, d.ha.data.maintenance[n.id]]).filter(([, m]) => m?.waits != null).map(([name, m]) => `On ${name}, ${m.note}`));
    const alone = known().filter((m) => why(m) && !m.undecided);
    if (alone.length) list.push(`${names(alone)}: set to start elsewhere, but with nowhere to do it now.`);
    return [...list, ...[...d.ha.data.problems, ...(d.ha.data.warnings ?? [])].map((p) => `${p[0].toUpperCase()}${p.slice(1)}.`)];
  }

  function draw(now) {
    if (now) return update();
    const kind = d.ha.state, bar = (text) => h("div", { class: "bar" }, h("h2", {}, text));
    if (kind !== shown) {
      shown = kind;
      const off = kind === "absent" ? missing("This node cannot do it yet", "To start its machines on another node, it has to be in a cluster of three nodes or more, with storage locations that several of them see and the high availability module switched on in each one.")
        : missing("It is not known what would happen if this node failed", d.ha.message ?? "");
      out.replaceChildren(...(kind === "ok" ? [bar("Stay off if this node fails"), bare.el, bar("Start elsewhere if their node fails"), covered.el, bar("Nodes"), nodes.el] : [off, bar("Stay off if this node fails"), bare.el]));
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
