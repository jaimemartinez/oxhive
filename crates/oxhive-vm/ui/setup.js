// How the node should be: its clock, its names, who enters by SSH and the rest of the system under Oxhive.
// Nothing is changed that was not shown first, and what can cut the way to the node undoes itself.

import { api, attempt, btn, capital, date, field, h, head, openDialog, plural, redraw, select, state } from "./lib.js";
import { unlessChanged } from "./together.js";
import { table } from "./widgets.js";
import { off, onLinux } from "./steps.js";
import { me } from "./users.js";
import { secondStep } from "./passkeys.js";
import { maintenanceDialog } from "./ha.js";
import { apart, clock, counted, wayOf, wayPanel } from "./way.js";
import { zoneDialog } from "./zone.js";

const THINGS = { time: "Time", names: "Name and DNS", ssh: "SSH", updates: "Updates of Debian", kernel: "Kernel", certificate: "Certificate", services: "Services", users: "Users of the system", firewall: "Firewall of the node", way: "Way to the node" };
const thingOf = (id) => id.split(".")[0], called = (t) => THINGS[t] ?? t;
const texts = (l) => (Array.isArray(l) ? l.map(String) : []);
const kept = (p) => p.good === false && p.kept?.holds;
const HOW = (p) => (p.good === null ? ["stopped", "Not known", 1] : p.good ? ["running", "As it should", 3] : kept(p) ? ["paused", "Kept so", 2] : ["warn", "Differs", 0]);
const BY_SSH = "Open another SSH connection to the node now, without closing the one that you have. If it lets you in, keep the change. If not, do nothing: it is undone alone.";
const TRY = { way: "The node goes the new way now. If you see this page after reloading it, from another computer, keep the change. If not, do nothing: it is undone alone.", ssh: BY_SSH, firewall: `${BY_SSH} Try too whatever else you use of this node.`, names: "The node found the same names as before with the new servers. Keep the change if everything else that you use of this node answers." };

/** What another node says is only taken with the shape that the page expects. */
export async function loadSetup(N) {
  const v = await api(`${N.base}/setup`, { signal: AbortSignal.timeout(60000) }).catch((e) => (N.base && [403, 404].includes(e.status) ? { state: "old" } : { state: "error", message: e.message }));
  if (v.state !== "ok") { N.setup = v; return; }
  if (!Array.isArray(v.points)) { N.setup = { state: "error", message: "The answer is not understood" }; return; }
  const points = v.points.map((p) => ({ ...p, id: String(p.id), what: String(p.what), is: String(p.is), should: String(p.should), why: String(p.why), notes: texts(p.notes) }));
  const w = v.pending && { ...v.pending, thing: String(v.pending.thing), points: texts(v.pending.points), through: texts(v.pending.through), until: Date.now() + Number(v.pending.seconds) * 1000 };
  N.setup = { ...v, points, pending: w, last: Array.isArray(v.last) ? v.last.map((l) => ({ ...l, thing: String(l.thing), left: texts(l.left), points: texts(l.points), stays: l.stays == null ? null : String(l.stays) })) : [], undo: texts(v.undo), way: wayOf(v.way) };
}

const differs = (N) => (N.setup?.points ?? []).filter((p) => p.good === false && !kept(p));
export function setupSigns(N) {
  const s = N.setup, act = { label: "Open it", href: `${N.link}/setup` };
  if (s?.state !== "ok") return null;
  if (s.pending && s.pending.until > Date.now()) return { key: "setup", level: "warn", title: "A change of the system of the node waits for you to confirm it", detail: `${called(s.pending.thing)}. If nobody does, it is undone alone.`, act };
  const l = differs(N), late = l.find((p) => p.id === "time.synced");
  // Alone, and first: with a wrong hour the certificates, the second factor and the backups fail, and nobody looks here for why.
  if (late) return { key: "setup:clock", level: "warn", title: "The clock of the node is not in time with any server", detail: `${late.is}. Its hour may be wrong. ${late.why}`, act };
  if (!l.length) return null;
  return { key: "setup", level: "note", title: `${plural(l.length, "thing")} of the node ${l.length === 1 ? "is" : "are"} not as it should be`, detail: `${l.slice(0, 3).map((p) => `${p.what}: ${p.is}`).join(". ")}${l.length > 3 ? `, and ${l.length - 3} more` : ""}.`, act };
}

