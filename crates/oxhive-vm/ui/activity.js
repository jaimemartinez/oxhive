// What Oxhive is doing and what it did: the tasks. In the bar there are only a few words: something going on, or
// something that failed and nobody has seen yet. What went well is only told to who asks.

import { api, attempt, btn, bytes, capital, clock, date, duration, facts, h, head, icon, pct, plural, redraw, save, saved, state, usedOf } from "./lib.js";
import { meter, table } from "./widgets.js";
import { fleet, reached } from "./nodes.js";
import { everywhere, isBox, limitTo } from "./users.js";
import { actions, nameOf, placeOf } from "./machines.js";
import { containerActions, containerRows } from "./containers.js";

const TASK = { running: ["busy", "In progress"], ok: ["running", "Done"], error: ["failed", "Failed"] };
const CANCELLED = ["stopped", "Cancelled"];
/** What somebody cancelled did not fail. */
const cancelled = (t) => t.state === "error" && (/^(\w+ ){0,3}cancelled\b/i.test(t.message ?? "") || /\bcancelled(?: it)?\.?$/i.test(t.message ?? ""));
const kindOf = (t) => (cancelled(t) ? CANCELLED : t.progress?.waiting ? ["paused", "Waiting"] : TASK[t.state]);

// ---- What it is about ----

/** The machine or the container that it is about, if it is still there. */
const machineOf = (t) => (t.vm === null ? null : (isBox(t.vm) ? containerRows(t.home) : t.home.vms).find((v) => v.id === t.vm));
const subject = (t) => (t.vm === null ? t.about ?? "" : nameOf(t.vm, t.home) ?? t.about ?? `${isBox(t.vm) ? "container" : "machine"} ${t.vm}`);
/** A backup has a number that nobody knows it by: it is known by when it was made. */
const BACKUP = /(?:\bof )?\b(?:\d+-)?(\d{9,11})-[0-9a-f]{16}\b/g;
const dated = (text) => text.replace(/^(delete the backups of the earlier machine) of .*/, "$1").replace(BACKUP, (_, s) => `of ${date(Number(s))}`);
const what = (t) => capital(dated(t.action));
/** All of it in one line. */
function words(t) {
  const of = subject(t);
  if (t.action === "bring a machine" && of) return `Bring ${of}`;
  // Whose the backup is goes before when it was made.
  if (t.vm === null && of && t.action.search(BACKUP) >= 0 && !t.action.startsWith("delete the backups")) return what(t).replace(/\bof /, `of ${of}, `);
  return `${what(t)}${of && ` ${of}`}`;
}
/** One that is not here: it was moved, or it was deleted. */
const lost = (t) => `${subject(t)}${t.action === "migrate" ? "" : ", deleted"}`;
const when = (s) => (Date.now() / 1000 - s < 43200 ? clock(s) : date(s));

// ---- How far it is ----

/** What the machine or the container says of the work, with how to stop it: all there is of a node with an earlier version. */
const WORK = { "back up": ["backup", "/backups/cancel"], "copy to": ["clone", "/clone/cancel"], "create linked": ["clone", "/clone/cancel"], export: ["export", "/export/cancel"], "move disk": ["disk_move", "/move/cancel"], migrate: ["migration", "/migrate/cancel"] };
function told(t) {
  const vm = machineOf(t);
  if (vm?.container) {
    const p = t.action === "back up" && vm.container.backup, stop = p && containerActions(vm).find((a) => a.label === "Cancel backup" && !a.why);
    return p ? { ...p, cancel: stop?.run } : null;
  }
  const kind = vm && Object.keys(WORK).find((k) => t.action.startsWith(k)), p = kind && vm[WORK[kind][0]];
  if (!p) return null;
  const may = actions(vm).edit?.why === undefined || kind === "back up";
  return { done: p.done, total: p.total, cancel: may ? () => attempt(api(`${vm.url}${WORK[kind][1]}`, { method: "POST" })) : null };
}
/** How to stop it. The server only says it to whoever may. Another node could say anything, so it is only one of the requests that stop
 * something, and of that node: with `..` it would be one of this. */
