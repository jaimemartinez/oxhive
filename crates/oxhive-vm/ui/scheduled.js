// The page of the rules, and those of an hour: what machines do by themselves. The dates and their words come from the server.

import { api, ask, attempt, btn, changed, field, h, head, openDialog, plural, select, state } from "./lib.js";
import { apart, bothHours } from "./hours.js";
import { menuButton, table } from "./widgets.js";
import { beyond, can } from "./users.js";
import { reached } from "./nodes.js";
import { editReaction, lastOf, showTimes, tryRule, waitsFor, whoMayTell } from "./reactions.js";

const DAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const ACT = { start: "On", stop: "Off", restart: "Restart" };
const NOTE = { jumped: "The clock goes forward over that hour, so it is done at that moment", twice: "That hour happens twice, and it is done the first time" };
const some = (l, most = 5) => (l.length > most ? `${l.slice(0, most).join(", ")} and ${l.length - most} more` : l.join(", "));
const called = (m) => `${m.name} (${m.id})`;
const here = () => { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC"; } catch { return "UTC"; } };
const zones = () => { try { return ["UTC", ...Intl.supportedValuesOf("timeZone")]; } catch { return [here(), "UTC"]; } };
/** When something happens, also by the clock of this computer if that place has another hour. */
const when = (e, zone) => (Number.isFinite(e.at) && apart(zone, e.at) ? bothHours(e.at, zone, `in ${zone}`) : e.text);
const mayMake = (N) => (N.base ? `Rules are made and changed from the page of ${N.name}, not from another node` : !can("operator", "vm-power") && beyond("operator"));

// ---- Making one ----

function read(f) {
  const kind = f.get("kind"), days = f.getAll("day").map(Number), act = f.get("act");
  if (kind !== "once" && !days.length) throw new Error("Choose at least one day");
  const when = kind === "between" ? { kind, days, from: f.get("from"), to: f.get("to") } : kind === "every" ? { kind, act, days, at: f.get("at") } : { kind, act, date: f.get("date"), at: f.get("at") };
  const machines = f.getAll("vm").map(Number), tag = f.get("tag");
  if (f.get("over") === "tag" ? !tag : !machines.length) throw new Error(f.get("over") === "tag" ? "Choose a tag" : "Choose at least one machine");
  const off = kind === "between" || act === "stop";
  return { name: f.get("name").trim(), on: f.get("over") === "tag" ? { tag } : { machines }, when, zone: f.get("zone").trim(), cut_minutes: off && f.get("cut") ? Number(f.get("minutes")) : null };
}

/** What it would do, as it is being written. */
function preview(N, id) {
  const el = h("div", { class: "preview", role: "status" });
  let turn = 0, timer;
  const look = async () => {
    const mine = ++turn;
    let text, zone;
    try {
      const f = new FormData(el.closest("form")), action = read(f);
      // Its name is still to be thought of.
      action.name ||= "New rule";
      zone = action.zone;
      text = await api(`${N.base}/actions/preview`, { method: "POST", body: { action, rule: id ?? null } });
    } catch (e) { text = e; }
    if (mine !== turn) return;
    if (text instanceof Error) return void el.replaceChildren(h("p", { class: "muted" }, text.message));
    const p = text;
    el.replaceChildren(...[
      h("p", {}, h("b", {}, p.words)),
      h("ul", {}, p.next.map((e) => h("li", {}, h("span", {}, when(e, zone), e.note && h("small", {}, NOTE[e.note])), h("small", {}, ACT[e.act])))),
      h("p", {}, p.machines.length ? `It touches ${plural(p.machines.length, "machine")} now: ${some(p.machines.map(called))}.` : "It touches no machine now."),
      p.left.length > 0 && h("p", { class: "error" }, `Not these: ${some(p.left.map((m) => `${called(m)}, ${m.why}`))}.`),
      p.against.map((a) => h("p", { class: "error" }, a.end ? `The time of one of its machines ends on ${a.text}. That is done, and this rule does nothing to it then.` : `${a.name ? `The rule ${a.name}` : "Another rule"} says something else on ${a.text}. Then neither of them does anything.`)),
    ].flat().filter(Boolean));
  };
  return { el, soon: () => { clearTimeout(timer); timer = setTimeout(look, 250); } };
}

export function editRule(N, r, { chosen, done = changed } = {}) {
  const w = r?.when ?? { kind: "between", days: [1, 2, 3, 4, 5], from: "08:00", to: "20:00" }, tags = [...new Set(N.vms.flatMap((v) => v.settings.tags ?? []))].sort();
  const on = new Set(r?.on.machines?.map((m) => m.id) ?? (chosen === undefined ? [] : [chosen])), tag = r?.on.tag;
  if (tag && !tags.includes(tag)) tags.push(tag);
  const hour = (label, name, value) => field(label, name, { type: "time", value });
  const kind = select("What", "kind", [["between", "On between two hours"], ["every", "Every so often"], ["once", "Once"]], w.kind);
  const act = select("Action", "act", [["restart", "Restart"], ["stop", "Shut down"], ["start", "Start"]], w.act ?? "restart");
  const days = h("div", { class: "choices whole days", role: "group", "aria-label": "Days" }, DAYS.map((d, i) => h("label", {}, h("input", { type: "checkbox", name: "day", value: i + 1, checked: (w.days ?? [7]).includes(i + 1) }), d)));
  const from = hour("On at", "from", w.from ?? "08:00"), to = hour("Off at", "to", w.to ?? "20:00"), at = hour("At", "at", w.at ?? "23:30");
  const date = field("Day", "date", { type: "date", value: w.date ?? "" });
  const over = select("Machines", "over", [["machines", "The ones I choose"], ["tag", "Those with a tag or of a project"]], tag ? "tag" : "machines");
  const mine = N.vms.filter((v) => !v.template && (on.has(v.id) || can("operator", "vm-power", v.id)));
  const list = h("div", { class: "choices" }, mine.length ? mine.map((v) => h("label", {}, h("input", { type: "checkbox", name: "vm", value: v.id, checked: on.has(v.id) }), `${v.settings.name} (${v.id})`)) : h("p", { class: "muted" }, "There are no machines that you may start or stop"));
  const which = tags.length ? select("Tag", "tag", tags.map((t) => [t, t]), tag ?? tags[0]) : h("p", { class: "muted" }, "No machine has a tag yet");
  const zone = field("Time zone", "zone", { value: r?.zone ?? here(), list: "time-zones", autocomplete: "off" });
  const cut = select("If a system does not shut down", "cut", [["", "Leave it running after 10 minutes and tell me"], ["yes", "Cut its power"]], r?.cut_minutes ? "yes" : "");
  const minutes = field("After", "minutes", { type: "number", min: 1, max: 120, value: r?.cut_minutes ?? 10 }, "minutes");
  const danger = h("p", { class: "muted" }, "Cutting the power is like pulling the plug: what the system had not written yet is lost.");
  const seen = preview(N, r?.id);
  const show = (el, yes) => { el.hidden = !yes; el.querySelectorAll("input, select").forEach((i) => { i.disabled = !yes; }); };
  const fit = () => {
    const v = (el) => el.querySelector("select").value, k = v(kind), off = k === "between" || v(act) === "stop";
    show(act, k !== "between"); show(days, k !== "once"); show(date, k === "once"); show(at, k !== "between"); show(from, k === "between"); show(to, k === "between");
    show(list, v(over) === "machines"); show(which, v(over) === "tag"); show(cut, off); show(minutes, off && v(cut)); danger.hidden = !(off && v(cut));
  };
  const box = h("div", { class: "fields inner", oninput: () => { fit(); seen.soon(); } },
    field("Name", "name", { maxlength: 60, autocomplete: "off", value: r?.name ?? "", placeholder: "Office hours" }), kind, act, days, date, from, to, at, over, list, which,
    zone, h("datalist", { id: "time-zones" }, zones().map((z) => h("option", { value: z }))), cut, minutes, danger);
  fit();
  openDialog(r ? `Change ${r.name}` : "New rule", [box, seen.el, h("p", { class: "muted" }, "It works with your permission, and only while you have it. It acts at its hours and does not watch in between: a machine that somebody starts or stops stays that way until the next one.")],
    r ? "Save" : "Make the rule", async (f) => { await api(`${N.base}/actions${r ? `/${r.id}` : ""}`, { method: r ? "PUT" : "POST", body: read(f) }); await done(); }, { wide: true });
  seen.soon();
}

// ---- The page ----

const now = (r) => (r.halted ? ["warn", "Paused itself", r.halted] : r.stopped ? ["failed", "Stopped", r.stopped] : r.paused ? ["paused", "Paused"] : r.over ? ["stopped", "Over"] : r.doing ? ["busy", "At work"] : r.notice ? ["warn", "Not everything was done"] : ["running", "Active"]);
const nextOf = (r) => (r.paused || r.stopped ? null : r.next.find((e) => !e.skipped));
const touched = (r) => (r.then ? waitsFor(r) : r.on.tag ? `Tag ${r.on.tag}, ${plural(r.machines.length, "machine")} now` : some(r.on.machines.map((m) => m.name), 3) || "None is left");
/** When it acts next. */
function comes(r) {
  if (r.then) return h("div", { class: "alert-text tight" }, "When it happens");
  const e = nextOf(r);
  const out = !r.paused && r.next[0]?.skipped && r.next[0];
  return h("div", { class: "alert-text tight" }, e && `${ACT[e.act]}, ${when(e, r.zone)}`, e?.note && h("small", {}, NOTE[e.note]), out && h("small", {}, `${when(out, r.zone)} is left out`));
}
/** How the last time went. */
function lastText(r) {
  if (r.then) return lastOf(r);
  const l = r.last;
  if (!l) return "";
  if (l.why) return `${l.text}: ${l.why}`;
  return [`${l.text}: ${l.done ? `${{ start: "started", stop: "shut down", restart: "restarted" }[l.act]} ${plural(l.done, "machine")}` : "nothing to do"}`, l.left > 0 && `${l.left} left as ${l.left === 1 ? "it was" : "they were"}`, l.trouble.length > 0 && `not ${some(l.trouble.map((t) => `${called(t)}, because ${t.why}`), 3)}`].filter(Boolean).join("; ");
}

export function scheduledPage(N) {
  const wrong = h("p", { class: "alert-text error", role: "alert", hidden: true }), make = h("span"), strange = h("div");
  const share = h("div");
  let all = [], said = {}, at = 0;
  const send = (r, what, body) => attempt((async () => { await api(`${N.base}/actions/${r.id}/${what}`, { method: "POST", body }); await load(); })());
  const menu = (r) => {
    const no = !reached(N) && `${N.name} does not answer`, first = r.next[0];
    return [
      { label: "Change…", icon: "edit", why: no || mayMake(N) || (r.when?.kind === "end" && "Its date changes when somebody asks to keep the machine longer, in the catalogue"), run: () => (r.then ? editReaction(N, said, r, { done: load }) : editRule(N, r, { done: load })) },
      r.then && { label: "The last times", icon: "past", run: () => showTimes(N, r) },
      r.then?.what === "tell" && { label: "Try it…", icon: "play", why: no || mayMake(N), run: () => tryRule(N, r, load) },
      first?.skipped ? { label: `Do it after all on ${when(first, r.zone)}`, icon: "check", why: no, run: () => send(r, "skip", { at: null }) }
        : first && { label: `Leave out ${when(first, r.zone)} (${ACT[first.act].toLowerCase()})`, icon: "past", why: no || (r.paused && "It is paused"), run: () => send(r, "skip", { at: first.at }) },
      r.paused ? { label: "Go on with it", icon: "play", why: no || mayMake(N), run: () => send(r, "pause", { paused: false }) } : { label: "Pause", icon: "pause", why: no, run: () => send(r, "pause", { paused: true }) },
      r.notice && { label: "Dismiss the notice", icon: "check", why: no, run: () => send(r, "dismiss") }, null,
      { label: "Delete…", icon: "trash", danger: true, why: no, run: () => ask(`Delete the rule ${r.name}`, r.then ? "It does not act any more. What it has done stays, also its snapshots." : "Its machines stay as they are now, and nothing starts or stops them at these hours any more.", "Delete", async () => { await api(`${N.base}/actions/${r.id}`, { method: "DELETE" }); await load(); }) },
    ].filter((x) => x !== undefined && x !== false);
  };
  const list = table({
    label: "Rules", id: (r) => r.id, sort: "name", name: (r) => r.name, menu,
    columns: [
      { id: "name", label: "Rule", value: (r) => r.name, sig: (r) => JSON.stringify([r.name, r.words, r.zone, r.paused, r.next[0], nextOf(r)]), cell: (r) => h("div", { class: "alert-text" }, r.name, h("small", {}, `${r.words}${r.zone === here() ? "" : ` (${r.zone})`}`), h("div", { class: "only-narrow" }, comes(r))) },
      { id: "state", label: "State", value: (r) => now(r)[1], sig: (r) => now(r).join(), cell: (r) => { const [k, t, why] = now(r); return h("div", { class: "alert-text tight" }, state(k, t), why && h("small", {}, why)); } },
      { id: "on", label: "Machines", hide: "narrow", value: touched, sig: (r) => `${touched(r)} ${JSON.stringify(r.left)}`, cell: (r) => h("div", { class: "alert-text tight" }, touched(r), r.left.length > 0 && h("small", {}, `Not ${some(r.left.map((m) => `${called(m)}, ${m.why}`), 3)}`)) },
      { id: "next", label: "Next", hide: "narrow", value: (r) => nextOf(r)?.at ?? Infinity, sig: (r) => JSON.stringify([r.paused, r.next[0], nextOf(r)]), cell: comes },
      { id: "last", label: "Last time", hide: "medium", value: (r) => (r.then ? r.times[0]?.at : r.last?.at) ?? 0, sig: (r) => lastText(r), cell: (r) => h("div", { class: "alert-text" }, lastText(r)) },
      { id: "owner", label: "With the permission of", hide: "medium", value: (r) => r.owner ?? "Nobody" },
      { id: "more", label: "", value: () => 0, cell: (r) => menuButton(() => menu(all.find((x) => x.id === r.id) ?? r), `Actions for ${r.name}`) },
    ],
    empty: () => h("p", {}, "There are no rules. One starts, shuts down or restarts machines at the hours that you say, like an office that is on from Monday to Friday, or acts when something happens, like sending a message when a backup fails."),
  });
  async function load() {
    at = Date.now();
    const v = await api(`${N.base}/actions`).catch((e) => { if (N.base && e.status === 404) return { wrong: `The version of ${N.name} has no rules like these`, rules: [] }; throw e; });
    [all, said] = [v.rules, v];
    const bad = [v.wrong, v.deaf && `The rules that wait for something to happen are not followed: ${v.deaf}`].filter(Boolean).join(". ");
    [wrong.hidden, wrong.textContent] = [!bad, bad];
    share.replaceChildren(whoMayTell(N, v, load));
    strange.replaceChildren(...(v.strange ?? []).map((r) => h("p", { class: "alert-text" }, `The rule ${r.name} was made by a later version of Oxhive, so it is not followed. `, btn("Delete…", () => ask(`Delete the rule ${r.name}`, "It is not kept for when this node has that version again.", "Delete", async () => { await api(`${N.base}/actions/${r.id}`, { method: "DELETE" }); await load(); }), "plain"))));
    list.set(all);
  }
  return { el: [head("Rules", h("p", { class: "muted" }, "What is done by itself, at an hour or when something happens"), make), wrong, strange, list.el, share], async update() {
    if (reached(N) && Date.now() - at > 10000) await load();
    const why = !reached(N) ? `${N.name} does not answer` : mayMake(N);
    make.replaceChildren(btn("When something happens…", () => editReaction(N, said, undefined, { done: load }), "", { why: why || (!said.events && "Its version only has rules with an hour") }), " ", btn("At an hour…", () => editRule(N, undefined, { done: load }), "primary", { why }));
  } };
}

/** The panel in the page of a machine: what comes next for it. */
export function scheduledPanel(N, id) {
  const el = h("section", { class: "panel", hidden: true });
  let sig = "", at = 0;
  return { el, async update(vm) {
    if (vm.template || !reached(N) || Date.now() - at < 15000) { el.hidden ||= !!vm.template; return; }
    at = Date.now();
    const v = await api(`${N.base}/vms/${id}/actions`).catch(() => null), e = v?.end, s = JSON.stringify(v);
    if (!v || s === sig) return;
    sig = s;
    const make = !mayMake(N) && can("operator", "vm-power", id);
    el.hidden = !v.next.length && !make && !e;
    el.replaceChildren(h("header", {}, h("h2", {}, "Scheduled"), make && btn("New rule", () => { at = 0; editRule(N, undefined, { chosen: id }); }, "plain")),
      !e ? "" : h("p", { class: e.ended && !e.paused ? "error" : "" }, e.paused ? `Its last day was ${e.text}, but an administrator paused that` : e.ended ? `Its time ended on ${e.text}, so it does not start until it has more. It is not deleted.` : `It is kept until ${e.text}. Then it is shut down, and not deleted.`, " ", h("a", { href: "#/requests" }, "Keep it longer")),
      v.next.length ? h("ul", {}, v.next.map((e) => h("li", {}, h("span", { class: "grow" }, `${ACT[e.act]}, ${when(e, e.zone)}`, h("small", {}, [e.rule, e.words].filter(Boolean).join(". ")), e.trouble && h("small", { class: "error" }, `The last time it was not done: ${e.trouble}`)))))
        : !e && h("p", { class: "muted" }, v.wrong ? "The rules cannot be read, so none is followed" : "Nothing at any hour"));
  } };
}
