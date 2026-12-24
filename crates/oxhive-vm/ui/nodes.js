// The nodes managed from here: what is known of each one, where it is in the addresses, and what
// is shown of all of them together. With a single node nothing of this is seen.

import { bytes, duration, h, openDialog, pct, plural, run, select, state } from "./lib.js";
import { alarming } from "./alerts.js";
import { backupsAlert } from "./backups.js";
import { storageProblem } from "./storage.js";
import { meter, table } from "./widgets.js";

const ROLES = { viewer: "Viewer", operator: "Operator", administrator: "Administrator" };
const LOST = { lost: "Not reachable", version: "Another version", bad: "Not understood", waiting: "Connecting" };

/** Where each machine is goes with it, so that nothing can be asked to the wrong node. */
export function adopt(N) {
  const put = (x, more) => Object.defineProperties(x, Object.fromEntries(Object.entries({ home: N, ...more }).map(([k, value]) => [k, { value, configurable: true }])));
  const key = (id) => (N.base ? `${N.name}/${id}` : id);
  for (const v of N.vms) put(v, { url: `${N.base}/vms/${v.id}`, href: `${N.link}/vm/${v.id}`, key: key(v.id) });
  for (const t of N.tasks) put(t, { key: key(t.id) });
  for (const b of N.backups.items) put(b, { url: `${N.base}/backups/${b.id}` });
}

let own = null, blank = null, all = [];
const far = new Map();

export const fleet = {
  /** `S` is the state of this node, and `make` gives an empty one. */
  begin(S, make) { [own, blank] = [S, make]; },
  forget() { far.clear(); all = []; },
  /** This node first, then the others by name. */
  list: () => [own, ...far.values()],
  several: () => far.size > 0,
  byName: (name) => [...far.values()].find((N) => N.name === name),
  /** Also this one, by what identifies it. */
  find: (fingerprint) => (fingerprint && fingerprint === own.nodes.fingerprint ? own : far.get(fingerprint)),
  about: (fingerprint) => all.find((n) => n.fingerprint === fingerprint),
  vms: () => fleet.list().flatMap((N) => N.vms),
  tasks: () => (far.size ? fleet.list().flatMap((N) => N.tasks).sort((a, b) => b.started - a.started || b.id - a.id) : own.tasks),

  /** Takes what the server knows of all of them. Tells whether the list of nodes changed. */
  update(nodes) {
    own.name = own.node.hostname ?? "This node";
    all = nodes;
    const names = () => [...far.values()].map((N) => N.name).join("/"), before = names(), seen = new Map(far);
    far.clear();
    for (const n of nodes.filter((x) => x.managed)) {
      const N = seen.get(n.fingerprint) ?? { ...blank(), base: `/at/${n.fingerprint}`, read: 0 };
      far.set(n.fingerprint, N);
      Object.assign(N, { name: n.name, link: `#/node/${n.name}`, home: `#/node/${n.name}`, state: n.state, message: n.message, limit: n.role ?? "viewer", at: n.age === null ? null : Date.now() - n.age * 1000 });
      // Its own page may have read something newer.
      if (N.at > N.read) for (const k of ["node", "vms", "tasks", "history"]) N[k] = n[k] ?? N[k];
      if (!N.nodes.fingerprint && n.nodes?.nodes && n.nodes.moves) N.nodes = n.nodes;
      if (!N.storage.length && n.storage) N.storage = n.storage;
      N.health = { storage: n.storage ?? [], alerts: n.alerts, modules: n.modules, backups: n.backups, nodes: n.nodes };
      adopt(N);
    }
    return before !== names();
  },
};

const ago = (N) => { const s = (Date.now() - N.at) / 1000; return `${s < 60 ? "< 1m" : duration(s).replace(/ \d+s$/, "")} ago`; };
export const reached = (N) => N.state === "ok";
/** What a machine was the last time, when its node does not answer. */
export const lastSeen = (v, name) => `was ${name} ${ago(v.home)}`;
export const nodeState = (N) => (reached(N) ? state("running", "Reachable") : state(N.state === "waiting" ? "busy" : "unknown", LOST[N.state] ?? "Not reachable"));

/** What needs somebody, in few words. Null while it is not known. */
function troubles(N) {
  const d = N.base ? N.health : N;
  if (!d.alerts || !d.modules || !d.backups) return null;
  // It comes from another node: whatever it is, it does not break the page.
  try {
    const loud = d.alerts.state === "ok" ? d.alerts.data.alerts.filter((a) => !a.silenced_until).length : 0;
    return [
      loud > 0 && [plural(loud, "alert"), "/alerts"],
      !loud && alarming(d.alerts) && [d.alerts.state === "absent" ? "Nobody watching" : "Alerts not working", "/alerts"],
      backupsAlert(d.backups) && ["Backups", "/backups"],
      storageProblem(d) && ["Storage", "/storage"],
      N.node?.audit_failing === true && ["Audit log not written", "/audit"],
      (d.modules.state === "error" || d.modules.data?.modules.some((m) => m.state === "failed")) && ["Modules", "/modules"],
      d.nodes?.moves?.some((m) => m.decide) && ["Migration not settled", ""],
    ].filter(Boolean);
  } catch { return null; }
}
function health(N) {
  const list = reached(N) ? troubles(N) : null;
  if (!list) return h("span", { class: "muted" }, "Not known");
  if (!list.length) return state("running", "Nothing wrong");
  return h("span", { class: "state failed" }, h("span", {}, list.flatMap(([text, path], i) => [i ? ", " : null, h("a", { href: path ? `${N.link}${path}` : N.base ? N.home : "#/nodes" }, text)])));
}

