// Moving machines between nodes, and which nodes are trusted.

import { api, ask, attempt, btn, bytes, field, h, icon, openDialog, pct, run, select, state } from "./lib.js";
import { copyButton, copyText, guide, withOptions } from "./steps.js";
import { everywhere } from "./users.js";
import { editManager, fleet, nodesTable } from "./nodes.js";
import { locationField } from "./storage.js";
import { meter } from "./widgets.js";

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
    openDialog(`Migrate ${vm.settings.name}`, h("p", {}, "There is no paired node with an address to move it to."), "Open Nodes", () => { location.hash = "#/nodes"; });
    return;
  }
  const choice = select("Move to", "node", nodes.map((n) => [n.fingerprint, fleet.find(n.fingerprint)?.name ?? n.name]), nodes[0].fingerprint);
  const place = h("div", { class: "fields inner" }), to = () => choice.querySelector("select").value;
  /** The locations of a node are only known if it is managed from here. */
  const places = () => {
    const N = fleet.find(to()), known = N?.storage.length > 0;
    const el = known ? locationField(N, "", { label: "Store disks in" }) : field("Location on that node", "location", { required: false, maxlength: 32, ...NAME, placeholder: "Data folder", autocomplete: "off" });
    el.addEventListener("change", check);
    place.replaceChildren(el);
    place.hidden = el.hidden;
  };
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
    try { r = await api(`${vm.url}/migrate/check`, { method: "POST", body: { node: to(), location: place.querySelector("[name=location]").value || null } }); } catch (e) { r = { reasons: [e.message] }; }
    if (mine !== turn) return;
    live = r.live;
    go.disabled = r.reasons.length > 0;
    out.replaceChildren(...(r.reasons.length ? [h("p", {}, "It cannot be moved now:"), h("ul", { class: "notes" }, r.reasons.map((x) => h("li", {}, x)))]
      : r.stays ? [h("p", {}, "It can be moved. Its disks are kept on both nodes, so nothing is copied but its memory. It stops for a moment at the end."),
        h("p", { class: "muted" }, `If anything fails before the end, it stays where it is.${place.hidden ? "" : " To copy the disks elsewhere, choose a location."}`)]
      : [h("p", {}, `It can be moved. ${bytes(r.used)} of disks${live ? " and its memory are copied while it runs, and it stops for a moment at the end" : " are copied"}.`),
        h("p", { class: "muted" }, "If anything fails before the end, it stays where it is. Afterwards its disks on that node are deleted. Its backups stay there.")]));
  }
  choice.querySelector("select").addEventListener("change", () => { places(); check(); });
  places();
  check();
}

// ---- What only a person can settle ----

const RISK = "Do this only if you are sure that the machine is not running on the other node and will not start there: two copies running at once would write different data.";
const CHOICES = {
  "handed-over": [["Keep it here", "The machine goes on at this node", RISK], ["Delete this copy", "The disks on this node are deleted", "Do this only after checking that the machine is complete on the other node. This cannot be undone."]],
  received: [["Start it here", "The machine becomes part of this node", RISK], ["Delete this copy", "What arrived is deleted", "The other node still has the machine."]],
  owned: [["Keep it here", "The other node deletes its copy", "The machine stays on this node, switched off."], ["Give it back", "The copy on this node is deleted", "The other node starts it again where it was."]],
  refused: [["Keep it here", "It becomes a machine of this node like any other", "If the other node has it too, there will be two of them with the same data."], ["Delete this copy", "This machine and its disks are deleted", "Look first that the other node has it."]],
};
/** Its disks are the same for both nodes. */
const SAME = "Do this only if the other node is switched off or you are sure that the machine is not running there and will not start: two copies running at once on the same disks destroy them.";
const HERE = ["Keep it here", "The machine stays on this node, switched off", SAME], AWAY = ["Give it back", "The machine leaves this node, and its disks are not touched", "The other node has it, switched off."];
const SHARED = {
  "handed-over": [HERE, ["Forget it here", "The machine leaves this node, and its disks are not touched", "Do this only after checking that the machine is on the other node."]],
  received: [["Start it here", "The machine becomes part of this node", SAME], ["Give it back", "What arrived is deleted, and the disks are not touched", "The other node still has the machine."]],
  owned: [HERE, AWAY],
  started: [HERE, AWAY],
};
const decision = (m, at = "") => (everywhere("administrator", "vm-migrate") ? (m.stays ? SHARED : CHOICES)[m.stage].map(([label, what, text], i) =>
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
    el.replaceChildren(h("header", {}, h("h2", {}, "Migration"), m.stage === "copying" && everywhere("administrator", "vm-migrate") && btn("Cancel", () => cancel(vm), "plain")),
      ...(m.decide ? [h("p", {}, m.note ?? "The other node does not answer"), h("p", { class: "muted" }, "It goes on trying by itself. If the other node is not coming back, an administrator can decide."), h("div", { class: "line" }, decision(m, vm.home.base))]
        : [h("p", { class: "use" }, h("span", {}, `${PHASE[m.phase] ?? "Finishing"}${m.phase === "disks" || m.phase === "memory" ? `, ${bytes(m.done)} of ${bytes(m.total)}` : ""}`), m.total > 0 && meter(share(m), true))]));
    if (focused) el.querySelector("button")?.focus();
  } };
}

