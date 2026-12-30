// The nodes managed from here: what is known of each one, where it is in the addresses, and what
// is shown of all of them together. With a single node nothing of this is seen.

import { attempt, duration, h, openDialog, pct, plural, redraw, run, select, state, usedOf } from "./lib.js";
import { problems, signsOf } from "./signs.js";
import { everywhere, limitTo } from "./users.js";
import { menuButton, meter, table } from "./widgets.js";
import { emptying, loadHa, maintenanceAction } from "./ha.js";
import { emptyNode } from "./empty.js";
import { powerActions } from "./power.js";

const ROLES = { viewer: "Viewer", operator: "Operator", administrator: "Administrator" };
const LOST = { lost: "Not reachable", version: "Another version", bad: "Not understood", waiting: "Connecting" };

/** Where each machine is goes with it, so that nothing can be asked to the wrong node. */
export function adopt(N) {
  const put = (x, more) => Object.defineProperties(x, Object.fromEntries(Object.entries({ home: N, ...more }).map(([k, value]) => [k, { value, configurable: true }])));
  const key = (id) => (N.base ? `${N.name}/${id}` : id);
  for (const v of N.vms) put(v, { url: `${N.base}/vms/${v.id}`, href: `${N.link}/vm/${v.id}`, key: key(v.id) });
  // Older versions gave some numbers twice.
  for (const t of N.tasks) put(t, { key: `${key(t.id)} ${t.started}`, href: `${N.link}/tasks/${t.id}` });
  for (const b of N.backups.items) put(b, { url: `${N.base}/backups/${b.id}` });
}

let own = null, blank = null, all = [];
const far = new Map();

export const fleet = {
  /** `S` is the state of this node, and `make` gives an empty one. */
  begin(S, make) { [own, blank] = [S, make]; },
  forget() { far.clear(); all = []; },
  own: () => own,
  /** This node first, then the others by name. */
  list: () => [own, ...far.values()],
  several: () => far.size > 0,
  byName: (name) => [...far.values()].find((N) => N.name === name),
  /** Also this one, by what identifies it. */
  find: (fingerprint) => (fingerprint && fingerprint === own.nodes.fingerprint ? own : far.get(fingerprint)),
  about: (fingerprint) => all.find((n) => n.fingerprint === fingerprint),
  vms: () => fleet.list().flatMap((N) => N.vms),
  /** And the containers, which have their tags beside their settings. */
  guests: () => fleet.list().flatMap((N) => [...N.vms, ...(N.containers?.data ?? [])]),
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
      if (N.at > N.read) for (const k of ["node", "vms", "tasks"]) N[k] = n[k] ?? N[k];
      if (!N.nodes.fingerprint && n.nodes?.nodes && n.nodes.moves) N.nodes = n.nodes;
      if (!N.storage.length && n.storage) N.storage = n.storage;
      N.health = { storage: n.storage ?? [], alerts: n.alerts, modules: n.modules, backups: n.backups, nodes: n.nodes };
      adopt(N);
    }
    return before !== names();
  },
};

const WHY = "An NFS server knows them by that name: with the drive mounted in both, a running machine can stop writing, and its disk can be opened twice";
/** Servers with the same host name, before any of them has an NFS drive. Of one that is only paired, what is known is the name
 * that somebody wrote, which is usually that one. */
export function namesakes() {
  const own = fleet.own(), known = fleet.list().filter((N) => N.node?.hostname), out = [];
  const label = (N) => (N === own ? "this node" : N.name), apart = (a, b) => a.node.nfs?.own && b.node.nfs?.own && a.node.nfs.own !== b.node.nfs.own;
  known.forEach((a, i) => { for (const b of known.slice(i + 1)) if (sameName(a.node.hostname, b.node.hostname) && !apart(a, b)) out.push(`Two servers are called the same, ${a.node.hostname}: ${label(a)} and ${label(b)}. Give one another name before connecting an NFS drive in both. ${WHY}`); });
  for (const p of own.nodes.nodes ?? []) if (!fleet.find(p.fingerprint)?.node && sameName(p.name, own.node.hostname)) out.push(mayBeSame(p.name));
  return out;
}
const sameName = (a, b) => Boolean(a && b) && a.toLowerCase() === b.toLowerCase();
const mayBeSame = (name) => `This node is called ${name} too. If it is the host name of both servers, give one another name before connecting an NFS drive in both. ${WHY}`;
/** What to say when a node is going to be paired with that name. */
export const nameWarning = (name) => (sameName(name.trim(), own.node.hostname) ? mayBeSame(name.trim()) : "");

