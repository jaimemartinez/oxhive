// What Oxhive is doing and what it did. In the bar there are only a few words: something going on, or
// something that failed and nobody has seen yet. What went well is only told to who asks.

import { api, attempt, btn, capital, clock, date, duration, h, head, icon, pct, plural, redraw, save, saved, state } from "./lib.js";
import { meter, table } from "./widgets.js";
import { fleet } from "./nodes.js";
import { everywhere, isBox } from "./users.js";
import { actions, nameOf } from "./machines.js";
import { containerActions, containerRows } from "./containers.js";

const TASK = { running: ["busy", "In progress"], ok: ["running", "Done"], error: ["failed", "Failed"] };
/** The machine or the container that it is about, if it is still there. */
const machineOf = (t) => (t.vm === null ? null : (isBox(t.vm) ? containerRows(t.home) : t.home.vms).find((v) => v.id === t.vm));
const subject = (t) => (t.vm === null ? "" : nameOf(t.vm, t.home) ?? `${isBox(t.vm) ? "container" : "machine"} ${t.vm}`);
const words = (t) => `${capital(t.action)}${subject(t) && ` ${subject(t)}`}`;
const when = (s) => (Date.now() / 1000 - s < 43200 ? clock(s) : date(s));

/** What the machine or the container says of the work, with how to stop it. */
const WORK = { "back up": ["backup", "/backups/cancel"], "copy to": ["clone", "/clone/cancel"], "create linked": ["clone", "/clone/cancel"], export: ["export", "/export/cancel"], "move disk": ["disk_move", "/move/cancel"], migrate: ["migration", "/migrate/cancel"] };
function work(t) {
  const vm = machineOf(t);
  if (vm?.container) {
    const p = t.action === "back up" && vm.container.backup, stop = p && containerActions(vm).find((a) => a.label === "Cancel backup" && !a.why);
    return p ? { share: p.total ? Math.min(99, (p.done / p.total) * 100) : null, cancel: stop?.run, can: Boolean(stop) } : null;
  }
  const kind = vm && Object.keys(WORK).find((k) => t.action.startsWith(k)), p = kind && vm[WORK[kind][0]];
  return p ? { share: p.total ? Math.min(99, (p.done / p.total) * 100) : null, cancel: () => attempt(api(`${vm.url}${WORK[kind][1]}`, { method: "POST" })), can: actions(vm).edit?.why === undefined || kind === "back up" } : null;
}
/** The same action, if it can be asked for again without anything else to fill in. */
const AGAIN = { start: "start", "shut down": "shutdown", restart: "reboot", pause: "pause", resume: "start", "back up": "backup", "release unused space": "trim" };
function again(t) {
  const vm = machineOf(t);
  if (vm?.container) return (AGAIN[t.action] && containerActions(vm).find((a) => !a.why && a.label?.toLowerCase().startsWith(t.action))) || null;
  const a = vm && actions(vm)[AGAIN[t.action]];
  return a && !a.why && a.label.toLowerCase().startsWith(t.action.split(" ")[0]) ? a : null;
}

/** `seen` is the time of the last failure that was looked at, in this browser. */
const seen = () => Number(saved("failures", 0)) || Date.now() / 1000 - 86400;
/** What somebody cancelled did not fail. */
const missed = (tasks) => tasks.filter((t) => t.state === "error" && !/\bcancelled$/i.test(t.message ?? "") && t.ended > seen());