/** What has to be known before going back to a version that may not have this page. */
export async function lostWithoutKeeper(N, version) {
  await loadSetup(N);
  const s = N.setup, shut = (s.points ?? []).filter((p) => p.id.startsWith("firewall.") && p.good && p.id !== "firewall.open").map((p) => p.what);
  if (s.state === "error") return [h("p", {}, `It is not known whether the firewall of this node closes something: ${s.message}. If it does, and version ${version} does not have the page "How it should be", it is open again.`)];
  return [shut.length > 0 && h("p", {}, h("strong", {}, `${shut.join(", ")} can be open to the network again. `), `The firewall of this node closes ${shut.length === 1 ? "it" : "them"} now. If version ${version} does not have the page "How it should be", nothing is closed there. Stop first what should not answer.`),
    s.pending && h("p", {}, "A change of the system of the node waits to be confirmed. Going back does not confirm it, and it is undone in its time.")];
}

// ---- The exact change ----

/** Line by line: what goes and what comes, between what stays the same. */
export function difference(before, after) {
  const cut = (t) => (t == null ? [] : t.replace(/\n$/, "").split("\n")), a = cut(before), b = cut(after);
  let i = 0, j = 0;
  while (i < a.length && i < b.length && a[i] === b[i]) i++;
  while (j < a.length - i && j < b.length - i && a.at(-1 - j) === b.at(-1 - j)) j++;
  return [...a.slice(0, i).map((l) => [" ", l]), ...a.slice(i, a.length - j).map((l) => ["-", l]), ...b.slice(i, b.length - j).map((l) => ["+", l]), ...a.slice(a.length - j).map((l) => [" ", l])];
}
const file = (s) => [h("p", {}, s.before == null ? "A new file, " : s.after == null ? "This file is deleted, " : "This file changes, ", h("strong", {}, s.path)),
  h("pre", { class: "difference", tabindex: 0 }, difference(s.before, s.after).map(([k, l]) => h("span", { class: k === "+" ? "comes" : k === "-" ? "goes" : "" }, `${k} ${l}\n`)))];
const said = (o) => `${o.active ? "running" : "stopped"}, and it ${o.enabled ? "starts" : "does not start"} with the node`;
const step = (s) => (s.kind === "file" ? file(s) : s.kind === "unit" ? h("p", {}, "The service ", h("strong", {}, s.unit), ` is ${said(s.before)}. Afterwards it is ${said(s.after)}.`)
  : s.kind === "value" ? h("p", {}, "The value of ", h("strong", {}, s.path), ` goes from ${s.before} to ${s.after}.`) : s.kind === "zone" ? h("p", {}, "The time zone goes from ", h("strong", {}, s.before), " to ", h("strong", {}, s.after), ". The automatic backups that have an hour follow it.") : h("p", {}, "This page does not understand a part of the change. Do it from the page of that node."));
const known = (c) => Array.isArray(c.steps) && c.steps.every((s) => ["file", "unit", "value", "zone"].includes(s.kind));
const shown = (c) => [(c.steps ?? []).map(step), (c.wake ?? []).map(([verb, unit]) => h("p", {}, "Then ", h("strong", {}, unit), verb === "reload" ? " reads its settings again." : " restarts.")),
  texts(c.warnings).length > 0 && h("ul", { class: "notes" }, texts(c.warnings).map((w) => h("li", {}, w)))];

const guard = (c) => c.guarded && [h("p", {}, "This can cut the way to the node, so it undoes itself unless somebody confirms it in time, also if the node is turned off meanwhile."),
  select("Time to confirm it", "seconds", [["180", "3 minutes"], ["300", "5 minutes"], ["600", "10 minutes"], ["900", "15 minutes"]], "180")];
const seconds = (c, f) => (c.guarded ? { seconds: Number(f.get("seconds")) } : {});

/** The second card comes out, and the first one stays in its group, speaking LACP. */
const ONE = "way.one.back";