const STOPS = /^(?:POST (?:\/[\w.%~-]+)+\/cancel|DELETE \/downloads\/[\w.%~-]+)$/;
function stops(t) {
  if (!STOPS.test(t.cancel ?? "") || t.cancel.replace(/%2e/gi, ".").includes("..")) return null;
  const [method, path] = t.cancel.split(" ");
  return () => attempt(api(`${t.home.base}${path}`, { method }));
}
/** What is known of one that goes on, or nothing: { done, total, share, doing, waiting, stopping, cancel }. */
function work(t) {
  if (t.state !== "running") return null;
  const p = t.progress ?? told(t), cancel = stops(t) ?? told(t)?.cancel ?? null;
  if (!p) return cancel && { done: 0, total: 0, share: null, cancel };
  return { ...p, doing: p.doing && dated(p.doing), share: p.total && !p.waiting ? Math.min(99, (p.done / p.total) * 100) : null, cancel };
}

/** What each one had done the last times that it was seen, to know how fast it goes. */
const seenAt = new Map(), WINDOW = 60000;
function measure(tasks) {
  const now = Date.now(), here = new Set();
  for (const t of tasks) {
    const p = t.state === "running" ? work(t) : null;
    if (!p?.done || p.waiting) continue;
    here.add(t.key);
    // Another part of the work begins from nothing, and goes at its own pace.
    const part = `${p.total} ${p.doing ?? ""}`;
    let one = seenAt.get(t.key);
    if (!one || one.part !== part || one.all.at(-1).done > p.done) seenAt.set(t.key, one = { part, all: [] });
    if (now - (one.all.at(-1)?.at ?? 0) < 900) continue;
    one.all.push({ at: now, done: p.done });
    while (now - one.all[0].at > WINDOW) one.all.shift();
  }
  for (const key of seenAt.keys()) if (!here.has(key)) seenAt.delete(key);
}
const between = (a, b) => (b.at > a.at ? ((b.done - a.done) / (b.at - a.at)) * 1000 : 0);
/** Bytes each second, and the seconds that are left. Neither is told before it is known, nor the seconds while the pace changes a lot. */
function pace(t, p) {
  const all = seenAt.get(t.key)?.all ?? [];
  if (all.length < 3 || all.at(-1).at - all[0].at < 5000) return {};
  const speed = between(all[0], all.at(-1)), half = all[Math.floor(all.length / 2)], late = between(half, all.at(-1));
  const even = all.at(-1).at - all[0].at >= 15000 && late > speed / 2 && late < speed * 2;
  return { speed, left: speed > 0 && even && p.total > p.done ? (p.total - p.done) / speed : null };
}
/** Rounded as much as it is worth. */
const left = (s) => (s < 60 ? "less than a minute left" : s < 3600 ? `about ${plural(Math.round(s / 60), "minute")} left` : s < 86400 ? `about ${duration(Math.round(s / 600) * 600)} left` : "more than a day left");
function figures(t, p) {
  if (p.waiting || !p.done) return "";
  const { speed, left: rest } = pace(t, p);
  return [p.total >= p.done ? usedOf(p.done, p.total) : bytes(p.done), speed && `${bytes(speed)}/s`, rest && left(rest)].filter(Boolean).join(", ");
}

/** The same action, if it can be asked for again without anything else to fill in. */
const AGAIN = { start: "start", "shut down": "shutdown", restart: "reboot", pause: "pause", resume: "start", "back up": "backup", "release unused space": "trim" };
function again(t) {
  const vm = machineOf(t);
  if (vm?.container) return (AGAIN[t.action] && containerActions(vm).find((a) => !a.why && a.label?.toLowerCase().startsWith(t.action))) || null;
  const a = vm && actions(vm)[AGAIN[t.action]];
  return a && !a.why && a.label.toLowerCase().startsWith(t.action.split(" ")[0]) ? a : null;
}

/** One that goes on, the same above and on its page. */
function advance(t, w) {
  const text = w && figures(t, w);
  return [w?.stopping ? h("p", { class: "muted" }, "It is being cancelled") : (w?.doing || t.message) && h("p", { class: "muted" }, w?.doing || t.message),
    (w?.share ?? null) !== null && h("div", { class: "use" }, meter(w.share, true), pct(w.share), text && h("span", { class: "muted" }, text)),
    (w?.share ?? null) === null && text && h("div", { class: "use muted" }, text)];
}
const whose = (t) => [fleet.several() && t.home.name, t.user === "oxhive" ? "by itself" : t.user].filter(Boolean).join(", ");
const cancelButton = (t, w) => w?.cancel && !w.stopping && btn("Cancel", w.cancel, "plain", { "aria-label": `Cancel: ${words(t)}` });
/** What is seen of it, to know whether something changed. */
const looks = (t) => { const w = work(t); return w && [w.share?.toFixed(0), figures(t, w), w.doing, w.waiting, w.stopping, Boolean(w.cancel)]; };
/** Those that wait go below those that advance. */
const underWay = (tasks) => tasks.filter((t) => t.state === "running").sort((a, b) => Boolean(a.progress?.waiting) - Boolean(b.progress?.waiting));

