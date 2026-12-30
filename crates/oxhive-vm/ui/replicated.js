// Locations kept in several nodes: how safe each disk is, what each node gives, and creating them.

import { api, ask, attempt, btn, bytes, date, duration, field, h, openDialog, plural, run, select, state } from "./lib.js";
import { everywhere } from "./users.js";
import { menuButton, meter, table } from "./widgets.js";

const PORT = 14793;
const SAFETY = { complete: ["running", "Complete"], rebuilding: ["busy", "Rebuilding"], at_risk: ["failed", "At risk"], stopped: ["failed", "Stopped"], unknown: ["unknown", "Checking"] };
const safety = (s) => SAFETY[s] ?? SAFETY.unknown;

/** In words, one of the ways of keeping a disk that the location gives. */
export const keeping = (c) => `${plural(c.copies, "copy", "copies")}, ${c.failures ? `any ${c.failures === 1 ? "one node" : `${c.failures} nodes`} can fail` : c.copies > 1 ? "stops while a node is away" : "no protection"}`;

/** What a person should know without looking for it. */
export function replicatedSigns(S) {
  return S.storage.filter((l) => l.several).flatMap((l) => {
    const s = l.several, gone = s.away ?? [], away = gone.length ? `${gone.join(", ")} ${gone.length === 1 ? "does" : "do"} not answer. ` : "";
    const say = (level, title, detail) => [{ key: `replicated:${l.name}`, path: "/storage", level, title, detail: `${away}${detail}`, ...(everywhere() && { act: { label: "Open storage", href: `${S.link}/storage` } }) }];
    if (s.forgotten) return say("bad", `A disk in ${l.name} is stopped and waits for you`, "One node holds newer data that the others have forgotten. You have to decide whether to go on without it.");
    // Unless something is worse now.
    if (s.aside && !["stopped", "at_risk"].includes(s.health)) return say("warn", `Data of a disk in ${l.name} is put aside`, `${bytes(s.aside)} whose last version was lost. The disk does not use it: save it if you need it, and discard it.`);
    if (s.health === "stopped") return say("bad", `Disks in ${l.name} are stopped`, "Their machines wait, without losing anything, until enough nodes come back.");
    if (s.health === "at_risk") return say("bad", `Disks in ${l.name} are at risk`, "They work, but if another node fails now they stop or are lost.");
    if (s.health === "rebuilding") return say("warn", `Disks in ${l.name} are being completed`, "They work. They are completed by themselves.");
    return away ? say("warn", `${l.name} has nodes that do not answer`, "The disks work with the others.") : [];
  });
}

// ---- Which nodes ----

/** This node and the paired ones: their drives, and how the others find them. What a node does not
 * let us see is said beside its name. */
async function candidates(S) {
  const [mine, V] = await Promise.all([api(`${S.base}/nodes`), api(`${S.base}/storage/replicated`)]);
  if (!V.running) throw new Error(`${V.problem}. It starts with Oxhive: if it goes on like this, its log says why`);
  const peers = mine.nodes ?? [];
  const nodes = await Promise.all([{ name: V.node.name, fingerprint: mine.fingerprint, me: true }, ...peers].map(async (n) => {
    const base = n.me ? S.base : `/at/${n.fingerprint}`, limit = { signal: AbortSignal.timeout(15000) };
    try {
      const [knows, drives, store] = n.me ? [mine, await api(`${base}/storage`), V] : await Promise.all([api(`${base}/nodes`, limit), api(`${base}/storage`, limit), api(`${base}/storage/replicated`, limit)]);
      const why = store.running ? null : "its service of replicated disks is not running";
      return { ...n, base, why, knows: knows.nodes ?? [], drives: drives.filter((l) => l.ready && !l.pool && !l.replicated && l.free !== undefined) };
    } catch (e) {
      return { ...n, base, knows: [], drives: [], why: e.status === 403 ? "it does not let this node administer it" : e.status === 404 ? "its version of Oxhive is older" : "it does not answer" };
    }
  }));
  // Where the rest reach each one: what is written in those that are paired with it.
  for (const n of nodes) {
    const seen = nodes.flatMap((o) => o.knows.filter((k) => k.fingerprint === n.fingerprint && k.address).map((k) => k.address));
    n.host = (n.address ?? seen[0] ?? "").replace(/:\d+$/, "");
  }
  return nodes;
}

