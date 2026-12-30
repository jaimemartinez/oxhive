// High availability: which machines would start on another node if theirs failed right now, and
// emptying a node for maintenance. What is not protected goes first, because nobody would guess it.

import { api, ask, attempt, btn, capital, date, field, h, openDialog, plural, redraw, select, sleep, state } from "./lib.js";
import { everywhere } from "./users.js";
import { table } from "./widgets.js";
import { fleet, reached } from "./nodes.js";
import { EDIT, RESTART, guide, off, onLinux } from "./steps.js";

const PHASE = { draining: "Being emptied", ending: "Ending maintenance" };
/** `stay`: the containers that run on that node, which only it knows. They never leave by themselves. */
const phase = (m, stay) => (m.leave && m.waits == null ? (m.phase === "ready" ? "Leaving the cluster" : "Being emptied to leave the cluster") : m.waits != null ? "Waiting for you" : m.phase !== "ready" ? PHASE[m.phase] ?? capital(m.phase)
  : !stay ? "No machines left on it" : stay.length ? `No machines left, but ${plural(stay.length, "container")} still ${stay.length > 1 ? "run" : "runs"} here` : "Empty: it can be switched off");
const and = (list) => (list.length > 1 ? `${list.slice(0, -1).join(", ")} and ${list.at(-1)}` : list[0] ?? "");
const missing = (title, text) => h("div", { class: "missing" }, h("h2", {}, title), h("p", {}, text));