export function activity() {
  const label = h("span", { class: "text" }), mark = h("span", { class: "mark" }), told = h("span", { class: "sr", role: "status" });
  const button = h("button", { type: "button", class: "btn plain doing", "aria-haspopup": "dialog", "aria-expanded": "false", onclick: () => (panel.hidden ? open() : close(true)) }, mark, label);
  const body = h("div", { class: "list" });
  const panel = h("section", { class: "activity", role: "dialog", "aria-label": "Activity", tabindex: -1, hidden: true },
    h("header", {}, h("h2", { class: "grow" }, "Activity"), h("a", { class: "btn plain", href: "#/activity", onclick: () => close() }, "Show all"), btn("Close", () => close(true), "plain")), body);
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
    const w = t.state === "running" ? work(t) : null, redo = t.state === "error" && again(t), vm = machineOf(t);
    const where = [fleet.several() && t.home.name, t.user, when(t.started), t.ended && t.ended - t.started > 1 && !t.message?.startsWith("Cut: ") && `took ${duration(t.ended - t.started)}`].filter(Boolean).join(", ");
    return h("li", { class: t.state, "data-key": `${t.home.name} ${t.id}` }, state(TASK[t.state][0], ""), h("div", { class: "grow" },
      h("div", {}, h("span", { class: "sr" }, `${TASK[t.state][1]}: `), words(t)), t.message && h("p", { class: t.state === "error" ? "error" : "muted" }, t.message), h("small", {}, where),
      w && w.share !== null && h("div", { class: "use" }, meter(w.share, true), pct(w.share)),
      (w || t.state === "error") && h("div", { class: "line" }, w?.can && btn("Cancel", w.cancel, "plain"), redo && btn("Try again", () => { close(); redo.run(); }, "plain"), t.state === "error" && vm && h("a", { class: "btn plain", href: vm.href, onclick: () => close() }, `Open ${vm.settings.name}`))));
  }

  function draw() {
    const running = tasks.filter((t) => t.state === "running"), bad = missed(tasks);
    // Whoever asked for something is told once that it ended.
    if (was && !running.length && !bad.length) done = Date.now();
    was = running.length;
    const share = running.length === 1 ? work(running[0])?.share : null;
    const [kind, text, more] = bad.length ? ["failed", `${bad.length} failed`, running.length ? `, ${running.length} in progress` : ""]
      : running.length ? ["busy", `${running.length === 1 ? words(running[0]) : `${running.length} in progress`}${share ? ` ${pct(share)}` : ""}`]
        : done && Date.now() - done < 6000 ? ["running", "Done"] : ["", "Activity"];
    if (bar !== kind + text + more) {
      bar = kind + text + more;
      redraw(label, [text, h("span", { class: "narrow" }, more ?? "")]);
      redraw(mark, [kind ? state(kind, "") : icon("past")]);
      button.setAttribute("aria-label", kind ? `Activity: ${text}${more ?? ""}` : "Activity");
      button.classList.toggle("quiet", !kind);
      if (kind) told.textContent = text.replace(/ \d+%$/, "");
    }
    if (panel.hidden) return;
    const shown = [...tasks.filter((t) => fresh.has(t.key) || (t.state === "error" && t.ended > seen())), ...running, ...tasks.filter((t) => t.state !== "running" && !fresh.has(t.key) && !(t.state === "error" && t.ended > seen())).slice(0, 12)];
    const now = JSON.stringify(shown.map((t) => [t.key, t.state, t.state === "running" && work(t)?.share?.toFixed(0)]));
    if (now === key) return;
    key = now;
    const focused = body.contains(document.activeElement);
    redraw(body, [shown.length ? h("ul", {}, shown.map(row)) : h("p", { class: "muted" }, "What is done here is listed here, by whoever did it.")]);
    if (focused && !body.contains(document.activeElement)) panel.focus();
  }
  return { button, panel, told, close, update() { tasks = fleet.tasks(); draw(); } };
}

/** What the watch saw, among what was done: whoever asks what happened wants both, in the order in which they were. */
const seenBy = (N) => (N.alerts?.state === "ok" ? [...N.alerts.data.alerts, ...N.alerts.data.ended] : []).map((a) => {
  const id = /^(?:vm_stopped|vm_memory|backup|container_stopped|container_space):(\d+)/.exec(a.key)?.[1];
  return { key: `${N.name} ${a.key} ${a.since}`, home: N, alert: true, state: a.ended ? "ended" : "wrong", action: a.title, message: a.detail, vm: id ? Number(id) : null, user: "", started: a.since, ended: a.ended ?? null };
});
const KIND = { ...TASK, wrong: ["failed", "Wrong now"], ended: ["warn", "Was wrong"] };
/** From when to when, by the clock of whoever looks. */
function between(range) {
  const now = new Date(), at = (days, hour) => new Date(now.getFullYear(), now.getMonth(), now.getDate() + days, hour) / 1000;
  return range === "night" ? [at(-1, 18), Math.min(at(0, 9), now / 1000)] : range === "day" ? [now / 1000 - 86400, now / 1000] : [0, Infinity];
}

