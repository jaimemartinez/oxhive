// What went by in the last weeks, on the networks where somebody asked to keep it.

import { api, ask, attempt, btn, date, h, openDialog, plural, state } from "./lib.js";
import { placeOf } from "./machines.js";
import { guests } from "./users.js";
import { table } from "./widgets.js";

const DAY = 86400, ENOUGH = 600;
const WEEK = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
// The node counts the days in UTC.
const day = (d) => new Date(d * DAY * 1000).toLocaleDateString("en", { dateStyle: "medium", timeZone: "UTC" });
const join = (l) => (l.length < 2 ? l.join("") : `${l.slice(0, -1).join(", ")} and ${l.at(-1)}`);
const some = (l) => (l.length > 6 ? `${l.slice(0, 6).join(", ")} and ${l.length - 6} more` : join(l));
const time = (s) => (s >= 3600 ? `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min` : `${Math.floor(s / 60)} min`);

/** What it does not say is as important as what it says. */
export function covered(a, name) {
  const { days, missing } = a, out = [];
  if (!days.length) return [a.on ? "Nothing has been written down yet: it is done every five minutes." : "Nothing was kept."];
  const first = days[0].day, last = days.at(-1).day, all = last - first + 1;
  out.push(`From ${day(first)} to ${day(last)}, in UTC. There is something of ${days.length} of ${plural(all, "day")}.`);
  const never = [missing.first_of_month && "a first of the month", missing.end_of_month && "an end of the month", ...missing.weekdays.map((w) => `a ${WEEK[w]}`)].filter(Boolean);
  if (never.length) out.push(`Not covered: ${missing.weekdays.length === 7 ? "not even one day of which at least half was looked at" : join(never)}.`);
  // Of the first day and of the last one, only what is missing in between.
  const holes = days.map((d) => [d.day, d.day === first || d.day === last ? d.gaps.reduce((s, [from, to]) => s + to - from, 0) : DAY - d.seconds]).filter(([, s]) => s >= ENOUGH);
  if (holes.length) out.push(`Missing: ${some(holes.map(([d, s]) => `${time(s)} on ${day(d)}`))}.`);
  if (a.off.length) out.push(`Never connected in all that time: ${some(a.off.map((m) => name(m)))}.`);
  const full = days.filter((d) => d.full), blind = days.filter((d) => d.blind);
  if (full.length) out.push(`There was more than fits at once, so some is missing: ${some(full.map((d) => day(d.day)))}.`);
  if (blind.length) out.push(`The connections that were already open at the start could not be read: ${some(blind.map((d) => day(d.day)))}.`);
  if (a.trimmed !== null) out.push(`What there was up to ${day(a.trimmed)} was deleted because it took too much space.`);
  if (a.more) out.push(`${plural(a.more, "conversation")} seen on fewer days ${a.more === 1 ? "is" : "are"} not in the list.`);
  return out;
}

