// Moving machines between nodes, and which nodes are trusted.

import { api, ask, attempt, btn, bytes, capital, changed, field, h, icon, openDialog, pct, redraw, run, select, state } from "./lib.js";
import { processorNotice } from "./arm.js";
import { code, copyText } from "./steps.js";
import { guarded, moveDialog } from "./ha.js";
import { everywhere } from "./users.js";
import { processorsPanel } from "./processors.js";
import { editManager, fleet, namesakes, nameWarning, nodesTable } from "./nodes.js";
import { locationField } from "./storage.js";
import { meter } from "./widgets.js";

const post = (path, body) => run(path, { method: "POST", body });
const share = (m) => (m.total ? Math.min(99, (m.done / m.total) * 100) : 0);
const PHASE = { waiting: "Waiting, with the machine as it was", preparing: "Preparing", disks: "Copying the disks", memory: "Copying the memory", "handing over": "Handing over" };
const NAME = { pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore" };

/** Label of a machine that is being moved; null if it is not. */
export function moveLabel(vm) {
  const m = vm.migration;
  if (!m) return null;
  if (m.decide) return state("failed", m.stage === "kept" ? "Waiting for a disk" : "Migration not settled");
  return { copying: state("busy", `Moving to ${m.node}`), "handed-over": state("busy", `Handing over to ${m.node}`), kept: state("busy", "Undoing the migration"), moved: state("busy", `Moved to ${m.node}`), owned: state("busy", `Arriving from ${m.node}`) }[m.stage] ?? null;
}
export const moveProgress = (vm) => (vm.migration?.stage === "copying" && vm.migration.total ? pct(share(vm.migration)) : "");

const cancel = (vm) => attempt(api(`${vm.url}/migrate/cancel`, { method: "POST" }));
export const migrateAction = (vm) => (vm.migration?.stage === "copying" ? { label: "Cancel migration", icon: "stop", run: () => cancel(vm) }
  : { label: "Migrate…", icon: "exit", why: vm.migration ? "It is already being moved" : vm.sharing ? "It shares its disks with another" : vm.copies && "Its copies share its disks", run: () => attempt(migrate(vm)) });

async function migrate(vm) {
  // Only high availability may move what it protects.
  const m = guarded(vm.home, vm.identity);
  if (m) return moveDialog(vm.home, m);
  const nodes = (await api(`${vm.home.base}/nodes`)).nodes.filter((n) => n.address);
  if (!nodes.length) {
    if (vm.home.base) throw new Error(`${vm.home.name} is not paired with any node it could be moved to. Pair them from the web interface of ${vm.home.name}`);
    openDialog(`Migrate ${vm.settings.name}`, h("p", {}, "There is no paired node with an address to move it to."), "Open Nodes", () => { location.hash = "#/nodes"; });
    return;
  }
  const choice = select("Move to", "node", nodes.map((n) => [n.fingerprint, fleet.find(n.fingerprint)?.name ?? n.name]), nodes[0].fingerprint);
  const place = h("div", { class: "fields inner" }), to = () => choice.querySelector("select").value;
  const there = () => choice.querySelector("select").selectedOptions[0].textContent;
  /** The locations of a node are only known if it is managed from here. */
  const places = () => {
    const N = fleet.find(to()), known = N?.storage.length > 0;
    const el = known ? locationField(N, "", { label: "Storage for its disks" }) : field("Storage for its disks", "location", { required: false, maxlength: 32, ...NAME, placeholder: "Data folder", autocomplete: "off" });
    el.addEventListener("change", check);
    place.replaceChildren(el, ...(known ? [] : [h("p", { class: "muted" }, `A name from the Storage page of ${there()}. If empty, they go to its data folder, which every node has.`)]));
    hide();
  };
  const travel = select("Its disks", "disks", [["", "Leave them where they are"], ["copy", "Copy them to the other node"]], "");
  travel.hidden = true;
  const copied = () => travel.querySelector("select").value === "copy";
  /** What it costs that the other node has another processor, if it does and this one has the same as the machine. */
  const slower = () => { const arch = vm.settings.arch ?? "x86_64", N = fleet.find(to()); return N?.node && !processorNotice(vm.home.node, arch) ? processorNotice(N.node, arch) : ""; };
  /** Nobody asks where they go if they do not go anywhere. */
  const hide = () => { place.hidden = place.firstChild.hidden || !travel.hidden && !copied(); };
  const out = h("div", { class: "fields inner", role: "status" });
  const speed = field("Speed limit", "limit", { type: "number", min: 1, max: 1048576, required: false, placeholder: "None" }, "MiB per second");
  const only = h("div", { class: "fields inner", hidden: true }, field("Longest pause", "pause", { type: "number", min: 200, max: 10000, value: 300 }, "ms", "1000 is one second."),
    select("If its memory changes faster than it is copied", "never", [["", "Slow it down for a while to finish"], ["1", "Never slow it down: it stays here"]], ""));
  // What it would be without there, beside the box that accepts it.
  const accept = h("input", { type: "checkbox", onchange: () => { go.disabled = stuck || !accept.checked; } }), without = h("p", {});
  const lose = h("div", { class: "fields inner", hidden: true }, without, h("label", { class: "check" }, accept, h("span", {}, "Move it all the same")));
  /** The other node says some of it in the middle of a sentence. The name of a node or of a machine stays as it is. */
  const begins = (x) => ([vm.settings.name, there(), nodes.find((n) => n.fingerprint === to())?.name, vm.home.name].some((n) => n && x.startsWith(n) && !/[\w-]/.test(x.charAt(n.length))) ? x : capital(x));
  const notes = (l) => h("ul", { class: "notes named" }, l.map((x) => h("li", {}, begins(x))));
  let turn = 0, terms = false, usual = "300", disks, stuck = false, loses = false, risk = false;
  openDialog(`Migrate ${vm.settings.name}`, [choice, travel, place, out, lose, only, speed], "Migrate", (f) => {
    // It may take long: the progress is on the page of the machine.
    attempt(post(`${vm.url}/migrate`, { node: f.get("node"), location: disks !== "stay" && f.get("location") || null, limit_mib: f.get("limit") ? Number(f.get("limit")) : null,
      // What the page said is what is done, or it does not move.
      ...(disks && { disks }), ...(!lose.hidden && loses && { lose: true }), ...(!lose.hidden && risk && { risk: true }), ...(terms && { pause_ms: Number(f.get("pause")), never_slow: f.get("never") === "1" }) }));
  }, { wide: true });
  const go = out.closest("form").querySelector(".btn.primary");
  async function check(again) {
    const mine = ++turn;
    go.disabled = true;
    if (again !== true) out.replaceChildren(h("p", { class: "muted" }, "Checking both nodes. Nothing is changed."));
    let r;
    try { r = await api(`${vm.url}/migrate/check`, { method: "POST", body: { node: to(), location: !place.hidden && place.querySelector("[name=location]").value || null, ...(copied() && { disks: "copy" }) } }); } catch (e) { r = { reasons: [e.message] }; }
    if (mine !== turn) return;
    // What is in the way may end in a moment.
    if (r.busy) setTimeout(() => { if (mine === turn && out.isConnected) check(true); }, 2000);
    // An earlier version does not know these.
    terms = Boolean(r.live && r.pause_ms);
    disks = "stay" in r ? (r.stay ? "stay" : "copy") : undefined;
    if (r.stay) travel.hidden = false;
    hide();
    only.hidden = !terms || r.reasons.length > 0;
    // With less it would not move. What somebody wrote stays.
    const longest = only.querySelector("[name=pause]");
    if (longest.value === usual) longest.value = usual = String(300 + (r.reopen_ms ?? 0) + (r.hand_ms ?? 0));
    stuck = r.reasons.length > 0;
    // There is nothing to send but its settings.
    speed.hidden = stuck || Boolean(r.stay && !r.live);
    const costs = [r.loses, r.risk].filter(Boolean);
    loses = Boolean(r.loses); risk = Boolean(r.risk);
    lose.hidden = stuck || !costs.length;
    accept.checked = false;
    without.textContent = costs.map((x) => `${x}.`).join(" ");
    go.disabled = stuck || costs.length > 0;
    out.replaceChildren(...(r.reasons.length ? [h("p", {}, "It cannot be moved now:"), notes(r.reasons)]
      : [h("p", {}, `It can be moved. ${r.stay ? `Its disks are not copied, because both nodes use the same storage for them: ${r.stay.join(", ")}. ${r.live ? "Only its memory is" : "Only its settings go to the other node"}` : `${bytes(r.used)} of disks${r.live ? " and its memory are" : " are copied"}`}${
          r.live ? " copied while it goes on running." : "."}`),
        r.live && h("p", {}, terms ? "It stops for an instant at the end, and only if that is expected to take less than the longest pause. If not, it stays on this node." : "It stops for a moment at the end."),
        terms && r.reopen_ms >= 20 && h("p", {}, `Of that, opening its disks on ${there()} is estimated to take up to ${r.reopen_ms} ms, by how its storage answers now and by the last moves there.`),
        terms && r.hand_ms >= 20 && h("p", {}, `Of that, the nodes that keep its disks take up to ${r.hand_ms} ms to agree that ${there()} has them, measured now.`),
        // It is asked before, and not said after a move that did not come to its end.
        terms && r.restless_ms > Number(usual) && h("p", {}, `If it writes to its disks without rest, it would be stopped for about ${time(r.restless_ms)}, because of the delay between both nodes, measured now. With a shorter longest pause it moves only when it rests. `,
          r.restless_ms < MOST && btn(`Allow ${time(roomy(r.restless_ms))}`, () => { longest.value = String(roomy(r.restless_ms)); longest.focus(); }, "plain")),
        slower() && h("p", {}, slower()),
        r.note && h("p", {}, `${r.note}.`),
        r.changes?.length > 0 && notes(r.changes.map((x) => `${x}.`)),
        r.people && h("p", {}, `Who has a machine is written in each node: ${r.people}.`),
        ...[...(r.rules ?? []), ...(r.tags ? [r.tags] : []), ...(r.groups ?? [])].map((x) => h("p", {}, `${x}.`)),
        r.why_copied && h("p", { class: "muted" }, `Its disks have to be copied, because the other node cannot use them where they are. ${r.why_copied}.`),
        h("p", { class: "muted" }, `If anything fails before the end, it stays on this node as it was. When it is on ${there()}, ${r.stay ? "it is no longer on this one, and its disks are not touched." : "its disks on this one are deleted."} Its backups stay here.`)].filter(Boolean)));
  }
  choice.querySelector("select").addEventListener("change", () => { travel.hidden = true; travel.querySelector("select").value = ""; places(); check(); });
  travel.addEventListener("change", () => { hide(); check(); });
  places();
  check();
}

// ---- What only a person can settle ----

const RISK = "Do this only if you are sure that the machine is not running on the other node and will not start there: two copies running at once would write different data.";
const KEPT = [["Go on here", "Its disks are looked at again and, if they can be read, the machine goes on where it was, with all its memory", "If they cannot, nothing changes and it goes on waiting."]];
const CHOICES = {
  kept: KEPT,
  "handed-over": [["Keep it here", "The machine goes on at this node", RISK], ["Delete this copy", "The disks on this node are deleted", "Do this only after checking that the machine is complete on the other node. This cannot be undone."]],
  received: [["Start it here", "The machine becomes part of this node", RISK], ["Delete this copy", "What arrived is deleted", "The other node still has the machine."]],
  owned: [["Keep it here", "The other node deletes its copy", "The machine stays on this node, switched off."], ["Give it back", "The copy on this node is deleted", "The other node starts it again where it was."]],
  refused: [["Keep it here", "It becomes a machine of this node like any other", "If the other node has it too, there will be two of them with the same data."], ["Delete this copy", "This machine and its disks are deleted", "Look first that the other node has it."]],
};
/** Its disks are the same for both nodes. */
const SAME = "Do this only if the other node is switched off or you are sure that the machine is not running there and will not start: two copies running at once on the same disks destroy them.";
const HERE = ["Keep it here", "The machine stays on this node, switched off", SAME], AWAY = ["Give it back", "The machine leaves this node, and its disks are not touched", "The other node has it, switched off."];
const SHARED = {
  kept: KEPT,
  "handed-over": [HERE, ["Forget it here", "The machine leaves this node, and its disks are not touched", "Do this only after checking that the machine is on the other node."]],
  received: [["Start it here", "The machine becomes part of this node", SAME], ["Give it back", "What arrived is deleted, and the disks are not touched", "The other node still has the machine."]],
  owned: [HERE, AWAY],
  started: [HERE, AWAY],
};
const decision = (m, at = "") => (everywhere("administrator", "vm-migrate") ? (m.stays ? SHARED : CHOICES)[m.stage].map(([label, what, text], i) =>
  btn(`${label}…`, () => ask(`${label}: ${m.name}`, `${what}. ${text}`, label, () => post(`${at}/moves/${m.id}/decide`, { here: i === 0 })), "plain")) : []);

const time = (ms) => (ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`);
/** The longest that can be accepted, in ms. */
const MOST = 10000;
/** What it takes goes up and down: with just that, it could wait again. */
const roomy = (ms) => Math.min(MOST, Math.ceil(ms * 1.3 / 100) * 100);

/** It waits for a pause that does not come: whoever moves it may accept a longer one, and nothing is copied again. */
function moveNow(vm) {
  const m = vm.migration;
  if (!m?.would_ms) return;
  const enough = roomy(m.would_ms);
  openDialog(`Move ${vm.settings.name} now`, [
    h("p", {}, `Now it would be stopped for about ${time(m.would_ms)}, and up to ${time(m.pause_ms)} are allowed. With a longer pause it moves as soon as it fits, and nothing is copied again.`),
    field("Longest pause", "pause", { type: "number", min: m.pause_ms + 1, max: MOST, value: enough }, "ms", "1000 is one second."),
    h("p", { class: "muted" }, "Meanwhile it does not answer, and then it goes on where it was."),
  ], "Move now", (f) => post(`${vm.url}/migrate/pause`, { pause_ms: Number(f.get("pause")) }));
}

/** Panel of a machine that is being moved, empty if it is not. */
export function movePanel() {
  const el = h("section", { class: "panel", hidden: true });
  let last = "", now;
  return { el, update(vm) {
    now = vm;
    const m = vm.migration, key = JSON.stringify(m);
    if (key === last) return;
    const focused = el.contains(document.activeElement);
    last = key;
    el.hidden = !m;
    if (!m) return;
    redraw(el, [h("header", {}, h("h2", {}, "Migration"), m.stage === "copying" && everywhere("administrator", "vm-migrate") && btn("Cancel", () => cancel(vm), "plain")),
      ...(m.decide ? [h("p", {}, m.note ?? "The other node does not answer"), m.stage !== "kept" && h("p", { class: "muted" }, "It goes on trying by itself. If the other node is not coming back, an administrator can decide."), h("div", { class: "line" }, decision(m, vm.home.base))]
        : [h("p", { class: "use" }, h("span", {}, `${PHASE[m.phase] ?? "Finishing"}${m.phase === "disks" || m.phase === "memory" ? `, ${bytes(m.done)} of ${bytes(m.total)}` : ""}`), m.total > 0 && meter(share(m), true)), m.stage === "copying" && m.note && h("p", { class: "muted" }, m.note),
          m.would_ms && h("p", {}, `It goes on running, because now it would be stopped for about ${time(m.would_ms)}, and up to ${time(m.pause_ms)} are allowed.`),
          m.would_ms && (m.would_ms >= MOST ? h("p", { class: "muted" }, `More than ${time(MOST)} cannot be accepted. Try when it has less to do, or cancel this, shut it down and move it.`)
            : everywhere("administrator", "vm-migrate") && h("div", { class: "line" }, btn("Move now…", () => moveNow(now), "plain")))])]);
    // Not to a button: whoever pressed the one that went would press the one that stays, which cancels.
    if (focused && !el.contains(document.activeElement)) Object.assign(el.querySelector("h2"), { tabIndex: -1 }).focus();
  } };
}

// ---- Nodes ----

const nameNote = (value) => {
  const note = h("p", { class: "error", role: "status", hidden: true });
  const draw = (text) => { note.textContent = nameWarning(text); note.hidden = !note.textContent; };
  draw(value);
  return { note, draw };
};
/** Of one that is paired already: its fingerprint does not change. */
const rename = (n, twin = nameNote(n.name)) => openDialog(`Change ${n.name}`, [
  field("Name", "name", { maxlength: 63, ...NAME, value: n.name, autocomplete: "off", oninput: (e) => twin.draw(e.target.value) }), twin.note,
  field("Address", "address", { required: false, value: n.address ?? "", placeholder: "host:8445", autocomplete: "off" }),
  h("p", { class: "muted" }, "Without an address it can send machines here, but not receive them."),
], "Save", (f) => post("/nodes", { name: f.get("name"), address: f.get("address") || null, fingerprint: n.fingerprint }));

/** What one node says of itself to be pasted in another: its name, its address and its fingerprint, which may be written in groups. */
export function readLine(text) {
  const words = text.trim().split(/\s+/), at = words.findIndex((_, i) => /^[\da-f]{64}$/i.test(words.slice(i).join("").replaceAll(":", "")));
  if (at < 0) return null;
  const address = words.slice(0, at).find((w) => /:\d+$/.test(w));
  return { fingerprint: words.slice(at).join("").replaceAll(":", ""), address: address ?? "", name: words.slice(0, at).find((w) => w !== address) ?? "" };
}

/** Both nodes at once: the line of this one to take away, and the box for the line of the other. */
export const pair = () => {
  const n = fleet.own().nodes, shut = !n.listen, port = n.listen ? n.listen.split(":").at(-1) : n.listening.port ?? 8445, twin = nameNote("");
  const wrong = "That is not the line of a node. In the other one, open Nodes, press Pair with a node… and copy the one that is there";
  const { form } = openDialog("Pair with a node", [
    h("p", {}, "Press this same button in the other node too. Each one gets the line of the other."),
    h("h3", {}, "1. Take the line of this node to the other one"),
    code(`${fleet.own().node.hostname ?? "node"} ${location.hostname}:${port} ${n.fingerprint}`),
    h("p", { class: "muted" }, /^(localhost|127\.|\[::1\])/.test(location.hostname) ? `You opened this page as ${location.hostname}, which only this computer understands: over there, write in Address the one by which the other node reaches this one.`
      : `The other node has to reach this one at ${location.hostname}. If it uses another address, change it there.`),
    h("h3", {}, "2. Paste here the line of the other"),
    field("Its line", "line", { autocomplete: "off", spellcheck: "false" }),
    field("Name", "name", { maxlength: 63, ...NAME, autocomplete: "off", oninput: (e) => twin.draw(e.target.value) }), twin.note,
    field("Address", "address", { required: false, placeholder: "host:8445", autocomplete: "off" }),
    shut && h("label", { class: "check" }, h("input", { type: "checkbox", name: "listen", checked: true }), h("span", {}, "Let paired nodes reach this one",
      h("small", {}, `At TCP port ${port}, and nobody else gets in. Without it, this node sends machines and does not receive them.${wall(n) ? ` ${wall(n)} That port has to be allowed there.` : ""}`))),
    h("label", { class: "check" }, h("input", { type: "checkbox", name: "manage" }), h("span", {}, "Let the other one manage this node",
      h("small", {}, "Then everything is seen and done from its page. Whoever took that node over could do the same here. It can be taken back in the menu of the node."))),
    h("p", { class: "muted" }, "A paired node can create machines here, so pair only with nodes that you manage."),
  ], "Pair", async (f) => {
    const other = readLine(f.get("line"));
    if (!other) throw new Error(wrong);
    if (other.fingerprint.toLowerCase() === n.fingerprint.toLowerCase()) throw new Error("That is the line of this same node: the one of the other goes here");
    if (f.has("listen") && !fleet.own().nodes.listen) await change({ method: "PUT", body: { port: Number(port) } });
    await post("/nodes", { name: f.get("name"), address: f.get("address") || null, fingerprint: other.fingerprint });
    if (f.has("manage")) await run(`/nodes/${other.fingerprint}/manage`, { method: "PUT", body: { role: "administrator" } });
  }, { wide: true });
  const { line, name, address } = form.elements;
  line.addEventListener("input", () => {
    const other = readLine(line.value);
    line.setCustomValidity(line.value && !other ? wrong : "");
    if (!other) return;
    if (other.name) { name.value = other.name; twin.draw(name.value); }
    if (other.address) address.value = other.address;
  });
};

/** It is known to work once somebody came in; before that, what may stop them is said. */
const wall = (n) => (n.listening.arrived || !n.listening.firewalls.length ? null : `${n.listening.firewalls.join(" and ")} ${n.listening.firewalls.length > 1 ? "are" : "is"} on at this node, and the rules cannot be read from here.`);
const change = async (options) => { await api("/nodes/listen", options); changed(); };
const letIn = (S) => {
  const n = S.nodes, port = field("Port", "port", { type: "number", min: 1024, max: 65535, value: n.listening.port ?? 8445 }), where = h("strong"), shut = h("p", {});
  const draw = () => {
    const p = port.querySelector("input").value || "…";
    where.textContent = `TCP port ${p} of all the addresses of this node`;
    shut.textContent = wall(n) ? `${wall(n)} If port ${p} is not allowed there, the others will not arrive.` : "";
    shut.hidden = !shut.textContent;
  };
  port.addEventListener("input", draw);
  draw();
  openDialog("Let other nodes reach this one", [
    h("p", {}, "Until now, this node reaches others and nobody reaches it: it can send machines, but not receive them nor be managed from another. From now on it answers at ", where, "."), port,
    h("p", {}, "Only paired nodes come in. Everybody else is cut off by their certificate, before they can ask for anything, and everything is encrypted."), shut,
    h("p", { class: "muted" }, "Nothing stops meanwhile, neither the machines nor this page. It stays on after a restart or an update, and can be turned off while no node is paired."),
  ], "Let them in", (f) => change({ method: "PUT", body: { port: Number(f.get("port")) } }), { wide: true });
};
const shutOut = () => ask("Stop letting other nodes in", "This node no longer answers other nodes: it cannot receive machines nor be managed from another. The machines go on running.", "Stop letting them in", () => change({ method: "DELETE" }));

/** What there is of it, under the table. */
function drawDoor(el, n, admin) {
  const d = n.listening, fixed = d.fixed && "The server was started with this port, so it is changed where it is started", used = n.nodes.length > 0 && `Unpair ${n.nodes.map((x) => x.name).join(", ")} first: ${n.nodes.length > 1 ? "they come" : "it comes"} in through here`;
  const notes = [d.problem && h("li", { class: "bad" }, `${d.problem}.${d.port ? " It goes on trying." : ""}`), fixed && h("li", {}, `${fixed}.`),
    n.listen && wall(n) && h("li", {}, `${wall(n)} No node has come in since the server started: if one does not arrive, allow port ${d.port} there.`)].filter(Boolean);
  redraw(el, [h("header", {}, h("h2", {}, "Other nodes coming in"), admin && (n.listen || d.problem && d.port) && btn("Turn it off…", shutOut, "plain", { why: fixed || used || undefined })),
    h("p", {}, n.listen ? `Paired nodes reach this one at TCP port ${d.port} of its addresses. Nobody else gets in.` : "Other nodes cannot reach this one yet: it can send machines, but not receive them nor be managed from another."),
    ...(notes.length ? [h("ul", { class: "notes" }, notes)] : []),
    ...(!n.listen && admin ? [h("div", { class: "line" }, btn(d.problem && d.port ? "Choose another port…" : "Let other nodes reach this one…", () => letIn(fleet.own())))] : [])]);
}

export function nodesPage(S) {
  const admin = everywhere("administrator"), pending = h("ul", { class: "notes" }), alike = h("ul", { class: "notes" }), hint = h("section", { class: "missing", hidden: true }), door = h("section", { class: "panel" }), kinds = processorsPanel(fleet.own());
  let key = "", keyMoves = "", keyDoor = "";
  const add = h("div", { class: "tools" }, admin && btn([icon("plus"), "Pair with a node…"], () => pair(), "primary"));
  const unpair = (n) => ask(`Unpair ${n.name}`, "Machines can no longer be moved between the two nodes, nor one be managed from the other. Do it on the other node too.", "Unpair", () => run(`/nodes/${n.fingerprint}`, { method: "DELETE" }));
  const list = nodesTable(S.nodes, (n) => [
    { label: "What it may do here…", icon: "user", run: () => editManager(n) }, { label: "Name and address…", icon: "edit", run: () => rename(n) },
    { label: "Copy its fingerprint", icon: "copy", run: () => copyText(n.fingerprint) }, { label: "Unpair…", icon: "trash", danger: true, run: () => unpair(n) }].map((x) => ({ ...x, why: !admin && "It needs an administrator" })));
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Nodes"), h("p", { class: "muted" }, "The servers where machines run")), add), pending, alike, list.el, hint, kinds.el, door],
    update() {
      const n = S.nodes, alone = !n.nodes.length;
      const now = JSON.stringify([n.listen, n.listening, n.nodes.map((x) => x.name)]);
      if (keyDoor !== now) { keyDoor = now; drawDoor(door, n, admin); }
      if (key !== `${n.fingerprint} ${alone}`) {
        key = `${n.fingerprint} ${alone}`;
        hint.hidden = !alone;
        if (alone) hint.replaceChildren(h("h2", {}, "One node for now"), h("p", {}, "With another one, machines can be moved between them without being switched off, and both can be managed from this page."),
          h("p", { class: "muted" }, "Pairing lets machines move. Whether one node may manage the other is chosen apart, on the one that is managed."), admin && h("div", { class: "line" }, btn("Pair with a node…", () => pair())) || "");
      }
      const moves = n.moves.filter((m) => m.decide && CHOICES[m.stage]);
      if (keyMoves !== JSON.stringify(moves)) {
        keyMoves = JSON.stringify(moves);
        redraw(pending, moves.map((m) => h("li", { class: "bad", "data-key": m.id }, `Machine ${m.vm}, ${m.name}, ${m.stage === "handed-over" ? "to" : "from"} ${m.node}. ${m.note ?? ""}`, h("div", { class: "line" }, decision(m)))));
      }
      const same = namesakes();
      if (alike.dataset.key !== same.join()) { alike.dataset.key = same.join(); redraw(alike, same.map((t) => h("li", {}, t))); }
      list.update(S.nodes);
      kinds.update();
    },
  };
}
