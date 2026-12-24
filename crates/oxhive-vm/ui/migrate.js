// Moving machines between nodes, and which nodes are trusted.

import { api, ask, attempt, btn, bytes, field, h, openDialog, pct, run, select, state } from "./lib.js";
import { everywhere } from "./users.js";
import { editManager, fleet, manageLabel, managedState } from "./nodes.js";
import { meter, table } from "./widgets.js";

const post = (path, body) => run(path, { method: "POST", body });
const share = (m) => (m.total ? Math.min(99, (m.done / m.total) * 100) : 0);
const PHASE = { preparing: "Preparing", disks: "Copying the disks", memory: "Copying the memory", "handing over": "Handing over" };
const NAME = { pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore" };

/** Label of a machine that is being moved; null if it is not. */
export function moveLabel(vm) {
  const m = vm.migration;
  if (!m) return null;
  if (m.decide) return state("failed", "Migration not settled");
  return { copying: state("busy", `Moving to ${m.node}`), "handed-over": state("busy", `Handing over to ${m.node}`), kept: state("busy", "Undoing the migration"), moved: state("busy", `Moved to ${m.node}`), owned: state("busy", `Arriving from ${m.node}`) }[m.stage] ?? null;
}
export const moveProgress = (vm) => (vm.migration?.stage === "copying" && vm.migration.total ? pct(share(vm.migration)) : "");

const cancel = (vm) => attempt(api(`${vm.url}/migrate/cancel`, { method: "POST" }));
export const migrateAction = (vm) => (vm.migration?.stage === "copying" ? { label: "Cancel migration", icon: "stop", run: () => cancel(vm) }
  : { label: "Migrate…", icon: "exit", why: vm.migration && "It is already being moved", run: () => attempt(migrate(vm)) });

async function migrate(vm) {
  const nodes = (await api(`${vm.home.base}/nodes`)).nodes.filter((n) => n.address);
  if (!nodes.length) {
    if (vm.home.base) throw new Error(`${vm.home.name} is not paired with any node it could be moved to. Pair them from the web interface of ${vm.home.name}`);
    openDialog(`Migrate ${vm.settings.name}`, h("p", {}, "There is no paired node with an address to move it to."), "Open paired nodes", () => { location.hash = "#/nodes"; });
    return;
  }
  const choice = select("Move to", "node", nodes.map((n) => [n.fingerprint, fleet.find(n.fingerprint)?.name ?? n.name]), nodes[0].fingerprint);
  const place = field("Location on that node", "location", { required: false, maxlength: 32, ...NAME, placeholder: "Data folder", autocomplete: "off" });
  const out = h("div", { role: "status" });
  let turn = 0, live = false;
  openDialog(`Migrate ${vm.settings.name}`, [choice, place, out,
    field("Speed limit", "limit", { type: "number", min: 1, max: 1048576, required: false, placeholder: "None" }, "MiB per second")], "Migrate", (f) => {
    // It may take long: the progress is on the page of the machine.
    attempt(post(`${vm.url}/migrate`, { node: f.get("node"), location: f.get("location") || null, limit_mib: f.get("limit") ? Number(f.get("limit")) : null }));
  }, { wide: true });
  const go = out.closest("form").querySelector(".btn.primary");
  async function check() {
    const mine = ++turn;
    go.disabled = true;
    out.replaceChildren(h("p", { class: "muted" }, "Checking both nodes. Nothing is changed."));
    let r;
    try { r = await api(`${vm.url}/migrate/check`, { method: "POST", body: { node: choice.querySelector("select").value, location: place.querySelector("input").value || null } }); } catch (e) { r = { reasons: [e.message] }; }
    if (mine !== turn) return;
    live = r.live;
    go.disabled = r.reasons.length > 0;
    out.replaceChildren(...(r.reasons.length ? [h("p", {}, "It cannot be moved now:"), h("ul", { class: "notes" }, r.reasons.map((x) => h("li", {}, x)))]
      : [h("p", {}, `It can be moved. ${bytes(r.used)} of disks${live ? " and its memory are copied while it runs, and it stops for a moment at the end" : " are copied"}.`),
        h("p", { class: "muted" }, "If anything fails before the end, it stays where it is. Afterwards its disks on that node are deleted. Its backups stay there.")]));
  }
  choice.querySelector("select").addEventListener("change", check);
  place.querySelector("input").addEventListener("change", check);
  check();
}

// ---- What only a person can settle ----

const RISK = "Do this only if you are sure that the machine is not running on the other node and will not start there: two copies running at once would write different data.";
const CHOICES = {
  "handed-over": [["Keep it here", "The machine goes on at this node", RISK], ["Delete this copy", "The disks on this node are deleted", "Do this only after checking that the machine is complete on the other node. This cannot be undone."]],
  received: [["Start it here", "The machine becomes part of this node", RISK], ["Delete this copy", "What arrived is deleted", "The other node still has the machine."]],
  owned: [["Keep it here", "The other node deletes its copy", "The machine stays on this node, switched off."], ["Give it back", "The copy on this node is deleted", "The other node starts it again where it was."]],
};
const decision = (m, at = "") => (everywhere("administrator") ? CHOICES[m.stage].map(([label, what, text], i) =>
  btn(`${label}…`, () => ask(`${label}: ${m.name}`, `${what}. ${text}`, label, () => post(`${at}/moves/${m.id}/decide`, { here: i === 0 })), "plain")) : []);

/** Panel of a machine that is being moved, empty if it is not. */
export function movePanel() {
  const el = h("section", { class: "panel", hidden: true });
  let last = "";
  return { el, update(vm) {
    const m = vm.migration, key = JSON.stringify(m);
    if (key === last) return;
    const focused = el.contains(document.activeElement);
    last = key;
    el.hidden = !m;
    if (!m) return;
    el.replaceChildren(h("header", {}, h("h2", {}, "Migration"), m.stage === "copying" && everywhere("administrator") && btn("Cancel", () => cancel(vm), "plain")),
      ...(m.decide ? [h("p", {}, m.note ?? "The other node does not answer"), h("p", { class: "muted" }, "It goes on trying by itself. If the other node is not coming back, an administrator can decide."), h("div", { class: "line" }, decision(m, vm.home.base))]
        : [h("p", { class: "use" }, h("span", {}, `${PHASE[m.phase] ?? "Finishing"}${m.phase === "disks" || m.phase === "memory" ? `, ${bytes(m.done)} of ${bytes(m.total)}` : ""}`), m.total > 0 && meter(share(m)))]));
    if (focused) el.querySelector("button")?.focus();
  } };
}

// ---- Paired nodes ----

const pair = (n) => openDialog(n ? `Change ${n.name}` : "Pair with a node", [
  field("Name", "name", { maxlength: 63, ...NAME, value: n?.name ?? "", autocomplete: "off" }),
  field("Address", "address", { required: false, value: n?.address ?? "", placeholder: "host:8445", autocomplete: "off" }),
  !n && field("Fingerprint", "fingerprint", { autocomplete: "off", spellcheck: "false" }),
  h("p", { class: "muted" }, n ? "Without an address it can send machines here, but not receive them."
    : "Copy the fingerprint from this same page on the other node, and do the same there with this one. A paired node can create machines here, so pair only with nodes you manage."),
], n ? "Save" : "Pair", (f) => post("/nodes", { name: f.get("name"), address: f.get("address") || null, fingerprint: n?.fingerprint ?? f.get("fingerprint") }));

export function nodesPage(S) {
  const mine = h("dl"), pending = h("ul", { class: "notes" });
  let key = "", keyMoves = "";
  const list = table({
    label: "Paired nodes", id: (n) => n.fingerprint, sort: "name",
    columns: [
      { id: "name", label: "Name", value: (n) => n.name },
      { id: "address", label: "Address", value: (n) => n.address ?? "", cell: (n) => n.address ?? h("span", { class: "muted" }, "Only sends machines here") },
      { id: "fingerprint", label: "Fingerprint", hide: "medium", value: (n) => n.fingerprint, cell: (n) => h("span", { class: "num", title: n.fingerprint }, `${n.fingerprint.slice(0, 16)}…`) },
      { id: "from", label: "Managed from here", hide: "narrow", value: (n) => fleet.about(n.fingerprint)?.state ?? "", sig: (n) => { const a = fleet.about(n.fingerprint); return `${n.address} ${a?.state} ${a?.role} ${a?.message}`; }, cell: managedState },
      { id: "manage", label: "Manages this node", value: manageLabel, sig: (n) => JSON.stringify(n), cell: (n) => [manageLabel(n), everywhere("administrator") && btn("Change…", () => editManager(n), "plain", { "aria-label": `What ${n.name} may do here` })] },
      { id: "edit", label: "", value: () => 0, sig: (n) => JSON.stringify(n), cell: (n) => everywhere("administrator") && btn("Edit", () => pair(n), "plain") },
      { id: "act", label: "", value: () => 0, cell: (n) => everywhere("administrator") && btn("Unpair…", () => ask(`Unpair ${n.name}`, "Machines can no longer be moved between the two nodes, nor one be managed from the other. Do it on the other node too.", "Unpair", () => run(`/nodes/${n.fingerprint}`, { method: "DELETE" })), "plain") },
    ],
    empty: () => h("p", {}, "Pair this node with another one to move machines between them, or to manage both from one place."),
  });
  const line = (k, v) => h("div", {}, h("dt", {}, k), h("dd", {}, v));
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Paired nodes"), h("p", { class: "muted" }, "Machines can be moved between nodes that trust each other. Managing one from another is allowed separately, on the one that is managed")),
      h("div", { class: "tools" }, everywhere("administrator") && btn("Pair with a node", () => pair(), "primary"))), pending,
    h("section", { class: "panel" }, h("header", {}, h("h2", {}, "This node")), mine), list.el],
    update() {
      const n = S.nodes;
      if (key !== `${n.fingerprint} ${n.listen}`) {
        key = `${n.fingerprint} ${n.listen}`;
        mine.replaceChildren(line("Fingerprint", h("code", {}, n.fingerprint)), line("Listens to other nodes at", n.listen ?? "Nowhere: start it with --node-listen ADDRESS:PORT"));
      }
      const moves = n.moves.filter((m) => m.decide && CHOICES[m.stage]);
      if (keyMoves !== JSON.stringify(moves)) {
        keyMoves = JSON.stringify(moves);
        pending.replaceChildren(...moves.map((m) => h("li", {}, `Machine ${m.vm}, ${m.name}, ${m.stage === "handed-over" ? "to" : "from"} ${m.node}. ${m.note ?? ""}`, h("div", { class: "line" }, decision(m)))));
      }
      list.set(n.nodes);
    },
  };
}