/** `allow` opens a new rule with what was stopped already written. */
export function history(S, networks, allow) {
  const url = `${S.base}/networks/seen`, at = (n) => `${url}/${encodeURIComponent(n)}`;
  const machine = (vm) => guests(S).find((v) => `vm-${v.id}` === vm);
  const named = (m) => machine(m.vm)?.settings.name ?? m.name ?? m.vm ?? m.card;
  const who = (e, vm) => machine(vm)?.settings.name ?? vm ?? (e.card ? "Machine of another node, or deleted" : "");
  const call = (l) => `${[who(l.from, l.from_vm), l.from.ip].filter(Boolean).join(" ")} to ${who(l.to, l.to_vm) || l.to.ip} on ${l.service}`;
  const cell = (e, vm) => h("span", {}, machine(vm) ? h("a", { href: placeOf(machine(vm).id, S) }, who(e, vm)) : who(e, vm), " ", h("small", { class: "num" }, e.ip.split(/(?<=:)/).flatMap((p) => [p, h("wbr")])));
  const key = (l) => [l.from.card, l.from.ip, l.to.card, l.to.ip, l.service].join(" ");
  const lines = table({
    label: "What was seen", id: key,
    columns: [
      { id: "from", label: "Who called", value: (l) => `${who(l.from, l.from_vm)} ${l.from.ip}`, cell: (l) => cell(l.from, l.from_vm) },
      { id: "to", label: "To", value: (l) => `${who(l.to, l.to_vm)} ${l.to.ip}`, cell: (l) => cell(l.to, l.to_vm) },
      { id: "service", label: "Service", value: (l) => l.service, cell: (l) => h("span", {}, l.service, l.before && h("small", { class: "muted" }, " was already open")) },
      { id: "days", label: "Days", num: true, value: (l) => l.days },
      { id: "last", label: "Last", hide: "narrow", value: (l) => l.last, cell: (l) => h("span", {}, date(l.last)) },
    ],
    empty: () => h("p", {}, "Nobody was seen"),
  });
  const refused = table({
    label: "What was stopped", id: key,
    columns: [
      { id: "from", label: "Who called", value: (l) => `${who(l.from, l.from_vm)} ${l.from.ip}`, cell: (l) => cell(l.from, l.from_vm) },
      { id: "to", label: "To", value: (l) => `${who(l.to, l.to_vm)} ${l.to.ip}`, cell: (l) => cell(l.to, l.to_vm) },
      { id: "service", label: "Service", value: (l) => l.service },
      { id: "days", label: "Days", num: true, value: (l) => l.days },
      { id: "last", label: "Last", hide: "narrow", value: (l) => l.last, cell: (l) => h("span", {}, date(l.last)) },
      { id: "actions", label: "", value: () => 0, cell: (l) => h("span", {}, allow && l.to_vm && /^(tcp|udp|icmp)/.test(l.service) && btn("Allow…", () => allow(l), "plain", { "aria-label": `Allow ${call(l)}` })) },
    ],
    empty: () => h("p", {}, "Nothing was stopped in the time that was looked at"),
  });
  const about = h("div", { class: "muted" }), box = h("div", { hidden: true }, about, lines.el, h("h3", {}, "What the rules stopped"), h("p", { class: "muted" }, "Those who called and did not get through, the last first. Somebody trying every port is here too. Why does this not arrive? says which rule is missing: it may be one of what may leave."), refused.el);
  let open = null, asked = 0;

  const turn = (n, on) => api(at(n), { method: "PUT", body: { on } }).then(look);
  const start = (n) => openDialog(`Keep what is seen on ${n}`, [
    h("p", {}, "For 35 days this node keeps who called whom and on which port. Not what was said, nor the names of the sites."),
    h("p", {}, "Of addresses outside, only their block is kept. Only administrators can see it, and whoever looks is written in the audit log."),
    h("p", { class: "muted" }, "It changes nothing in what may pass."),
  ], "Keep it", () => turn(n, true));
  async function show(n) {
    const mine = ++asked;
    const a = await api(at(n));
    if (mine !== asked) return;
    open = n;
    about.replaceChildren(...[a.fault, `Seen by this node on ${n}. A call by TCP is noted when it was answered; of the rest it is not known whether it was.`, ...covered(a, named)].filter(Boolean).map((t) => h("p", {}, t)));
    lines.set(a.lines);
    lines.el.hidden = !a.lines.length;
    refused.set(a.refused);
    box.hidden = false;
  }
  const list = table({
    label: "Networks where it is kept", id: (r) => r.name,
    columns: [
      { id: "name", label: "Network", value: (r) => r.name },
      { id: "state", label: "What is seen", value: (r) => (r.on ? 1 : 0), cell: (r) => (r.on ? state("running", "Kept for 35 days") : state("stopped", "Not kept")) },
      { id: "actions", label: "", value: () => 0, cell: (r) => h("span", { class: "line" },
        btn("Look", () => attempt(show(r.name)), "plain"),
        r.on ? btn("Stop", () => attempt(turn(r.name, false)), "plain") : btn("Keep…", () => start(r.name), "plain"),
        btn("Delete…", () => ask(`Delete what was seen on ${r.name}`, "It cannot be brought back.", "Delete", async () => {
          await api(at(r.name), { method: "DELETE" });
          if (open === r.name) { open = null; asked++; box.hidden = true; }
        }), "plain")) },
    ],
    empty: () => h("p", {}, "There are no networks"),
  });
  const note = h("p", { class: "muted", role: "status" }), el = h("div", {}, note, list.el, box);

  async function look() {
    try {
      const on = await api(url);
      note.textContent = "";
      list.set(networks().map((name) => ({ name, on: on.includes(name) })));
      list.el.hidden = false;
    } catch (e) {
      note.textContent = e.message;
      list.el.hidden = true;
    }
  }
  return { el, look };
}