/** One line for each node, for the page that shows them together. */
export function nodesTable() {
  const running = (N) => N.vms.filter((v) => v.status === "running").length;
  const load = (N) => (reached(N) ? N.node : null);
  const share = (n) => (n.memory_used / Math.max(1, n.memory_total)) * 100;
  const list = table({
    label: "Nodes", id: (N) => N.base || "this",
    columns: [
      { id: "name", label: "Node", value: (N) => N.name, cell: (N) => [h("a", { href: N.home }, N.name), !N.base && h("span", { class: "muted" }, " this node")] },
      { id: "state", label: "State", value: (N) => LOST[N.state] ?? "Reachable", sig: (N) => `${N.state} ${N.message} ${N.at && !reached(N) ? ago(N) : ""}`,
        cell: (N) => [nodeState(N), !reached(N) && N.at && h("span", { class: "muted", title: N.message }, ` seen ${ago(N)}`)] },
      { id: "vms", label: "Machines", hide: "narrow", value: (N) => N.vms.length, sig: (N) => `${N.state} ${running(N)} ${N.vms.length}`, cell: (N) => (reached(N) ? `${running(N)} of ${N.vms.length} running` : N.at ? h("span", { class: "muted" }, plural(N.vms.length, "machine")) : "") },
      { id: "cpu", label: "Processor", hide: "narrow", value: (N) => load(N)?.cpu_percent ?? -1, sig: (N) => (load(N) ? `${Math.round(load(N).cpu_percent)} ${load(N).cores}` : ""), cell: (N) => (load(N) ? `${pct(load(N).cpu_percent)} of ${plural(load(N).cores, "core")}` : "") },
      { id: "memory", label: "Memory", hide: "medium", value: (N) => (load(N) ? share(load(N)) : -1), sig: (N) => (load(N) ? Math.round(share(load(N))) : ""), cell: (N) => (load(N) ? h("span", { class: "use" }, h("span", {}, `${bytes(load(N).memory_used)} of ${bytes(load(N).memory_total)}`), meter(share(load(N)))) : "") },
      { id: "health", label: "Health", value: (N) => troubles(N)?.length ?? 9, sig: (N) => `${N.state} ${JSON.stringify(troubles(N))}`, cell: health },
      { id: "version", label: "Version", hide: "wide", value: (N) => N.node?.version ?? "" },
    ],
    empty: () => h("p", {}, "No nodes"),
  });
  return { el: list.el, update: () => list.set(fleet.list()) };
}

/** Above the pages of another node: which one it is and whether what is seen is of now. */
export function whereabouts() {
  const el = h("div", { class: "where", hidden: true, role: "status" });
  let key = "";
  return { el, update(N) {
    el.hidden = !N?.base;
    const now = N?.base ? `${N.name} ${N.state} ${N.message} ${N.limit} ${N.at && !reached(N) ? ago(N) : ""}` : "";
    if (now === key) return;
    key = now;
    if (!now) return;
    el.classList.toggle("stale", !reached(N));
    el.replaceChildren(h("a", { href: N.home }, N.name), h("span", {}, reached(N) ? `${ROLES[N.limit] ?? "Viewer"} access from this node`
      : `${N.message ?? "Connecting"}.${N.at ? ` Last known state, from ${ago(N)}.` : ""}`));
  } };
}

/** For the address of a node that is not known, or of which nothing is known yet. */
export function waitingPage(name, retry) {
  const text = h("p", { class: "muted" }, "Connecting"), since = Date.now();
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, name), text))],
    update() {
      const N = fleet.byName(name);
      if (N?.node && N.history) retry();
      else if (N) text.textContent = N.message ?? "Connecting";
      else if (Date.now() - since > 3000) text.textContent = "No node with this name is managed from here. Paired nodes shows which ones can be.";
    },
  };
}

// ---- After a migration ----

/** Where a machine that is no longer in `S` went: { name, node }, or null if it was not moved. */
export function whereItWent(S, id, last) {
  const m = last?.migration, told = S.tasks.find((t) => t.vm === id && t.action === "migrate" && t.state === "ok")?.message;
  const name = (m && ["copying", "handed-over", "moved"].includes(m.stage) ? m.node : null) ?? /^Now on ([A-Za-z0-9._-]+?)(?:\. |$)/.exec(told ?? "")?.[1];
  if (!name) return null;
  // Each node has its own names for the others.
  const node = fleet.find(S.nodes.nodes.find((n) => n.name === name)?.fingerprint);
  return { name: node?.name ?? name, node };
}

// ---- Who manages this node ----

export const manageLabel = (n) => (n.manage ? ROLES[n.manage] : "No");
export const managedState = (n) => {
  const a = fleet.about(n.fingerprint), quiet = (text) => h("span", { class: "muted" }, text);
  if (!n.address || !a) return quiet("No address");
  if (a.state === "denied") return quiet("Not allowed there");
  return a.state === "ok" ? ROLES[a.role] ?? "Viewer" : h("span", { title: a.message }, nodeState(a));
};
export const editManager = (n) => openDialog(`What ${n.name} may do here`, [
  select("Manage this node", "role", [["", "No"], ["viewer", "As a viewer"], ["operator", "As an operator"], ["administrator", "As an administrator"]], n.manage ?? ""),
  h("p", {}, `Whoever uses the web interface of ${n.name} may then use this node too, with their own role there and never beyond this one. What they do is recorded here as name@${n.name}.`),
  h("p", { class: "muted" }, "This node trusts the other one about who they are. Whoever took that node over could do here all that this allows, so give no more than is needed. Users, API tokens, paired nodes and the keys of the backups stay out of reach. It can be withdrawn at any time, and it applies at once."),
], "Save", (f) => run(`/nodes/${n.fingerprint}/manage`, { method: "PUT", body: { role: f.get("role") || null } }), { wide: true });