const free = (n) => Math.max(0, ...n.drives.map((l) => l.free));
/** One choice for each node: on which drive, or only its vote. */
function part(n, i, value) {
  const el = select(n.name, `part${i}`, [["", n.why ? `Not possible: ${n.why}` : "Not used"], ...(n.why ? [] : [
    ...n.drives.map((l) => [`on ${l.name ?? ""}`, `Copies on ${l.name ?? "the data folder"}, ${bytes(l.free)} free`]), ["vote", "Only votes, keeps no data"]])], n.why ? "" : value);
  el.querySelector("select").disabled = Boolean(n.why);
  return el;
}
const readPart = (n, v) => v && { n, witness: v === "vote", location: v === "vote" ? null : v.slice(3) || null };

/** What can be chosen with these nodes. */
function levels(parts) {
  const data = parts.filter((p) => !p.witness).length, all = parts.length;
  return [2, 1, 0].flatMap((failures) => {
    const copies = Math.min(2 * failures + 1, data);
    if (!failures) return data ? [{ copies: Math.min(2, data), failures }] : [];
    return copies > failures && copies + 1 >= 2 * failures + 1 && all >= 2 * failures + 1 ? [{ copies, failures }] : [];
  });
}

/** Every node talks with all the others. */
function strangers(nodes) {
  const pairs = nodes.flatMap((a, i) => nodes.slice(i + 1).filter((b) => ![[a, b], [b, a]].every(([x, y]) => x.knows.some((k) => k.fingerprint === y.fingerprint))).map((b) => `${a.name} and ${b.name}`));
  if (pairs.length) throw new Error(`Every node has to be paired with the others, in both directions. Missing: ${pairs.join("; ")}`);
  const lost = nodes.filter((n) => nodes.length > 1 && !n.host).map((n) => n.name);
  if (lost.length) throw new Error(`Nobody has written the address of ${lost.join(", ")}: add it in Paired nodes`);
}
const member = (slot, p, more) => ({ slot, fingerprint: p.n.fingerprint, name: p.n.name, address: `${p.n.host || "127.0.0.1"}:${PORT}`, witness: p.witness, replaced: false, ...more });

/** Each node writes it down on its own. The ones that did not are said by name. */
async function tell(S, pool, who, capacity_mib) {
  const failed = [];
  for (const { n, location } of who) {
    try { await run(`${n.base}/storage/replicated`, { method: "POST", body: { ...pool, location, capacity_mib } }); } catch (e) { failed.push(`${n.name}: ${e.message}`); }
  }
  if (failed.length) throw new Error(`Not every node could do it. ${failed.join(". ")}. Correct it and try again: the ones that did it are not affected`);
}