// ---- Nodes ----

export const pair = (n) => openDialog(n ? `Change ${n.name}` : "Pair with a node", [
  field("Name", "name", { maxlength: 63, ...NAME, value: n?.name ?? "", autocomplete: "off" }),
  field("Address", "address", { required: false, value: n?.address ?? "", placeholder: "host:8445", autocomplete: "off" }),
  !n && field("Fingerprint", "fingerprint", { autocomplete: "off", spellcheck: "false" }),
  h("p", { class: "muted" }, n ? "Without an address it can send machines here, but not receive them."
    : "Copy the fingerprint from this same page on the other node, and do the same there with this one. A paired node can create machines here, so pair only with nodes you manage."),
], n ? "Save" : "Pair", (f) => post("/nodes", { name: f.get("name"), address: f.get("address") || null, fingerprint: n?.fingerprint ?? f.get("fingerprint") }));

/** Where this node is and what the other one needs to pair with it. */
const identity = (S) => {
  const n = S.nodes, port = (n.listen ?? "").split(":").at(-1), line = (label, text) => h("li", {}, h("div", { class: "grow" }, h("small", {}, label), h("code", {}, text)), copyButton(text, "Copy", { "aria-label": `Copy the ${label.toLowerCase()}` }));
  openDialog(`Pair another node with ${S.node.hostname ?? "this one"}`, [
    h("p", {}, "Pairing is done on both sides. On the other node, open Nodes, choose \"Pair with a node\" and write this:"),
    h("ul", { class: "plan" }, line("Name", S.node.hostname ?? "node"), n.listen ? line("Address", `${location.hostname}:${port}`) : null, line("Fingerprint", n.fingerprint)),
    n.listen ? h("p", { class: "muted" }, "The address has to be one where the other node reaches this one, which may not be the one of this page.") : h("p", { class: "muted" }, "This node does not listen to others yet, so it can send machines but not receive them, nor be managed from another."),
  ], "Close", () => {}, { wide: true, only: true });
};
const listen = (S) => guide("Let other nodes reach this one", ["Only paired nodes are answered, and everything is encrypted. Without this, the node can send machines but not receive them, nor be managed from another."],
  [["Port", "port", "8445", { inputmode: "numeric" }]], ({ port }) => withOptions(S, ["--node-listen", `0.0.0.0:${port}`]));

export function nodesPage(S) {
  const admin = everywhere("administrator"), pending = h("ul", { class: "notes" }), notes = h("ul", { class: "notes" }), hint = h("section", { class: "missing", hidden: true });
  let key = "", keyMoves = "";
  const add = h("div", { class: "tools" }, admin && [btn("Show this node's key…", () => identity(S)), btn([icon("plus"), "Pair with a node"], () => pair(), "primary")]);
  const unpair = (n) => ask(`Unpair ${n.name}`, "Machines can no longer be moved between the two nodes, nor one be managed from the other. Do it on the other node too.", "Unpair", () => run(`/nodes/${n.fingerprint}`, { method: "DELETE" }));
  const list = nodesTable(S.nodes, (n) => [
    { label: "What it may do here…", icon: "user", run: () => editManager(n) }, { label: "Name and address…", icon: "edit", run: () => pair(n) },
    { label: "Copy its fingerprint", icon: "copy", run: () => copyText(n.fingerprint) }, { label: "Unpair…", icon: "trash", danger: true, run: () => unpair(n) }].map((x) => ({ ...x, why: !admin && "It needs an administrator" })));
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Nodes"), h("p", { class: "muted" }, "The servers where machines run")), add), pending, notes, list.el, hint],
    update() {
      const n = S.nodes, alone = !n.nodes.length;
      if (key !== `${n.fingerprint} ${n.listen} ${alone}`) {
        key = `${n.fingerprint} ${n.listen} ${alone}`;
        notes.replaceChildren(...(!alone && !n.listen ? [h("li", {}, h("div", { class: "line" }, "This node does not listen to others: it can send machines, but not receive them.", admin && btn("Turn it on…", () => listen(S), "plain")))] : []));
        hint.hidden = !alone;
        if (alone) hint.replaceChildren(h("h2", {}, "One node for now"), h("p", {}, "With another one, machines can be moved between them without being switched off, and both can be managed from this page."),
          h("p", { class: "muted" }, "Pairing only lets machines move. Managing one node from another is allowed apart, on the one that is managed."), admin && h("div", { class: "line" }, btn("Pair with a node…", () => pair()), !n.listen && btn("Let other nodes reach this one…", () => listen(S), "plain")) || "");
      }
      const moves = n.moves.filter((m) => m.decide && CHOICES[m.stage]);
      if (keyMoves !== JSON.stringify(moves)) {
        keyMoves = JSON.stringify(moves);
        pending.replaceChildren(...moves.map((m) => h("li", { class: "bad" }, `Machine ${m.vm}, ${m.name}, ${m.stage === "handed-over" ? "to" : "from"} ${m.node}. ${m.note ?? ""}`, h("div", { class: "line" }, decision(m)))));
      }
      list.update(S.nodes);
    },
  };
}