/** `seen` is the time of the last failure that was looked at, in this browser. */
const seen = () => Number(saved("failures", 0)) || Date.now() / 1000 - 86400;
const missed = (tasks) => tasks.filter((t) => t.state === "error" && !cancelled(t) && t.ended > seen());

export function activity() {
  const label = h("span", { class: "text" }), mark = h("span", { class: "mark" }), told = h("span", { class: "sr", role: "status" });
  const button = h("button", { type: "button", class: "btn plain doing", "aria-haspopup": "dialog", "aria-expanded": "false", onclick: () => (panel.hidden ? open() : close(true)) }, mark, label);
  const body = h("div", { class: "list" });
  const panel = h("section", { class: "activity", role: "dialog", "aria-label": "Tasks", tabindex: -1, hidden: true },
    h("header", {}, h("h2", { class: "grow" }, "Tasks"), h("a", { class: "btn plain", href: "#/tasks", onclick: () => close() }, "Show all"), btn("Close", () => close(true), "plain")), body);
  let tasks = [], fresh = new Set(), done = null, was = 0, key = "", bar = "";

  function open() {
    // Those that are new now stay on top while it is open.
    fresh = new Set(missed(tasks).map((t) => t.key));
    panel.hidden = false;
    button.setAttribute("aria-expanded", "true");
    key = "";
    save("failures", String(Math.max(0, ...tasks.map((t) => t.ended ?? 0), Date.now() / 1000 - 1)));
    draw();
    panel.focus();
  }
  function close(back) {
    if (panel.hidden) return;
    panel.hidden = true;
    button.setAttribute("aria-expanded", "false");
    if (back) button.focus();
    draw();
  }
  panel.addEventListener("keydown", (e) => { if (e.key === "Escape") { e.stopPropagation(); close(true); } });
  document.addEventListener("pointerdown", (e) => { if (!panel.contains(e.target) && !button.contains(e.target)) close(); }, true);

  function row(t) {
    const w = work(t), redo = t.state === "error" && again(t), vm = machineOf(t), kind = kindOf(t);
    const where = [whose(t), t.state === "running" ? `since ${when(t.started)}` : when(t.started), t.ended && t.ended - t.started > 1 && !t.message?.startsWith("Cut: ") && `took ${duration(t.ended - t.started)}`].filter(Boolean).join(", ");
    return h("li", { class: t.state, "data-key": t.key }, state(kind[0], ""), h("div", { class: "grow" },
      h("div", {}, h("span", { class: "sr" }, `${kind[1]}: `), h("a", { href: t.href, onclick: () => close() }, words(t))), t.state === "running" ? advance(t, w) : t.message && h("p", { class: t.state === "error" && !cancelled(t) ? "error" : "muted" }, t.message), h("small", {}, where),
      (w?.cancel || t.state === "error") && h("div", { class: "line" }, cancelButton(t, w), redo && btn("Try again", () => { close(); redo.run(); }, "plain"), t.state === "error" && vm && h("a", { class: "btn plain", href: vm.href, onclick: () => close() }, `Open ${vm.settings.name}`))));
  }

  function draw() {
    const running = underWay(tasks), bad = missed(tasks);
    // Whoever asked for something is told once that it ended.
    if (was && !running.length && !bad.length) done = Date.now();
    was = running.length;
    const share = running.length === 1 ? work(running[0])?.share : null;
    const [kind, text, more] = bad.length ? ["failed", `${bad.length} failed`, running.length ? `, ${running.length} in progress` : ""]
      : running.length ? ["busy", `${running.length === 1 ? words(running[0]) : `${running.length} in progress`}${share ? ` ${pct(share)}` : ""}`]
        : done && Date.now() - done < 6000 ? ["running", "Done"] : ["", "Tasks"];
    if (bar !== kind + text + more) {
      bar = kind + text + more;
      redraw(label, [text, h("span", { class: "narrow" }, more ?? "")]);
      redraw(mark, [kind ? state(kind, "") : icon("tasks")]);
      button.setAttribute("aria-label", kind ? `Tasks: ${text}${more ?? ""}` : "Tasks");
      button.classList.toggle("quiet", !kind);
      if (kind) told.textContent = text.replace(/ \d+%$/, "");
    }
    if (panel.hidden) return;
    askFar(running);
    const shown = [...tasks.filter((t) => fresh.has(t.key) || (t.state === "error" && t.ended > seen())), ...running, ...tasks.filter((t) => t.state !== "running" && !fresh.has(t.key) && !(t.state === "error" && t.ended > seen())).slice(0, 12)];
    const now = JSON.stringify(shown.map((t) => [t.key, t.state, t.about, t.state === "running" && [t.message, looks(t)]]));
    if (now === key) return;
    key = now;
    const focused = body.contains(document.activeElement);
    redraw(body, [shown.length ? h("ul", {}, shown.map(row)) : h("p", { class: "muted" }, "What is done here is listed here, by whoever did it.")]);
    if (focused && !body.contains(document.activeElement)) panel.focus();
  }
  return { button, panel, told, close, update() { tasks = fleet.tasks(); measure(tasks); draw(); } };
}