/** Why a machine would not start on another node now, or nothing if it would. `d` is what `GET /ha` answers. */
function stuck(d, m) {
  if (m.left_on != null) return "Nobody starts it until a person looks at its node";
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
  if (waits.length) return { level: "warn", title: "The maintenance of a node waits for a machine", detail: waits.map((w) => (w.id === d.ha.data.node ? w.note : w.text)).join(". ") };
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

/** What a plan shuts down or does not know: each machine by its name, with what to do with it and, apart, whether its power may be cut.
 * `leaving`: the node is not coming back, so none of them can stay. */
export function choices(plan, node, leaving = false) {
  const each = [
    ...(plan.stops ?? []).map((m) => ({ ...m, first: "Choose what to do", start: `${m.name} cannot move without stopping: ${plan.steps.find((s) => s.id === m.id)?.why}` })),
    ...(plan.undecided ?? []).map((m) => ({ ...m, unknown: true, first: "Wait, and ask for the plan again", start: `It is not known yet ${m.text}` })),
  ].map((m) => ({ ...m, cut: h("label", { class: "check" }, h("input", { type: "checkbox", name: `cut${m.id}` }), h("span", {}, `If ${m.name} has not shut down after 90 seconds, cut its power. What it had not written to its disks is lost. Without this, it goes on running here`)) }));
  const chosen = (f, what, of = each) => of.filter((m) => f.get(`do${m.id}`) === what).map((m) => m.id);
  return {
    // One that stops is a step only once that is chosen.
    steps: h("ol", {}, plan.steps.map((s) => { const e = h("li", {}, s.text), m = each.find((m) => m.id === s.id); if (m) m.step = e; return e; })),
    fields: each.map((m) => h("div", { class: "choice" }, h("div", { class: "fields inner" }, h("p", { class: "error" }, `${m.start}.`),
      select(`${m.name} (${m.id})`, `do${m.id}`, [["", m.first], ...(leaving ? [] : [["leave", `Leave it running on ${node}`]]), ...(!m.unknown || m.start_on ? [["stop", m.start_on ? `Shut it down and start it on ${m.start_on}` : "Shut it down and start it on another node"]] : [])], ""), m.cut))),
    body: (f) => ({ accept_stops: chosen(f, "stop", each.filter((m) => !m.unknown)).length > 0, stop: chosen(f, "stop", each.filter((m) => m.unknown)),
      accept_power_cut: each.filter((m) => f.get(`cut${m.id}`) === "on").map((m) => m.id), ...(leaving ? {} : { leave: chosen(f, "leave") }) }),
    watch(form, ok) {
      const show = () => {
        const f = new FormData(form), down = chosen(f, "stop");
        ok.disabled = chosen(f, "").length > 0;
        for (const m of each) {
          m.cut.hidden = !down.includes(m.id);
          if (m.step) m.step.hidden = m.cut.hidden;
          if (m.cut.hidden) m.cut.querySelector("input").checked = false;
        }
      };
      form.addEventListener("input", show);
      show();
    },
  };
}

/** The summary of a plan without what is in the list under it. */
export function gist(plan) {
  const end = `: ${(plan.blockers.length ? plan.blockers : plan.risks).join(". ")}`;
  return plan.summary.endsWith(end) ? plan.summary.slice(0, -end.length) : plan.summary;
}

/** Empties the node of `S`: only it can ask its machines where they could go. */
export async function maintenanceDialog(S, done) {
  const plan = await api(`${S.base}/ha/plan`, { method: "POST" });
  const list = (items) => h("ul", { class: "notes named" }, items.map((x) => h("li", {}, x)));
  const risky = plan.risks.length > 0, refused = plan.blockers.length > 0, each = refused ? null : choices(plan, S.name);
  const steps = plan.steps.length ? each?.steps : !refused && !plan.undecided?.length && h("p", {}, "No machine has to move.");
  const { form, ok } = openDialog(`Empty ${S.name}`, [
    h("p", {}, `${gist(plan)}.`), refused && list(plan.blockers),
    each?.fields,
    steps, list([...plan.risks, ...plan.warnings]),
    risky && !refused && h("label", { class: "check" }, h("input", { type: "checkbox", name: "accept", required: true }), h("span", {}, "I accept these risks")),
    h("p", { class: "muted" }, refused ? "Nothing has been touched. Solve what is above and ask for the plan again."
      : `Nothing has been touched yet. The machines move one at a time, and you can end the maintenance at any moment.${each?.fields.length ? ` ${S.name} is not ready to be switched off while one that you leave runs on it.` : ""}`),
  ], refused ? "Close" : "Start maintenance", async (f) => {
    await api(`${S.base}/ha/maintenance`, { method: "POST", body: { plan: plan.id, accept_risk: risky && f.get("accept") === "on", ...each.body(f) } });
    done?.();
  }, { wide: true, only: refused });
  each?.watch(form, ok);
}

/** What high availability knows of a machine that it protects, and the node that has it if it is managed from here. */
export const guarded = (N, identity) => (N.ha?.ha.state === "ok" ? N.ha.ha.data.machines.find((m) => m.identity === identity) : undefined);
/** When it last stopped without anybody asking for it, in the last day, or nothing. `m` is what high availability says of it. */
export function stoppedText(m) {
  const s = m?.stopped;
  if (!s?.again) return "";
  const today = new Date().toDateString(), when = (t) => { const d = new Date(t * 1000); return d.toDateString() === today ? `at ${d.toLocaleTimeString("en", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" })}` : `on ${date(t)}`; };
  return `Stopped ${when(s.at)}${s.why ? ` because ${s.why}` : ""}; started again${s.again.node === s.node ? "" : ` on ${s.again.node}`} ${when(s.again.at)}${s.times > 1 ? `. It has stopped ${s.times} times in the last day` : ""}`;
}
/** What to say of the disks that may not keep up with the cluster. Each node only knows its own. */
const SLOW_MS = 250;
const slowDisks = async () => (await Promise.all(fleet.list().filter(reached).map(async (N) => {
  const ms = await api(`${N.base}/cluster`).then((c) => c.data?.consensus?.disk_ms, () => 0);
  return ms >= SLOW_MS && `The disk of ${N.name} takes ${(ms / 1000).toFixed(2)} s for each write of the cluster. Somewhere between 0.4 and 1 s, machines that start elsewhere begin to be stopped.`;
}))).filter(Boolean);
const holder = (m) => fleet.list().find((N) => reached(N) && N.ha?.here[m.id]?.identity === m.identity && N.ha.here[m.id].running);

/** Asks for it and waits until it ends. `S` may be any node of the cluster. */
export async function moveGuarded(S, m, to, restart = false, cut = false) {
  const wish = (d) => d.data.machines.find((x) => x.identity === m.identity)?.wish, before = JSON.stringify(wish((await api(`${S.base}/ha`)).ha));
  await api(`${S.base}/ha/machines/${m.id}/move`, { method: "POST", body: { to, restart, accept_power_cut: cut } });
  const since = Date.now();
  for (let quiet = 0; ;) {
    await sleep(2000);
    let d;
    try { d = (await api(`${S.base}/ha`)).ha; } catch { /* It is said below. */ }
    if (d?.state !== "ok") {
      if (++quiet > 30) throw new Error(`It is not known how the move of ${m.name} ended: high availability does not answer. Look at Availability`);
      continue;
    }
    quiet = 0;
    const now = d.data.machines.find((x) => x.identity === m.identity), w = now?.wish;
    // This node may not have heard of it yet, and this would be how the one before ended.
    if (now && JSON.stringify(w) === before && Date.now() - since < 15000) continue;
    if (!now) throw new Error(`${m.name} is no longer protected, so it is not known how its move ended`);
    if (w?.to !== to) throw new Error(`${m.name} was not moved: it was asked to do something else`);
    if (w.state === "failed") throw new Error(`${m.name} was not moved: ${w.why}`);
    if (w.state === "done") return;
  }
}

/** Only its node can ask where it could go. */
export async function moveDialog(N, m, done) {
  const places = await api(`${N.base}/ha/machines/${m.id}/places`, { method: "POST" });
  if (!places.length) throw new Error("There is no other node in the cluster");
  const first = places.find((p) => p.yes && !p.warnings.length) ?? places.find((p) => p.yes) ?? places[0];
  const choice = select("Move to", "to", places.map((p) => [String(p.id), p.yes ? p.name : `${p.name}: ${p.late ? "not known yet" : "not while it runs"}`]), String(first.id));
  const out = h("div", { class: "fields inner", role: "status" });
  const again = h("label", { class: "check" }, h("input", { type: "checkbox", name: "restart" }), h("span", {}, "Shut it down and start it there"));
  const cut = h("label", { class: "check" }, h("input", { type: "checkbox", name: "cut" }), h("span", {}, `If ${m.name} has not shut down after 90 seconds, cut its power. What it had not written to its disks is lost. Without this, it goes on running where it is`));
  const { form, ok } = openDialog(`Move ${m.name}`, [choice, out, again, cut,
    h("p", { class: "muted" }, "It has no protection while it moves: if its node failed then, it would stay off until that node is back. If the move fails, it goes on where it is.")], "Move", (f) => {
    attempt(moveGuarded(N, m, Number(f.get("to")), f.get("restart") === "on", f.get("cut") === "on").finally(() => done?.()));
  });
  const show = () => {
    const f = new FormData(form), p = places.find((x) => String(x.id) === f.get("to")), other = !p.yes && !p.late && m.could_start_on.includes(p.name);
    again.hidden = !other;
    if (!other) again.querySelector("input").checked = false;
    cut.hidden = !again.querySelector("input").checked;
    if (cut.hidden) cut.querySelector("input").checked = false;
    out.replaceChildren(p.yes ? p.warnings.length ? h("ul", { class: "notes named" }, p.warnings.map((w) => h("li", {}, w))) : h("p", {}, "It goes on running, with a pause of less than a second at the end.") : h("p", { class: "error" }, p.late ? `It is not known yet whether it can be moved there: ${p.why}. Close this and ask again.` : `${p.why}.`), ...(p.people ? [h("p", {}, `Who has a machine is written in each node. ${p.people}.`)] : []));
    ok.disabled = !p.yes && !again.querySelector("input").checked;
  };
  form.addEventListener("input", show);
  show();
}

const howTo = () => guide("Turn on high availability", ["Do it on every node of the cluster. Nothing changes for the machines until you choose which ones start elsewhere.",
  "From then on, a protected machine is ended here within 20 seconds if this service is closed, because another node may be starting it."], [], () => [
  ["Open the configuration and add the service.", EDIT, `[[modules]]\nname = "ha"\ncommand = "oxhive-ha"\nargs = ["serve", "--cluster-dir", "/var/lib/oxhive/cluster"]\nhealth_url = "http://127.0.0.1:8095/healthz"`], RESTART]);
/** What is missing here to have it, with the next step of the way. */
function start(S) {
  if (!onLinux(S)) return off("This node cannot have it", "Machines can only be ended in time on Linux, and without that two nodes could run the same one. Those of this node stay off if it fails, until somebody starts them.");
  const c = S.cluster, few = c?.data && c.data.nodes.length + (c.data.third?.votes ? 1 : 0) < 3, admin = everywhere("administrator", "availability-manage"), to = (path, label) => h("a", { class: "btn", href: `${S.link}${path}` }, label);
  const next = c?.state !== "ok" || few ? to("/cluster", few ? "Open cluster" : "Make a cluster") : admin && btn("How to turn it on…", howTo);
  return off("This node cannot do it yet", "If a node fails, another one can start its machines by itself. It takes a cluster of three nodes, or of two and a third vote in a shared drive or in a witness, storage locations that several of them see, and this service on each one.",
    c?.state !== "ok" ? "The first thing missing is the cluster." : few ? c.data.nodes.length === 2 ? "The cluster has two nodes and no third vote, so nobody can decide when one fails. The page of the cluster says how to have it." : `The cluster has ${plural(c.data.nodes.length, "node")}: alone, nobody can start its machines.` : "The cluster is there. The service is missing.", null, next, to("/storage", "Look at the storage"));
}

export function haPage(S) {
  const title = h("p", { class: "muted" }), notes = h("ul", { class: "notes named" }), out = h("div");
  let d = null, read = 0, shown = "", slow = [], disks = 0;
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
    m.tpm && h("p", {}, "Whoever can read the shared drive can also open what this machine encrypts with its TPM, such as BitLocker."),
    h("p", { class: "muted" }, "In exchange, this node has to stay in contact with the others: this machine is ended here within 20 seconds if this node is cut off, because another one may be starting it."),
    field("Start order", "order", { type: "number", min: 0, max: 1000, value: 0 }),
    h("p", { class: "muted" }, "Those with lower numbers start first."),
  ], "Start it elsewhere", async (f) => { await change(`/ha/machines/${m.id}`, { method: "PUT", body: { order: Number(f.get("order")) } }); draw(true); }, { wide: true });
  const release = (m) => ask(`Keep ${m.name} off if its node fails`, "It keeps running where it is. If its node fails, it stays off until somebody starts it.", "Keep it off",
    async () => { await change(`/ha/machines/${m.id}`, { method: "DELETE" }); draw(true); });

  /** The node that it was on is not heard, and only a person can know whether it still runs there. */
  const elsewhere = (m) => m.left_on != null && everywhere("administrator", "availability-manage") && btn("It no longer runs there…", () => openDialog(`Start ${m.name} on another node`, [
    h("p", {}, `${m.text}.`),
    h("p", {}, "Go on only if you have looked: that node is off, or the machine was stopped on it, and it is not going to run there again."),
    h("p", { class: "error" }, "If it still runs there, two copies write on the same disk at the same time, and what is on it is damaged. A network that fails looks the same from here as a node that is off. If the lock of its disk still works, it does not start while the other one has it open. If not, both go on until that node is back in the cluster. Some seconds later the copy there is paused, and a person has to look at the disk."),
    h("label", { class: "check" }, h("input", { type: "checkbox", name: "off", required: true }), h("span", {}, `I have checked that ${m.name} does not run there`)),
  ], "Start it elsewhere", async () => { await change(`/ha/machines/${m.id}/start-elsewhere`, { method: "POST", body: { node: m.left_on, it_is_off_there: true } }); draw(true); }, { danger: true, wide: true }), "plain");
  const keep = (m) => everywhere("administrator", "availability-manage") && btn("Keep it off instead…", () => release(m), "plain");
  // Only the node that has it can ask where it could go.
  const from = (m) => (d.here[m.id]?.identity === m.identity && d.here[m.id].running ? S : holder(m));
  const go = (m) => {
    const N = everywhere("administrator", "availability-manage") && from(m);
    const b = N && btn("Move…", async () => { b.disabled = true; await attempt(moveDialog(N, m, () => { read = 0; draw(true); })); b.disabled = false; }, "plain");
    return b;
  };
  const waits = (m) => (m.wish?.state === "waiting" ? `Its move to ${d.ha.data.nodes.find((n) => n.id === m.wish.to)?.name ?? "another node"} has not begun${m.wish.why ? `. ${m.wish.why}` : ""}.` : "");
  const call = (m) => waits(m) && everywhere("administrator", "availability-manage") && btn("Cancel its move", () => reload(change(`/ha/machines/${m.id}/move`, { method: "DELETE" })), "plain");
  const acts = (m) => h("div", { class: "tools" }, elsewhere(m) || call(m) || go(m), keep(m)), actsSig = (m) => `${from(m)?.name} ${m.left_on} ${m.left_on != null && m.text} ${waits(m)}`;
  const choose = (m) => everywhere("administrator", "availability-manage") && !d.missing && d.ha.state === "ok" && (m.running ? btn("Start it elsewhere…", () => protect(m), "plain") : h("span", { class: "muted" }, "It has to be running to choose it"));
  const covered = table({
    label: "Machines that start elsewhere", id: (m) => m.id, sort: "elsewhere",
    columns: [
      { id: "name", label: "Machine", value: (m) => m.name, cell: (m) => (d.here[m.id]?.identity === m.identity ? h("a", { href: `${S.link}/vm/${m.id}` }, m.name) : m.name) },
      { id: "elsewhere", label: "If its node failed now", value: (m) => (why(m) ? 0 : 1), sig: (m) => `${why(m)} ${m.could_start_on} ${actsSig(m)} ${stoppedText(m)} ${risk(m)}`,
        cell: (m) => h("div", { class: "alert-text" }, why(m) ? [state("failed", m.left_on != null ? "Waits for a person" : "It would stay off"), !m.undecided && h("small", {}, why(m))] : state("running", `It would start on ${and(m.could_start_on)}`), risk(m) && h("small", {}, `${risk(m)}.`), h("div", { class: "only-narrow" }, waits(m) && h("small", {}, waits(m)), stoppedText(m) && h("small", {}, `${stoppedText(m)}.`), acts(m))) },
      { id: "text", label: "Now", hide: "narrow", value: (m) => m.text, sig: (m) => `${m.text} ${waits(m)} ${stoppedText(m)}`, cell: (m) => h("div", { class: "alert-text" }, m.text, waits(m) && h("small", {}, waits(m)), stoppedText(m) && h("small", {}, `${stoppedText(m)}.`)) },
      { id: "order", label: "Order", num: true, hide: "medium", value: (m) => m.order },
      { id: "act", label: "", hide: "narrow", value: () => 0, sig: actsSig, cell: (m) => acts(m) },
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
  const upkeepSig = (n) => `${n.id === d.ha.data.node} ${n.maintenance} ${n.id in d.ha.data.maintenance} ${d.ha.data.maintenance[n.id]?.waits} ${asked(n)}`;
  /** Whether the one that waits was already asked to shut down, and does not do it. */
  const asked = (n) => { const m = d.ha.data.maintenance[n.id]; return Boolean(m?.restart?.includes(m.waits)); };
  function upkeep(n) {
    if (!everywhere("administrator", "availability-manage")) return null;
    if (n.maintenance || n.id in d.ha.data.maintenance) {
      const end = btn("End maintenance", () => reload(change(`/ha/maintenance/${n.id}`, { method: "DELETE" })), "plain"), waits = d.ha.data.maintenance[n.id]?.waits;
      if (waits == null) return end;
      const name = named(waits);
      if (asked(n)) return h("div", { class: "tools" }, btn("Cut its power…", () => ask(`Cut the power of ${name}?`, `${name} was asked to shut down and has not done it. Its power is cut, as when a computer is unplugged: what it had not written to its disks is lost. Then it starts on another node. If you do nothing, it goes on running and the maintenance waits for it.`, "Cut its power", async () => {
        await change(`/ha/maintenance/${n.id}/restart`, { method: "POST", body: { machine: waits, accept_power_cut: true } });
        draw(true);
      }), "plain"), end);
      return h("div", { class: "tools" }, btn("Shut it down…", () => ask(`Shut down ${name}?`, `${d.ha.data.maintenance[n.id].note}. If you go on, it is shut down and started on another node. If it has not shut down after 90 seconds, it goes on running and you are asked again. If you do nothing, it goes on running and this is tried again.`, "Shut down and start elsewhere", async () => {
        await change(`/ha/maintenance/${n.id}/restart`, { method: "POST", body: { machine: waits } });
        draw(true);
      }), "plain"), end);
    }
    // Only a node can ask its own machines where they could go.
    const b = n.id === d.ha.data.node && btn("Empty for maintenance…", async ({ currentTarget: it }) => { it.disabled = true; await attempt(maintenanceDialog(S, () => { read = 0; draw(true); })); it.disabled = false; }, "plain");
    return b;
  }
  const nodes = table({
    label: "Nodes", id: (n) => n.id, sort: "name",
    columns: [
      { id: "name", label: "Node", value: (n) => n.name },
      { id: "state", label: "State", value: (n) => `${n.alive} ${n.maintenance} ${n.text}`, sig: (n) => `${n.alive} ${n.maintenance} ${n.text} ${JSON.stringify(d.ha.data.maintenance[n.id])} ${d.containers?.length} ${upkeepSig(n)}`, cell: (n) => {
        const m = d.ha.data.maintenance[n.id];
        return h("div", { class: "alert-text" }, m ? state(m.phase === "ready" || m.waits != null ? "paused" : "busy", phase(m, n.id === d.ha.data.node ? d.containers : null)) : n.alive ? state("running", "Working") : state("failed", "Not seen"), h("small", {}, m?.note || n.text), h("div", { class: "only-narrow" }, upkeep(n)));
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
    list.push(...slow);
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
    if (notes.dataset.key !== lines.join("\n")) { notes.dataset.key = lines.join("\n"); redraw(notes, lines.map((l) => h("li", {}, l))); }
    bare.set(here().filter((m) => !isKnown(m)));
    if (kind === "ok") { covered.set(all); nodes.set(d.ha.data.nodes); }
  }

  async function update() {
    if (Date.now() - read < 3000) return;
    read = Date.now();
    try {
      d = await api(`${S.base}/ha`);
      draw();
      if (d.ha.state === "ok" && Date.now() - disks > 15000) {
        disks = Date.now();
        slow = await slowDisks();
        draw();
      }
    } catch (e) {
      title.textContent = "It is not known what would happen if a node failed";
      if (!d) notes.replaceChildren(h("li", {}, e.message));
    }
  }
  return { el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Availability"), title)), notes, out], update };
}