export function setupPage(N) {
  const out = h("div"), wait = h("div", { class: "waiting" }), notes = h("ul", { class: "notes" }), define = btn("Definition…", () => definition());
  let drawn = "", timer = 0, asked = 0;
  const again = async () => { asked = Date.now(); await loadSetup(N); draw(); };
  const thingLine = (id) => id === "way.cards" ? "Two cards for the way to the node" : id === ONE ? "One card for the way to the node, which stays in its group" : id.endsWith(".back") ? `${called(thingOf(id))}: put back as it was before Oxhive` : `${called(thingOf(id))}: ${N.setup.points.find((p) => p.id === id)?.what ?? id}`;

  // Of the way to the node: what the cluster would do, and the time that it may be away.
  const cut = (c) => ({ ...apart(c, (e) => { e.target.closest("dialog").close(); attempt(maintenanceDialog(N)); }), ...counted(c) });
  const repair = (p) => make({ thing: thingOf(p.id), points: [p.id] }, `Repair: ${p.what}`, `Now: ${p.is}. Afterwards: ${p.should}.`);
  async function make(body, title, what) {
    const c = await api(`${N.base}/setup/show`, { method: "POST", body }), second = secondStep(me()), group = cut(c);
    const { ok } = openDialog(title, [h("p", {}, what), shown(c),
      group.fields, guard(c), second.fields, group.count], "Make this change", async (f) => {
      const proof = await second.prove(f);
      try { await group.wait(() => api(`${N.base}/setup/make`, { method: "POST", body: { ...body, sum: c.sum, ...seconds(c, f), ...group.accept, proof } })); } finally { await again(); }
    }, { wide: true });
    ok.disabled = !known(c) || group.refused;
  }
  async function putBack(thing) {
    const c = await api(`${N.base}/setup/back/show`, { method: "POST", body: { thing } }), second = secondStep(me()), group = cut(c);
    const part = texts(c.points).includes(ONE);
    const { ok } = openDialog(part ? "Go back to one card" : `Undo what Oxhive changed: ${called(thing)}`, [h("p", {}, part ? "Only the second card comes out." : "It is left as it was before the first change that was made from here."), shown(c), group.fields, guard(c), second.fields, group.count], part ? "Take it out" : "Put it back", async (f) => {
      const proof = await second.prove(f);
      try { await group.wait(() => api(`${N.base}/setup/back`, { method: "POST", body: { thing, sum: c.sum, ...seconds(c, f), ...group.accept, proof } })); } finally { await again(); }
    }, { wide: true });
    ok.disabled = !known(c) || group.refused;
  }
  const keep = (p) => openDialog(`Keep it so: ${p.what}`, [h("p", {}, `It stays as it is now: ${p.is}. It is not counted as a difference any more, and the reason is shown to whoever looks. If it changes again, it is told again.`),
    field("Reason", "reason", { maxlength: 300, autocomplete: "off", placeholder: "The backups of the office enter this way" })], "Keep it so", async (f) => {
    await api(`${N.base}/setup/kept/${encodeURIComponent(p.id)}`, { method: "PUT", body: { is: p.is, reason: f.get("reason") } });
    await again();
  });
  const unkeep = (p) => attempt(api(`${N.base}/setup/kept/${encodeURIComponent(p.id)}`, { method: "DELETE" }).then(again));
  const zone = (p) => zoneDialog(N, p.is.split(",")[0], N.setup.definition?.zone, again);
  const go = (p) => (p.id === "time.zone" ? p.fix && btn("Change…", () => attempt(zone(p)), "plain", { "aria-label": "Change the time zone" }) : p.id.startsWith("certificate.") ? h("a", { class: "btn plain", href: `${N.link}/certificate` }, "Open certificate") : p.fix && btn("Repair…", () => attempt(repair(p)), "plain", { "aria-label": `Repair ${p.what}` }));

  function details(p) {
    const facts = [["State", state(...HOW(p).slice(0, 2))], ["Now", p.is], ["It should be", p.should], ["Differs since", p.since && `${date(p.since)}, or before if nobody was looking`],
      ["Kept so by", p.kept?.holds && `${p.kept.by}, ${date(p.kept.at)}`], ["Reason", p.kept?.holds && p.kept.reason]];
    const act = (label, f) => btn(label, () => { dlg.close(); f(); });
    const { dlg } = openDialog(p.what, [h("p", {}, p.why), h("dl", { class: "facts" }, facts.filter(([, v]) => v).map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v)))),
      p.kept && !p.kept.holds && h("p", {}, `${p.kept.by} chose to keep it when it was "${p.kept.is}", because: ${p.kept.reason}. It has changed since.`),
      p.notes.length > 0 && h("ul", { class: "notes" }, p.notes.map((n) => h("li", {}, n))), p.unfixed && h("p", { class: "muted" }, `${p.good === null ? "It is not known because" : "It is not repaired from here:"} ${p.unfixed}.`),
      p.good === false && h("div", { class: "line" }, p.fix && (p.id === "time.zone" ? act("Change…", () => attempt(zone(p))) : act("Repair…", () => attempt(repair(p)))), kept(p) ? act("Tell it again", () => unkeep(p)) : act("Keep it so…", () => keep(p)))], "Close", () => {}, { wide: true, only: true });
  }

  /** The same for several nodes. What each one keeps, and why, is of each one. */
  function definition() {
    const d = N.setup.definition ?? { ntp: [], dns: [], ksm: null }, words = (t) => t.split(/[\s,]+/).filter(Boolean);
    const others = N.base ? [] : (N.nodes?.nodes ?? []).filter((n) => n.address);
    const keep = unlessChanged(d.revision, async () => (await api(`${N.base}/setup`)).definition?.revision);
    openDialog("How it should be", [
      h("p", {}, "The rest is the same in every node. Nothing is changed when you save: each node shows what differs, and it is repaired there."),
      field("Servers of time", "ntp", { required: false, value: d.ntp.join(" "), autocomplete: "off", placeholder: "The ones that there are" }),
      field("Servers of names (DNS)", "dns", { required: false, value: d.dns.join(" "), autocomplete: "off", placeholder: "The ones that there are" }),
      select("Equal memory kept once (KSM)", "ksm", [["", "Do not look at it"], ["false", "Off: no machine finds out about another"], ["true", "On: it saves memory when machines are alike"]], d.ksm == null ? "" : String(d.ksm)),
      others.length > 0 && h("fieldset", {}, h("legend", {}, "Also in these nodes, in the place of what they have"), others.map((n) => h("label", { class: "check" }, h("input", { type: "checkbox", name: "node", value: n.fingerprint }), h("span", {}, n.name)))),
    ], "Save", async (f) => {
      const body = { ntp: words(f.get("ntp")), dns: words(f.get("dns")), ksm: f.get("ksm") === "" ? null : f.get("ksm") === "true" };
      await keep((q) => api(`${N.base}/setup/definition${q}`, { method: "PUT", body }));
      // One that does not answer does not stop the rest.
      const bad = (await Promise.all(others.filter((n) => f.getAll("node").includes(n.fingerprint)).map((n) => api(`/at/${n.fingerprint}/setup/definition`, { method: "PUT", body }).then(() => null, (e) => `${n.name}: ${e.message}`)))).filter(Boolean);
      await again();
      if (bad.length) openDialog("It was not saved in every node", h("ul", { class: "notes named" }, bad.map((b) => h("li", {}, b))), "Close", () => {}, { only: true });
    }, { wide: true });
  }

  function waiting() {
    const w = N.setup.pending, left = w ? Math.max(0, Math.round((w.until - Date.now()) / 1000)) : 0;
    clearInterval(timer);
    if (!w) { wait.replaceChildren(); return; }
    const count = h("strong", { role: "timer" }, clock(left)), send = (path) => attempt(api(`${N.base}/setup/${path}`, { method: "POST", body: { id: w.id } }).finally(again));
    redraw(wait, [h("section", { class: "missing", "data-key": w.id }, h("h2", {}, "A change waits for you to confirm it"), h("p", {}, `${w.points.map(thingLine).join(", ")}. ${w.by} made it. It is undone alone in `, count, "."), h("p", {}, TRY[w.thing] ?? TRY.names),
      w.through.length > 0 && h("p", {}, "It has to be confirmed at the address of the node itself, ", h("strong", {}, w.through.join(" or ")), ", without a proxy."),
      h("div", { class: "line" }, btn("It works: keep it", () => send("confirm"), "primary"), btn("Undo it now", () => send("drop"))))]);
    timer = setInterval(() => {
      const s = Math.max(0, Math.round((w.until - Date.now()) / 1000));
      // The one of the page, that may be of a drawing of before.
      wait.querySelector("[role=timer]").textContent = clock(s);
      if (!s || !wait.isConnected) { clearInterval(timer); if (wait.isConnected) setTimeout(() => attempt(again()), 2000); }
    }, 1000);
  }

  const list = table({
    label: "How the node should be", id: (p) => p.id, sort: "state", name: (p) => p.what, open: details,
    columns: [
      { id: "what", label: "What", value: (p) => `${called(thingOf(p.id))} ${p.what}`, cell: (p) => h("div", { class: "alert-text tight" }, p.what, h("small", {}, called(thingOf(p.id)))) },
      { id: "state", label: "State", value: (p) => HOW(p)[2], sig: (p) => `${HOW(p)} ${p.kept?.reason} ${p.is}`, cell: (p) => h("div", { class: "alert-text" }, state(...HOW(p).slice(0, 2)), h("small", { class: "only-narrow" }, p.is), kept(p) && h("small", {}, p.kept.reason)) },
      { id: "is", label: "Now", hide: "narrow", value: (p) => p.is, cell: (p) => h("div", { class: "alert-text tight" }, p.is) },
      { id: "should", label: "It should be", hide: "narrow", value: (p) => p.should, cell: (p) => h("div", { class: "alert-text tight" }, p.should) },
      { id: "since", label: "Since", hide: "medium", value: (p) => p.since ?? 0, cell: (p) => (p.since ? date(p.since) : "") },
      { id: "act", label: "", value: () => 0, sig: (p) => `${HOW(p)} ${p.is} ${p.fix}`, cell: (p) => h("div", { class: "line" }, ((p.good === false && !kept(p)) || p.id === "time.zone") && go(p), btn("Details", () => details(N.setup.points?.find((x) => x.id === p.id) ?? p), "plain", { "aria-label": `Details of ${p.what}` })) },
    ],
    empty: () => h("p", {}, "There is nothing to look at."),
  });

  const ENDED = { expired: "Nobody confirmed it in time, so it was undone", dropped: "It was undone before it was confirmed", returned: "It was put back as it was", made: "Changed", confirmed: "Changed and confirmed" };
  const history = h("section", { class: "panel" }), road = h("div");
  let way = "";
  function draw() {
    const s = N.setup, linux = onLinux(N);
    define.hidden = s.state !== "ok" || Boolean(s.problem);
    if (s.state !== drawn) {
      drawn = s.state;
      out.replaceChildren(...(s.state === "ok" ? [list.el, road, history] : [s.state === "old" ? off("That node does not tell how it is set up", "It runs an older version.", "Its machines are not affected.")
        : s.state === "absent" ? (linux ? off("Nobody looks at how the node is set up", "Whether its clock is right, who enters by SSH and the rest of its system is not known, neither good nor bad. A small service with permissions of root can tell it, and repair it when you accept the exact change.", "The machines are not affected.", [["Start it. It needs the package of Oxhive.", "sudo systemctl enable --now oxhive-keeper"]])
          : off("This is only looked at on Linux", "How the system of this node is set up is not known, neither good nor bad.", "The machines are not affected."))
        : off("How the node is set up is not known", s.message, "The machines are not affected.", linux && [["See what the service says.", "journalctl -u oxhive-keeper -n 50 --no-pager"]])]));
    }
    if (s.state !== "ok") { clearInterval(timer); wait.replaceChildren(); notes.replaceChildren(); notes.hidden = true; return; }
    waiting();
    const late = s.last.filter((l) => l.how === "expired" && Date.now() / 1000 - l.at < 86400);
    redraw(notes, [s.problem && h("li", { class: "bad" }, `${s.problem}.`), ...late.map((l) => h("li", {}, `${called(l.thing)}: nobody confirmed the change in time, so it was undone (${date(l.at)}).`)), ...s.last.flatMap((l) => l.left.map((x) => h("li", { class: "bad" }, `Not put back: ${x}.`))),
      ...s.last.filter((l) => l.stays && s.way?.one).map((l) => h("li", {}, `${l.stays}.`))]);
    notes.hidden = !notes.hasChildNodes();
    list.set(s.points);
    const undo = s.undo.includes("way"), waits = Boolean(s.pending), now = JSON.stringify([s.way, undo, waits]);
    if (now !== way) {
      way = now;
      redraw(road, [wayPanel(s.way, { waits, undo, back: () => putBack("way"),
        repair: (cards) => make({ thing: "way", points: ["way.cards"], cards }, "Use two cards for the way to the node", `The node is reached through ${cards.card} now. Afterwards, through ${cards.mode === "lacp" ? `${cards.card} and ${cards.with} at once` : `${cards.with}, and ${cards.card} waits`}.`) })]);
    }
    history.hidden = !s.last.length;
    redraw(history, [h("header", {}, h("h2", {}, "Changed from here")), h("ul", {}, [...s.last].sort((a, b) => b.at - a.at).map((l) => h("li", { "data-key": l.thing }, h("div", { class: "grow" }, called(l.thing), h("small", {}, ` ${l.how === "returned" && l.points.includes(ONE) ? "Back to one card, which stays in its group" : ENDED[l.how] ?? capital(String(l.how))}${l.by ? `, ${l.by}` : ""}, ${date(l.at)}`)),
      s.undo.includes(l.thing) && !(l.thing === "way" && s.way?.one?.heard) && btn("Undo…", () => attempt(putBack(l.thing)), "plain", { "aria-label": `Undo what was changed: ${called(l.thing)}` }))))]);
  }
  return {
    el: [head("How it should be", h("p", { class: "muted" }, "The system of this node under Oxhive. Nothing is changed by itself: you see the exact change first, and it can be undone"), define), wait, notes, out],
    async update() { if (!N.setup || Date.now() - asked > 20000) await again(); },
    stop() { clearInterval(timer); },
  };
}