const ago = (N) => { const s = (Date.now() - N.at) / 1000; return `${s < 60 ? "< 1m" : duration(s).replace(/ \d+s$/, "")} ago`; };
export const reached = (N) => N.state === "ok";
/** What a machine was the last time, when its node does not answer. */
export const lastSeen = (v, name) => `was ${name} ${ago(v.home)}`;
export const nodeState = (N) => (reached(N) ? state("running", "Reachable") : state(N.state === "waiting" ? "busy" : "unknown", LOST[N.state] ?? "Not reachable"));

function health(N) {
  const list = signsOf(N);
  if (!reached(N) || !list) return h("span", { class: "muted" }, "Not known");
  const mine = problems(list);
  if (!mine.length) return state("running", "No problems found");
  return h("span", { class: `state ${mine.some((s) => s.level === "bad") ? "failed" : "warn"}` }, mine.length === 1 ? h("span", { class: "cut", title: mine[0].title }, mine[0].title) : `${mine.length} problems`);
}

/** One line for each node that is known: this one, those managed from here and those only paired.
 * `menu` gives what can be done with a paired one. */
/** Without high availability nobody empties it by itself, but its machines can be moved all the same. */
const emptied = (N) => { const a = maintenanceAction(N); return a.why && hasOthers(N) ? { label: "Move its machines away…", icon: "exit", run: () => attempt(emptyNode(N)) } : a; };
const hasOthers = (N) => fleet.several() || N.nodes?.nodes?.length > 0;
export function nodesTable(nodes, menu) {
  let paired = nodes.nodes;
  const running = (N) => N.vms.filter((v) => v.status === "running").length;
  /** Whoever shuts it down also stops these. */
  const boxes = (N) => { const all = N.containers?.state === "ok" ? N.containers.data : []; return all.length ? `${all.filter((c) => c.state !== "stopped").length} of ${plural(all.length, "container")} running` : ""; };
  const load = (x) => (x.N && reached(x.N) ? x.N.node : null), use = (percent, text) => h("span", { class: "use fixed" }, h("span", {}, text), meter(percent));
  const share = (n) => (n.memory_used / Math.max(1, n.memory_total)) * 100, quiet = (text, title) => h("span", { class: "muted", title }, text);
  const rows = () => [{ id: "this", name: fleet.own().name, N: fleet.own(), here: true }, ...paired.map((p) => ({ id: p.fingerprint, name: p.name, p, a: fleet.about(p.fingerprint), N: fleet.find(p.fingerprint) }))];
  const acts = (x) => [x.N && { label: "Open", icon: "open", run: () => { location.hash = x.here ? "#/local" : x.N.home; } }, x.N && reached(x.N) && limitTo(x.N.limit, () => everywhere("administrator", "availability-manage")) && emptied(x.N), ...(x.N && reached(x.N) ? powerActions(x.N) : []), null, ...(x.p ? menu(x.p) : [])].filter((i, k) => i || (x.p && i === null));
  const list = table({
    label: "Nodes", id: (x) => x.id, menu: acts,
    columns: [
      { id: "name", label: "Node", value: (x) => x.name, sig: (x) => `${x.name} ${Boolean(x.N)} ${x.p?.address}`, cell: (x) => [x.N ? h("a", { class: "name", href: x.here ? "#/local" : x.N.home }, x.name) : x.name, h("small", {}, x.here ? "This node" : x.p.address ?? "Only sends machines here")] },
      { id: "state", label: "State", value: (x) => (x.N ? LOST[x.N.state] ?? "Reachable" : "Paired"), sig: (x) => `${x.N && emptying(x.N)} ${x.N?.state} ${x.N?.message} ${x.a?.state} ${x.a?.message} ${x.N?.at && !reached(x.N) ? ago(x.N) : ""}`,
        cell: (x) => (x.N ? [reached(x.N) && emptying(x.N) ? state("paused", emptying(x.N)) : nodeState(x.N), !reached(x.N) && x.N.at && h("small", { title: x.N.message }, `seen ${ago(x.N)}`)] : !x.p.address ? quiet("No address") : x.a?.state === "denied" ? [state("stopped", "Paired"), h("small", {}, "Does not let itself be managed from here")] : x.a ? nodeState(x.a) : quiet("Not known")) },
      { id: "vms", label: "Machines", hide: "narrow", value: (x) => x.N?.vms.length ?? -1, sig: (x) => (x.N ? `${x.N.state} ${running(x.N)} ${x.N.vms.length} ${boxes(x.N)}` : ""), cell: (x) => (!x.N ? "" : reached(x.N) ? [`${running(x.N)} of ${x.N.vms.length} running`, boxes(x.N) && h("small", {}, boxes(x.N))] : x.N.at ? quiet(plural(x.N.vms.length, "machine")) : "") },
      { id: "cpu", label: "Processor", hide: "medium", value: (x) => load(x)?.cpu_percent ?? -1, sig: (x) => (load(x) ? `${Math.round(load(x).cpu_percent)} ${load(x).cores}` : ""), cell: (x) => (load(x) ? use(load(x).cpu_percent, `${pct(load(x).cpu_percent)} of ${plural(load(x).cores, "core")}`) : "") },
      { id: "memory", label: "Memory", hide: "medium", value: (x) => (load(x) ? share(load(x)) : -1), sig: (x) => (load(x) ? Math.round(share(load(x))) : ""), cell: (x) => (load(x) ? use(share(load(x)), usedOf(load(x).memory_used, load(x).memory_total)) : "") },
      { id: "health", label: "Health", hide: "narrow", value: (x) => (x.N && signsOf(x.N)?.length) ?? 99, sig: (x) => (x.N ? `${x.N.state} ${signsOf(x.N)?.map((s) => s.title)}` : ""), cell: (x) => (x.N ? health(x.N) : "") },
      { id: "role", label: "Allowed", hide: "wide", value: (x) => `${x.a?.role} ${x.p?.manage}`, sig: (x) => `${x.a?.state} ${x.a?.role} ${x.p?.manage}`, cell: (x) => (x.here ? "" : [x.a?.state === "ok" ? `You there: ${ROLES[x.a.role] ?? "Viewer"}` : "You there: nothing", h("small", {}, `It here: ${x.p.manage ? ROLES[x.p.manage] : "only moves machines"}`)]) },
      { id: "more", label: "", value: () => 0, sig: (x) => JSON.stringify([x.p, Boolean(x.N)]), cell: (x) => menuButton(() => acts(rows().find((r) => r.id === x.id) ?? x), `Actions for ${x.name}`) },
    ],
    empty: () => h("p", {}, "No nodes"),
  });
  return { el: list.el, update(now) {
    paired = now.nodes;
    // The page of a node reads its own; here they are all.
    for (const N of fleet.list()) if (reached(N) && Date.now() - (N.loaded?.["/availability"] ?? 0) > 20000 && limitTo(N.limit, () => everywhere())) { (N.loaded ??= {})["/availability"] = Date.now(); loadHa(N); }
    list.set(rows());
  } };
}