const GIB = 2 ** 30, ADMIN = "It needs an administrator of everything, from the page of this node";
export async function createReplicated(S, done = () => {}) {
  const nodes = await candidates(S);
  // The same one if it has to be tried again: some nodes may have it.
  const id = [...crypto.getRandomValues(new Uint8Array(6))].map((b) => b.toString(16).padStart(2, "0")).join("");
  const parts = nodes.map((n, i) => {
    const best = [...n.drives].sort((a, b) => b.free - a.free)[0];
    return part(n, i, !best ? "" : i < 3 ? `on ${best.name ?? ""}` : "");
  });
  const size = field("Space on each node", "size", { type: "number", min: 1 }, "GiB");
  const about = h("p", { class: "muted" });
  const survive = h("div", {});
  const chosen = () => nodes.map((n, i) => readPart(n, parts[i].querySelector("select").value)).filter(Boolean);
  let touched = false;
  const show = () => {
    const now = chosen(), all = levels(now), old = survive.querySelector("select")?.value;
    const text = (c) => (c.failures ? `Any ${c.failures === 1 ? "node" : `${c.failures} nodes`}, with ${plural(c.copies, "copy", "copies")}` : c.copies > 1 ? "None: disks stop while a node is away, with 2 copies" : "None: there is only one copy");
    survive.replaceChildren(select("Nodes that can fail", "failures", all.map((c) => [c.failures, text(c)]), all.some((c) => String(c.failures) === old) ? old : all.find((c) => c.failures < 2)?.failures));
    const data = now.filter((p) => !p.witness), input = size.querySelector("input");
    const least = Math.min(...data.map((p) => p.n.drives.find((l) => (l.name ?? null) === p.location)?.free ?? 0));
    if (!touched) input.value = data.length ? Math.max(1, Math.floor((least / GIB) * 0.8)) : "";
    const c = all.find((x) => String(x.failures) === survive.querySelector("select").value);
    const room = c && (Number(input.value) * data.length) / c.copies / 2.5;
    about.textContent = !c ? "Choose at least one node that keeps copies." : now.length === 2 && data.length === 2
      ? "With two nodes, neither can know whether the other one died or only the cable did, so the disks stop. A third one that only votes solves it, and any small computer will do."
      : `About ${bytes(room * GIB)} for what the machines write. The rest is for the copies and for changes that are not tidied up yet.`;
  };
  size.addEventListener("input", () => { touched = true; show(); });
  parts.forEach((p) => p.addEventListener("change", show));
  survive.addEventListener("change", show);
  show();
  openDialog("New replicated location", [
    h("p", { class: "muted" }, "Each disk is kept on several nodes at once, and its machine can start on another one if its own fails."),
    field("Name", "name", { maxlength: 32, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore", autocomplete: "off", value: S.storage.some((l) => l.name === "replicated") ? "" : "replicated" }),
    parts, nodes.length < 2 && h("p", {}, "There are no paired nodes. ", h("a", { href: "#/nodes", onclick: (e) => e.target.closest("dialog").close() }, "Pair another one"), " to keep copies on it."),
    size, survive, about,
  ], "Create", async (f) => {
    const now = chosen();
    if (!levels(now).length) throw new Error("Choose at least one node that keeps copies");
    strangers(now.map((p) => p.n));
    const pool = { id, name: f.get("name"), rev: 1, failures: Number(f.get("failures")), members: now.map((p, i) => member(i + 1, p)) };
    try { await tell(S, pool, now, Number(f.get("size")) * 1024); } finally { done(); }
  }, { wide: true });
}

/** Adding a node, or putting one in the place of another that will not come back. */
async function joinNode(S, l, gone, done) {
  const all = await candidates(S), nodes = all.filter((n) => !n.why && !l.members.some((m) => m.fingerprint === n.fingerprint));
  if (!nodes.length) throw new Error("There is no other paired node that can take part");
  const drives = (n) => (gone?.witness ? [] : n.drives.map((d) => [`${n.fingerprint} on ${d.name ?? ""}`, `${n.name}, copies on ${d.name ?? "the data folder"}, ${bytes(d.free)} free`]));
  const votes = (n) => (gone && !gone.witness ? [] : [[`${n.fingerprint} vote`, `${n.name}, only votes`]]);
  const options = nodes.flatMap((n) => [...drives(n), ...votes(n)]);
  openDialog(gone ? `Replace ${gone.name} in ${l.name}` : `Add a node to ${l.name}`, [
    h("p", { class: gone ? "" : "muted" }, gone ? `The new node takes the place of ${gone.name} and gets its copies from the others. ${gone.name} can never come back to this location: do it only if it is lost for good.`
      : "New disks can use it. The ones that exist stay where they are: to spread one again, move it to another location and back."),
    select("New node", "node", options, options[0]?.[0]),
    !gone?.witness && field("Space on it", "size", { type: "number", min: 1, value: Math.round(l.capacity_mib / 1024) }, "GiB"),
  ], gone ? "Replace" : "Add", async (f) => {
    const [fingerprint, ...rest] = f.get("node").split(" "), n = nodes.find((x) => x.fingerprint === fingerprint), p = readPart(n, rest.join(" "));
    const stay = l.members.filter((m) => m !== gone).map((m) => all.find((x) => x.fingerprint === m.fingerprint)).filter((x) => x && !x.why);
    strangers([n, ...stay]);
    const slot = gone ? gone.slot : Math.max(...l.members.map((m) => m.slot)) + 1, fresh = member(slot, p, { replaced: Boolean(gone) });
    const pool = { id: l.id, name: l.name, rev: l.rev + 1, failures: l.failures, members: gone ? l.members.map((m) => (m.slot === slot ? fresh : m)) : [...l.members, fresh] };
    // This one tells the rest, even those that are off now.
    const me = all.find((x) => x.me);
    try { await tell(S, pool, [p, { n: me, location: null }], Number(f.get("size") ?? 1) * 1024); } finally { done(); }
  }, { wide: true, danger: Boolean(gone) });
}

/** For a node that did not get to join: the power went, or it did not answer when the location was created. */
async function finishNode(S, l, m, done) {
  const n = (await candidates(S)).find((x) => x.fingerprint === m.fingerprint);
  if (!n || n.why) throw new Error(`${m.name} cannot join now: ${n?.why ?? "it is not paired with this node"}`);
  openDialog(`Finish adding ${m.name} to ${l.name}`, [
    h("p", { class: "muted" }, `For when ${m.name} did not get to join, because it lost its power or did not answer. If it did join, nothing changes.`),
    !m.witness && select("Copies on", "drive", n.drives.map((d) => [d.name ?? "", `${d.name ?? "The data folder"}, ${bytes(d.free)} free`]), n.drives[0]?.name ?? ""),
    !m.witness && field("Space on it", "size", { type: "number", min: 1, value: Math.round(l.capacity_mib / 1024) }, "GiB"),
  ], "Finish", async (f) => {
    const pool = { id: l.id, name: l.name, rev: l.rev, failures: l.failures, members: l.members };
    try { await tell(S, pool, [{ n, location: f.get("drive") || null }], Number(f.get("size") ?? 1) * 1024); } finally { done(); }
  });
}

// ---- What there is ----

export function replicatedPanel(S) {
  // From the page of another node its paired ones are out of reach: it is done from its own.
  const admin = everywhere("administrator") && !S.base, url = `${S.base}/storage/replicated`;
  const el = h("div"), notes = h("ul", { class: "notes named" });
  let V = { running: true, node: {}, locations: [] }, shown = "", asked = 0, stopped = false;

  async function load() {
    asked = Date.now();
    const v = await api(url).catch((e) => { if ([403, 404].includes(e.status)) return null; throw e; });
    if (stopped) return;
    el.hidden = v === null;
    if (!v || !Array.isArray(v.locations)) return;
    V = v;
    draw();
  }
  const again = () => { load().catch(() => {}); };

  const nodeState = (n, m, me) => (n.connecting ? ["busy", "Connecting"] : !n.connected ? ["failed", "Not reachable"] : n.problem ? ["failed", "Not working"] : m.slot === me ? ["running", "This node"] : ["running", "Connected"]);
  const nodeRows = () => V.locations.flatMap((l) => l.members.map((m) => ({ l, m, n: l.nodes.find((n) => n.slot === m.slot) ?? { connected: false, free: 0, total: 0, damaged: 0 } })));
  // The store and the manager write it down one after the other, so this node may have half of it. For some seconds that is only that
  // the page has not asked again.
  const lacks = new Map();
  const half = (l) => {
    if (!S.storage.length || S.storage.some((x) => x.name === l.name)) { lacks.delete(l.id); return false; }
    if (!lacks.has(l.id)) lacks.set(l.id, Date.now());
    return Date.now() - lacks.get(l.id) > 15000;
  };
  const unfinished = (r) => (r.m.slot === r.l.me ? half(r.l) : !r.n.connected && !r.n.connecting);
  // A reason is what switches an action off: without one it can be used.
  const nodeMenu = (r) => [
    unfinished(r) && { label: "Finish adding…", icon: "check", why: admin ? "" : ADMIN, run: () => attempt(finishNode(S, r.l, r.m, again)) },
    { label: "Add a node…", icon: "plus", why: admin ? "" : ADMIN, run: () => attempt(joinNode(S, r.l, null, again)) },
    { label: "Replace…", icon: "reset", danger: true, why: !admin ? ADMIN : r.n.connecting ? "It is being connected" : r.n.connected ? "It is working" : "", run: () => attempt(joinNode(S, r.l, r.m, again)) },
    r.m.slot === r.l.me && { label: "Leave…", icon: "exit", danger: true, why: admin ? "" : ADMIN, run: () => ask(`Leave ${r.l.name}`, "This node stops being part of the location. Only possible when it has no part in any disk.", "Leave", () => run(`${url}/${encodeURIComponent(r.l.name)}`, { method: "DELETE" }).finally(again)) },
  ].filter(Boolean);
  const nodes = table({
    label: "Nodes of the replicated locations", id: (r) => `${r.l.id} ${r.m.slot}`, sort: "location", menu: nodeMenu,
    columns: [
      { id: "location", label: "Location", hide: "narrow", value: (r) => r.l.name },
      { id: "node", label: "Node", value: (r) => r.m.name, cell: (r) => [h("span", { class: "short" }, r.m.name), h("small", { class: "only-narrow" }, r.l.name)] },
      { id: "state", label: "State", value: (r) => nodeState(r.n, r.m, r.l.me)[1], cell: (r) => state(...nodeState(r.n, r.m, r.l.me)) },
      { id: "role", label: "Role", hide: "medium", value: (r) => (r.m.witness ? "Only votes" : "Keeps data") },
      { id: "checked", label: "Last full check", hide: "medium", value: (r) => r.n.scrubbed ?? 0, sig: (r) => `${r.n.scrubbed} ${r.n.damaged}`,
        cell: (r) => [r.n.scrubbed ? date(r.n.scrubbed) : "Not finished yet", r.n.damaged > 0 && h("span", { class: "error" }, `, ${plural(r.n.damaged, "damaged piece")} found`)] },
      { id: "free", label: "Free", value: (r) => r.n.free, cell: (r) => (r.n.total ? h("span", { class: "use" }, h("span", {}, bytes(r.n.free), h("span", { class: "narrow" }, ` of ${bytes(r.n.total)}`)), meter(((r.n.total - r.n.free) / r.n.total) * 100)) : "") },
      { id: "more", label: "", value: () => 0, sig: (r) => `${r.n.connected} ${r.n.connecting} ${unfinished(r)}`, cell: (r) => menuButton(() => nodeMenu(r), `Actions for ${r.m.name}`) },
    ],
    empty: () => h("p", {}, "A replicated location keeps each disk on several nodes, so a machine can start on another one when its own fails."),
  });

  const named = (l, slots) => slots.map((s) => l.members.find((m) => m.slot === s)?.name ?? `node ${s}`).join(", ");
  const owner = (d) => (d.machine === null ? d.disk.label : `${S.vms.find((v) => v.id === d.machine)?.settings.name ?? d.machine}, disk ${d.index}`);
  // The store does not know in which part of the world it is read.
  const local = (words) => words.replace(/(\d{4}-\d\d-\d\d) (\d\d:\d\d) UTC/g, (_, day, time) => date(Date.parse(`${day}T${time}Z`) / 1000));
  const progress = (s, aside) => [local(s.words), aside > 0 && ` ${bytes(aside)} that only one node still had are put aside: save or discard them from its menu.`, s.done !== null && h("span", { class: "use" }, meter(s.done, true), h("span", {}, `${s.done}%${s.left !== null ? `, about ${duration(s.left < 60 ? s.left : Math.round(s.left / 60) * 60)} left` : ""}`))];
  const diskMenu = (r) => [r.d.aside > 0 && { label: "What was put aside…", icon: "open", why: admin ? "" : ADMIN, run: () => attempt(showAside(r)) },
  r.d.state.forgotten && { label: "Go on with what there is…", icon: "play", why: admin ? "" : ADMIN, run: () => ask(`Go on with ${owner(r.d)}`,
    `${local(r.d.state.words)} Going on cannot be undone.`, "Go on", () => run(`${url}/${encodeURIComponent(r.l.name)}/disks/${encodeURIComponent(r.d.file)}/go-on`, { method: "POST" }).finally(again)) },
  { label: "Delete…", icon: "trash", danger: true, why: !admin ? ADMIN : r.d.machine !== null ? "A machine has it" : r.d.state.used_by ? "It is in use" : "", run: () => ask(`Delete ${r.d.disk.label}`,
    "No machine of this node has this disk, but one of another node may: look there first. It is deleted from every node, and this cannot be undone.", "Delete", () => run(`${url}/${encodeURIComponent(r.l.name)}/disks/${encodeURIComponent(r.d.file)}`, { method: "DELETE" }).finally(again)) }].filter(Boolean);
  /** The person sees what it is, can save it, and only then decides. */
  async function showAside(r) {
    const at = `${url}/${encodeURIComponent(r.l.name)}/disks/${encodeURIComponent(r.d.file)}/aside`;
    const a = await api(at);
    if (!a.runs.length) { again(); throw new Error("Nothing is put aside any more"); }
    const list = a.runs.slice(0, 100).map((x) => h("li", {}, x.at === null ? `${bytes(x.bytes)} that can no longer be read`
      : `${bytes(x.bytes)} at byte ${x.at.toLocaleString()} of the disk. ${x.node} had it, from a use that began ${date(x.written)}. Put aside in the one that began ${date(x.kept)}`));
    const discard = () => { dlg.close(); ask(`Discard what was put aside of ${owner(r.d)}`, `${bytes(a.bytes)} are deleted from every node. If you have not saved them, nothing else has them. This cannot be undone.`, "Discard for good",
      () => run(`${at}/discard`, { method: "POST", body: { seen: a.seen } }).finally(again)); };
    const { dlg } = openDialog(`Put aside of ${owner(r.d)}`, [
      h("p", {}, `The last confirmed version of these parts of the disk was lost, in every node at hand. One node still had other data there, older or newer, and it was put aside instead of being written over: ${bytes(a.bytes)}. The machine does not see it, and gets an error where the last version is missing until it writes there again.`),
      h("ul", { class: "notes" }, list, a.runs.length > 100 && h("li", {}, `And ${a.runs.length - 100} more. The file has them all`)),
      h("p", { class: "bar" }, h("a", { class: "btn primary", href: `/api${at}/file`, download: "" }, "Save to a file"), btn("Discard…", discard)),
    ], "Close", () => {}, { wide: true, only: true });
  }
  const disks = table({
    label: "Replicated disks", id: (r) => r.d.file, sort: "disk", menu: diskMenu,
    columns: [
      { id: "disk", label: "Disk", value: (r) => owner(r.d), sig: (r) => owner(r.d) + r.d.state.words + r.d.state.done + r.d.aside, cell: (r) => h("div", { class: "alert-text" }, owner(r.d), h("small", { class: "only-narrow" }, progress(r.d.state, r.d.aside))) },
      { id: "state", label: "State", value: (r) => safety(r.d.state.safety)[1], cell: (r) => state(...safety(r.d.state.safety)) },
      { id: "words", label: "What it means", hide: "narrow", value: (r) => r.d.state.words, sig: (r) => JSON.stringify([r.d.state.words, r.d.state.done, r.d.state.left, r.d.aside]), cell: (r) => h("span", { class: "wrap" }, progress(r.d.state, r.d.aside)) },
      { id: "nodes", label: "Copies on", hide: "medium", value: (r) => named(r.l, r.d.disk.at.nodes) + (r.d.disk.at.witness ? `; ${named(r.l, [r.d.disk.at.witness])} votes` : "") },
      { id: "used", label: "Used by", hide: "medium", value: (r) => r.d.state.used_by ?? "Nobody" },
      { id: "more", label: "", value: () => 0, sig: (r) => `${r.d.machine} ${r.d.state.used_by} ${r.d.aside > 0}`, cell: (r) => menuButton(() => diskMenu(r), `Actions for ${owner(r.d)}`) },
    ],
    empty: () => h("p", {}, "No disks yet. Choose the location when you create a machine, or move a disk to it."),
  });

  const title = (text, ...tools) => h("div", { class: "bar" }, h("h2", {}, text), h("span", { class: "grow" }), tools);
  const details = h("div", {}, title("Replicated disks"), disks.el);
  el.append(title("Replicated between nodes", admin && btn("New replicated location…", () => attempt(createReplicated(S, again)))), notes, nodes.el, details);

  function draw() {
    details.hidden = !V.locations.length;
    const lines = [
      ...V.locations.filter((l) => V.running && half(l)).map((l) => `This node did not finish joining ${l.name}. Choose “Finish adding” in the menu of its row`),
      !V.running && S.storage.some((l) => l.replicated) && `${V.problem}. Replicated disks cannot be used here until it does. It starts by itself; if it goes on like this, its log says why`,
      ...nodeRows().filter((r) => r.n.problem).map((r) => `${r.l.name}: ${r.m.name} ${r.n.problem}`),
    ].filter(Boolean);
    if (lines.join() !== shown) { shown = lines.join(); notes.replaceChildren(...lines.map((t) => h("li", {}, t))); }
    nodes.set(nodeRows());
    disks.set(V.locations.flatMap((l) => l.disks.map((d) => ({ l, d }))));
  }
  return { el, update() { if (Date.now() - asked > 4000) attempt(load()); }, stop() { stopped = true; } };
}