/** All that is remembered, for who looks for something. */
export function activityPage() {
  let only = "", range = "";
  const filter = h("input", { type: "search", placeholder: "Filter", "aria-label": "Filter activity", oninput: () => draw() });
  const choice = (label, all, set) => h("div", { class: "ranges", role: "group", "aria-label": label }, all.map(([k, t]) => btn(t, () => { set(k); draw(); }, "plain", { "data-k": k })));
  const kinds = choice("Show", [["", "All"], ["running", "In progress"], ["error", "Failed"]], (k) => { only = k; });
  const times = choice("When", [["", "Any time"], ["night", "Last night"], ["day", "Last 24 hours"]], (k) => { range = k; });
  const sum = h("p", { class: "sum", role: "status", hidden: true });
  const list = table({
    label: "Activity", id: (t) => t.key,
    columns: [
      { id: "state", label: "State", value: (t) => KIND[t.state][1], cell: (t) => state(...KIND[t.state]) },
      { id: "action", label: "What", value: (t) => capital(t.action), sig: (t) => `${t.action} ${t.message}`, cell: (t) => h("div", { class: "alert-text" }, capital(t.action), !t.alert && h("span", { class: "only-narrow" }, subject(t) && ` ${subject(t)}`), t.message && h("small", { class: t.state === "error" ? "error" : "" }, t.message), h("small", { class: "only-narrow" }, when(t.started))) },
      { id: "vm", label: "Machine or container", hide: "narrow", value: subject, cell: (t) => (machineOf(t) ? h("a", { class: "name", href: machineOf(t).href }, subject(t)) : t.vm === null ? "" : `${t.vm}, deleted`) },
      { id: "node", label: "Node", hide: "medium of-node", value: (t) => t.home.name ?? "" },
      { id: "user", label: "By", hide: "narrow", value: (t) => t.user },
      { id: "started", label: "Started", num: true, hide: "narrow", value: (t) => t.started, cell: (t) => h("span", { title: date(t.started) }, when(t.started)) },
      { id: "took", label: "Took", num: true, hide: "medium", value: (t) => (t.ended === null ? -1 : t.ended - t.started), cell: (t) => (t.ended === null ? "" : t.ended === t.started ? "< 1s" : duration(t.ended - t.started)) },
    ],
    empty: () => h("p", {}, "Nothing to show."),
  });
  function draw() {
    for (const [g, now] of [[kinds, only], [times, range]]) [...g.children].forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.k === now)));
    const w = filter.value.toLowerCase().split(/\s+/).filter(Boolean), [from, to] = between(range), done = fleet.tasks();
    const then = [...done, ...fleet.list().flatMap(seenBy)].filter((t) => t.started <= to && (t.ended ?? Infinity) >= from).sort((a, b) => b.started - a.started);
    const is = (...kind) => then.filter((t) => kind.includes(t.state)).length;
    sum.hidden = !range;
    // Of a node that did much, the night may already be forgotten: an empty list would say that nothing happened.
    const short = range && fleet.list().filter((N) => N.tasks.length >= 200 && Math.min(...N.tasks.map((t) => t.started)) > from).map((N) => N.name);
    const text = range ? `From ${date(from)} to ${date(to)}: ${is("error") ? `${is("error")} failed` : "nothing failed"}, ${plural(is("wrong", "ended"), "alert")}, ${is("ok")} done.${short.length ? ` What ${fleet.several() ? short.join(" and ") : "the node"} did first is no longer here: there were more than 200 things.` : ""}` : "";
    if (sum.textContent !== text) sum.textContent = text;
    list.set(then.filter((t) => (!only || t.state === only || (only === "error" && t.alert)) && w.every((x) => `${t.action} ${t.message ?? ""} ${subject(t)} ${t.home.name ?? ""} ${t.user}`.toLowerCase().includes(x))));
  }
  return {
    el: [head("Activity", h("p", { class: "muted" }, "The last 200 things done on each node, and its alerts", everywhere("administrator", "audit-view") && [". Who did what before that is in the ", h("a", { href: "#/audit" }, "audit log")])),
      h("div", { class: "bar" }, times, kinds, h("span", { class: "grow" }), filter), sum, list.el],
    update: draw,
  };
}