/** Above a page about one node, when there are several: which one, with the choice of another, and
 * whether what is seen is of now. */
export function whereabouts() {
  const text = h("span"), choice = h("select", { "aria-label": "Node", onchange: () => { location.hash = choice.value; } }), name = h("a"), el = h("div", { class: "where", hidden: true, role: "status" }, h("span", { class: "muted" }, "Node"), choice, name, text);
  let key = "";
  return { el, update(N, p) {
    const own = p && !p.fleet, list = fleet.list();
    el.hidden = !N || !fleet.several() || (!own && !N.base);
    const now = el.hidden ? "" : `${p?.path} ${list.map((x) => x.name)} ${N.name} ${N.state} ${N.message} ${N.limit} ${N.at && !reached(N) ? ago(N) : ""}`;
    if (now === key) return;
    key = now;
    if (!now) return;
    el.classList.toggle("stale", !reached(N));
    choice.hidden = !own;
    name.hidden = own;
    name.textContent = N.name;
    name.href = N.home;
    if (own) {
      redraw(choice, list.map((x) => h("option", { value: `${x.link}${p.path}` }, `${x.name}${reached(x) ? "" : " (not reachable)"}`)));
      choice.value = `${N.link}${p.path}`;
    }
    text.textContent = !reached(N) ? `${N.message ?? "Connecting"}.${N.at ? ` Last known state, from ${ago(N)}.` : ""}` : N.base ? `You have ${ROLES[N.limit] ?? "Viewer"} access to it from here` : "The one that serves this page";
  } };
}