/** What the watch saw, among what was done: whoever asks what happened wants both, in the order in which they were. */
const seenBy = (N) => (N.alerts?.state === "ok" ? [...N.alerts.data.alerts, ...N.alerts.data.ended] : []).map((a) => {
  const id = /^(?:vm_stopped|vm_memory|backup|container_stopped|container_space):(\d+)/.exec(a.key)?.[1];
  return { key: `${N.name} ${a.key} ${a.since}`, home: N, alert: true, state: a.ended ? "ended" : "wrong", action: a.title, message: a.detail, vm: id ? Number(id) : null, user: "", started: a.since, ended: a.ended ?? null };
});
const KIND = { wrong: ["failed", "Wrong now"], ended: ["warn", "Was wrong"] };
const stateOf = (t) => KIND[t.state] ?? kindOf(t);
/** From when to when, by the clock of whoever looks. */
function hours(range) {
  const now = new Date(), at = (days, hour) => new Date(now.getFullYear(), now.getMonth(), now.getDate() + days, hour) / 1000;
  return range === "night" ? [at(-1, 18), Math.min(at(0, 9), now / 1000)] : range === "day" ? [now / 1000 - 86400, now / 1000] : [0, Infinity];
}

/** Of the tasks of another node its list only says what anybody there may see. How to stop one, and from where it comes, is asked for
 * whoever looks, a few at a time. */
const known = new Map();
function askFar(tasks) {
  for (const t of tasks.slice(0, 20)) {
    if (!t.home.base || !reached(t.home) || t.cancel) continue;
    const had = known.get(t.key);
    if (had) Object.assign(t, had.more);
    if (had && Date.now() - had.at < 8000) continue;
    const one = { at: Date.now(), more: had?.more };
    known.set(t.key, one);
    api(`${t.home.base}/tasks/${t.id}`).then((v) => { one.more = Object.fromEntries(["cancel", "place"].filter((k) => v[k]).map((k) => [k, v[k]])); }, () => {});
  }
  for (const key of known.keys()) if (!tasks.some((t) => t.key === key)) known.delete(key);
}

/** All that goes on, apart from all that is remembered. */
export function activityPage() {
  let only = "", range = "", key = null;
  const now = h("div", { class: "under-way" });
  const filter = h("input", { type: "search", placeholder: "Filter", "aria-label": "Filter tasks", oninput: () => draw() });
  const choice = (label, all, set) => h("div", { class: "ranges", role: "group", "aria-label": label }, all.map(([k, t]) => btn(t, () => { set(k); draw(); }, "plain", { "data-k": k })));
  const kinds = choice("Show", [["", "All"], ["error", "Failed"]], (k) => { only = k; });
  const times = choice("When", [["", "Any time"], ["night", "Last night"], ["day", "Last 24 hours"]], (k) => { range = k; });
  const sum = h("p", { class: "sum", role: "status", hidden: true });
  const list = table({
    label: "What ended", id: (t) => t.key,
    columns: [
      { id: "state", label: "State", value: (t) => stateOf(t)[1], cell: (t) => state(...stateOf(t)) },
      { id: "action", label: "What", value: what, sig: (t) => `${t.action} ${t.message} ${t.place} ${subject(t)}`, cell: (t) => h("div", { class: "alert-text" }, t.alert ? what(t) : h("a", { href: t.href }, what(t)), !t.alert && h("span", { class: "only-narrow" }, subject(t) && ` ${subject(t)}`),
        t.place && h("small", {}, t.place), t.message && h("small", { class: t.state === "error" && !cancelled(t) ? "error" : "" }, t.message), h("small", { class: "only-narrow" }, when(t.started))) },
      { id: "vm", label: "Machine or container", hide: "narrow", value: subject, sig: (t) => `${subject(t)} ${machineOf(t)?.href} ${t.made?.id}`, cell: (t) => { const to = placeFor(t); return to ? h("a", { class: "name", href: to }, subject(t)) : t.vm === null ? subject(t) : lost(t); } },
      { id: "node", label: "Node", hide: "medium of-node", value: (t) => t.home.name ?? "" },
      { id: "user", label: "By", hide: "narrow", value: (t) => t.user },
      { id: "started", label: "Started", num: true, hide: "narrow", value: (t) => t.started, cell: (t) => h("span", { title: date(t.started) }, when(t.started)) },
      { id: "took", label: "Took", num: true, hide: "medium", value: (t) => (t.ended === null ? -1 : t.ended - t.started), cell: (t) => (t.ended === null ? "" : t.ended === t.started ? "< 1s" : duration(t.ended - t.started)) },
    ],
    empty: () => h("p", {}, "Nothing to show."),
  });
  function row(t) {
    const w = work(t), kind = kindOf(t);
    return h("li", { "data-key": t.key }, state(kind[0], ""), h("div", { class: "grow" },
      h("div", {}, h("span", { class: "sr" }, `${kind[1]}: `), h("a", { href: t.href }, words(t)), t.place && h("small", {}, ` ${t.place}`)), advance(t, w), h("small", {}, `${whose(t)}, since ${when(t.started)}`)), cancelButton(t, w));
  }
  function draw() {
    const all = fleet.tasks(), running = underWay(all);
    askFar(running);
    const is = JSON.stringify(running.map((t) => [t.key, t.message, t.about, t.place, looks(t)]));
    if (is !== key) { key = is; redraw(now, [running.length ? h("ul", {}, running.map(row)) : h("p", { class: "muted" }, "Nothing is going on.")]); }
    for (const [g, now] of [[kinds, only], [times, range]]) [...g.children].forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.k === now)));
    const w = filter.value.toLowerCase().split(/\s+/).filter(Boolean), [from, to] = hours(range);
    const then = [...all.filter((t) => t.state !== "running"), ...fleet.list().flatMap(seenBy)].filter((t) => t.started <= to && (t.ended ?? Infinity) >= from).sort((a, b) => b.started - a.started);
    const many = (...kind) => then.filter((t) => kind.includes(t.state) && !cancelled(t)).length;
    sum.hidden = !range;
    // Of a node that did much, the night may already be forgotten: an empty list would say that nothing happened.
    const short = range && fleet.list().filter((N) => N.tasks.length >= 200 && Math.min(...N.tasks.map((t) => t.started)) > from).map((N) => N.name);
    const text = range ? `From ${date(from)} to ${date(to)}: ${many("error") ? `${many("error")} failed` : "nothing failed"}, ${plural(many("wrong", "ended"), "alert")}, ${many("ok")} done.${short.length ? ` What ${fleet.several() ? short.join(" and ") : "the node"} did first is no longer here: there were more than 200 things.` : ""}` : "";
    if (sum.textContent !== text) sum.textContent = text;
    list.set(then.filter((t) => (!only || t.alert || (t.state === only && !cancelled(t))) && w.every((x) => `${what(t)} ${t.message ?? ""} ${t.place ?? ""} ${subject(t)} ${t.home.name ?? ""} ${t.user}`.toLowerCase().includes(x))));
  }
  return {
    el: [head("Tasks", h("p", { class: "muted" }, "What is being done, and the last 200 things that were done on each node, with its alerts", everywhere("administrator", "audit-view") && [". Who did what before that is in the ", h("a", { href: "#/audit" }, "audit log")])),
      h("section", { "aria-label": "Going on now" }, h("h2", {}, "Going on now"), now), h("h2", { class: "gap" }, "Ended"),
      h("div", { class: "bar" }, times, kinds, h("span", { class: "grow" }), filter), sum, list.el],
    update: draw,
  };
}