/** For the address of a node that is not known, or of which nothing is known yet. */
export function waitingPage(name, retry) {
  const text = h("p", { class: "muted" }, "Connecting"), since = Date.now();
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, name), text))],
    update() {
      const N = fleet.byName(name);
      if (N?.node) retry();
      else if (N) text.textContent = N.message ?? "Connecting";
      else if (Date.now() - since > 3000) text.textContent = "No node with this name is managed from here. Nodes shows which ones can be.";
    },
  };
}

// ---- After a migration ----

/** The page of the machine in another node, supposing that it answers at the port of this one. The node says where the others receive
 * machines and not where their page is, so nothing is supposed from a page that is only for its own computer. */
function pageThere(peer, id) {
  const host = /^(.+):\d+$/.exec(peer?.address ?? "")?.[1];
  if (!host || location.protocol !== "https:" || /^(localhost|127\.|\[?::1)/.test(location.hostname)) return null;
  try { return new URL(`https://${host}${location.port && `:${location.port}`}/#/vm/${id}`).href; } catch { return null; }
}
/** Where a machine that is no longer in `S` went: { name, node, how, page }, or null if it was not moved. `how` is what its task said of it. */
export function whereItWent(S, id, last) {
  const m = last?.migration, told = S.tasks.find((t) => t.vm === id && t.action === "migrate" && t.state === "ok")?.message;
  const name = (m && ["copying", "handed-over", "moved"].includes(m.stage) ? m.node : null) ?? /^Now on ([A-Za-z0-9._-]+?)(?:\. |$)/.exec(told ?? "")?.[1];
  if (!name) return null;
  // Each node has its own names for the others.
  const peer = S.nodes.nodes.find((n) => n.name === name), node = fleet.find(peer?.fingerprint);
  return { name: node?.name ?? name, node, how: /^Now on [A-Za-z0-9._-]+?\. (.+)$/s.exec(told ?? "")?.[1] ?? "", page: pageThere(peer, id) };
}

// ---- Who manages this node ----

export const editManager = (n) => openDialog(`What ${n.name} may do here`, [
  select("Manage this node", "role", [["", "No"], ["viewer", "As a viewer"], ["operator", "As an operator"], ["administrator", "As an administrator"]], n.manage ?? ""),
  h("p", {}, `Whoever uses the web interface of ${n.name} may then use this node too, with their own role there and never beyond this one. What they do is recorded here as name@${n.name}.`),
  h("p", { class: "muted" }, "This node trusts the other one about who they are. Whoever took that node over could do here all that this allows, so give no more than is needed. Users, API tokens, paired nodes and the keys of the backups stay out of reach. It can be withdrawn at any time, and it applies at once."),
], "Save", (f) => run(`/nodes/${n.fingerprint}/manage`, { method: "PUT", body: { role: f.get("role") || null } }), { wide: true });