/** The page of the machine that it is about, or of the one that it made. */
const placeFor = (t) => machineOf(t)?.href ?? (t.vm === null && t.made && nameOf(t.made.id, t.home) ? placeOf(t.made.id, t.home) : null);

/** What can be done about what failed, where what the server said does not tell it already. */
const HELP = [
  [/\b(?:sum|SHA-256) (?:is|was) not\b/, "Download it again, or check the sum that was given.", ["/isos", "Open Images"]],
  [/^Not enough (?:free )?memory/, "Shut down another machine, or give this one less memory.", null],
  [/^Not enough (?:free )?space|^There is not enough (?:free )?space|does not have enough free space|filled up while|No space left/, "Free some space, or choose another location.", ["/storage", "Open Storage"]],
  [/^Cannot connect to |^Location .* does not answer(?: in time)?$/, "Check that the other side is on and that this node reaches it by the network, and ask again.", null],
];

/** One task, by its number: `#/tasks/123`, and `#/node/NAME/tasks/123` of another node. */
export function taskPage(N, id) {
  const place = h("div", { class: "task" }), title = h("h1", {}, "Task");
  let t = null, asked = 0, gone = false, key = "";
  function draw() {
    if (gone && !t) { title.textContent = "Task"; redraw(place, [h("p", {}, "It is not here any more. Only the last 200 of each node are kept.")]); return; }
    if (!t) return;
    const w = work(t), kind = kindOf(t), vm = machineOf(t), redo = t.state === "error" && again(t), help = t.state === "error" && !cancelled(t) && HELP.find(([re]) => re.test(t.message ?? "")), made = t.made && nameOf(t.made.id, N);
    const now = JSON.stringify([t, looks(t), vm?.href, made, Boolean(redo), Math.floor(Date.now() / 60000)]);
    if (now === key) return;
    key = now;
    title.textContent = words(t);
    const to = help?.[2] && limitTo(N.limit, () => everywhere()) ? h("a", { class: "btn plain", href: `${N.link}${help[2][0]}` }, help[2][1]) : null;
    redraw(place, [
      h("p", { role: "status" }, state(...kind)),
      t.state === "running" ? advance(t, w) : t.message && h("p", { class: t.state === "error" && !cancelled(t) ? "error" : "" }, t.message),
      help && h("p", {}, help[1]),
      facts([["Machine or container", subject(t) && (vm ? h("a", { href: vm.href }, subject(t)) : t.vm === null ? subject(t) : lost(t))], ["It made", made && t.vm !== t.made.id && h("a", { href: placeOf(t.made.id, N) }, made)], ["Where", t.place],
        ["Node", fleet.several() && N.name], ["By", t.user === "oxhive" ? "Oxhive, by itself" : t.user], ["Started", date(t.started)], ["Ended", t.ended && date(t.ended)], [t.ended ? "Took" : "Running for", t.ended ? (t.ended - t.started ? duration(t.ended - t.started) : "Less than a second") : duration(Date.now() / 1000 - t.started).replace(/(?<=[mhd]) \d+s$/, "")]].filter(([, v]) => v)),
      (w?.cancel || redo || to) && h("div", { class: "line" }, cancelButton(t, w), redo && btn("Try again", redo.run), to),
    ]);
  }
  /** In the list it is known sooner; the task itself says all that whoever looks may know. */
  async function look() {
    const listed = N.tasks.find((x) => x.id === id);
    if (listed) t = { ...listed, ...(t?.cancel && listed.state === "running" && !listed.cancel ? { cancel: t.cancel } : {}), place: listed.place ?? t?.place, home: N, key: listed.key };
    else if (t?.state !== "running" && t) return;
    if (gone || Date.now() - asked < 2000 || (t && t.state !== "running" && asked)) return;
    asked = Date.now();
    try { t = { ...await api(`${N.base}/tasks/${id}`), home: N, key: listed?.key ?? t?.key ?? `one ${id}` }; gone = false; } catch (e) { if (e.status === 404) gone = true; else if (!e.offline) throw e; }
  }
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("p", {}, h("a", { class: "back", href: "#/tasks" }, "All tasks")), title)), place],
    async update() { await look(); draw(); },
  };
}
