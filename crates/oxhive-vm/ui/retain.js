// How long the backups stay, what a rule would delete, and those that nobody may delete yet.

import { bothHours } from "./hours.js";
import { api, bytes, date, duration, field, h, openDialog, plural, run, select } from "./lib.js";
import { unlessChanged } from "./together.js";

const KINDS = [["last", "newest"], ["daily", "day"], ["weekly", "week"], ["monthly", "month"], ["yearly", "year"]];
export const WHY = {
  last: "one of the newest", day: "last of its day", week: "last of its week", month: "last of its month", year: "last of its year",
  manual: "made by hand", guarded: "protected or in use", future: "dated in the future", unsure: "not verified, and may be needed", whole: "the last one that is whole",
};

/** The server gives only a number while there is nothing but the newest ones. */
const whole = (keep) => (typeof keep === "number" ? { last: keep } : keep);
/** "the 7 newest, 1 a day for 14 days". */
export function keepText(of) {
  const keep = whole(of);
  const parts = KINDS.filter(([k]) => keep[k]).map(([k, unit]) => (k === "last" ? `the ${keep[k] === 1 ? "newest" : `${keep[k]} newest`}` : `1 a ${unit} for ${plural(keep[k], unit)}`));
  return parts.join(", ");
}
export const protectText = (days) => (days ? `, protected for ${plural(days, "day")}` : "");

export const readKeep = (f) => Object.fromEntries(KINDS.map(([k]) => [k, Number(f.get(k) || 0)]));
/** Days. A node of an earlier version does not say it, and refuses more than this. */
const longest = (S) => S?.backups?.longest_protection ?? 3650;
const readProtect = (f) => (f.get("protect") ? Number(f.get("protect")) : null);

const count = (keep) => (k, label, unit) => field(label, k, { type: "number", min: 0, max: 1000, required: false, value: keep[k] || "", placeholder: "0" }, unit);
export function keepFields(of) {
  const one = count(whole(of));
  return [one("last", "Keep the newest"), one("daily", "One a day for", "days"), one("weekly", "One a week for", "weeks"), one("monthly", "One a month for", "months"), one("yearly", "One a year for", "years")];
}

/** The numbers, and below them what they would do to the backups that there are now. */
function ruleFields(of, protect, most, previewUrl, nameOf) {
  const result = h("div", { class: "preview", role: "status" });
  let turn = 0, timer;
  const look = async () => {
    const mine = ++turn;
    const body = { keep: readKeep(new FormData(box.closest("form"))) };
    try {
      const p = await api(previewUrl, { method: "POST", body });
      if (mine === turn) show(p);
    } catch (e) {
      if (mine === turn) result.replaceChildren(h("p", { class: "muted" }, e.message));
    }
  };
  const row = (i) => h("li", {}, `${date(i.created)}${nameOf ? `, ${nameOf(i.vm) ?? i.vm}` : ""}`, h("small", {}, i.fate === "goes" ? "" : WHY[i.fate] ?? i.fate));
  const list = (title, items, open) => items.length > 0 && h("details", { open }, h("summary", {}, title), h("ul", {}, items.slice(0, 200).map(row), items.length > 200 && h("li", {}, `and ${items.length - 200} more`)));
  const show = (p) => {
    const go = p.items.filter((i) => i.fate === "goes"), stay = p.items.filter((i) => i.fate !== "goes");
    const freed = p.freed === null ? "" : `, which frees ${bytes(p.freed)}`;
    result.replaceChildren(...[
      h("p", {}, !p.items.length ? "There are no backups yet." : go.length ? h("b", {}, `${plural(go.length, "backup")} of ${p.items.length} would go${freed}.`) : `Nothing would go: ${p.items.length === 1 ? "the only one stays" : `the ${p.items.length} there are now stay`}.`),
      go.length > 0 && h("p", { class: "muted" }, "Not when you save, but after the next automatic backup of each machine."),
      list("What would go", go, go.length < 8), list("What stays, and why", stay, false),
    ].filter(Boolean));
  };
  const box = h("fieldset", { oninput: () => { clearTimeout(timer); timer = setTimeout(look, 250); } }, keepFields(of));
  setTimeout(look);
  return [box,
    h("p", { class: "muted" }, "A backup stays if any line wants it. Only verified ones count, only automatic ones go, and days begin at 00:00 UTC."), result,
    h("fieldset", {}, field("Protect new ones", "protect", { type: "number", min: 1, max: most, required: false, value: protect ?? "", placeholder: "Off" }, "days"),
      h("p", { class: "muted" }, PROTECTION))];
}

const PROTECTION = "Until then nobody can delete them from Oxhive, not even an administrator, and no one can shorten it. It does not stop somebody with access to the drive or to the system of the node.";

const hoursOf = (f) => {
  const when = f.get("when");
  return { from: when ? f.get("from") || null : null, until: when === "stretch" ? f.get("until") || null : null, missed: f.get("missed") };
};
export const hoursText = (o) => (!o ? "" : o.until ? `, beginning from ${o.from} to ${o.until}` : `, beginning at ${o.from}`);

/** When they begin, and below it how much could be lost with that. */
function hoursFields(S) {
  const o = S.backups.hours, result = h("div", { class: "preview", role: "status" });
  let turn = 0, timer;
  const look = async () => {
    const f = new FormData(box.closest("form")), every = Number(f.get("every")), hours = hoursOf(f), mine = ++turn;
    from.hidden = !f.get("when");
    until.hidden = f.get("when") !== "stretch";
    missed.hidden = from.hidden;
    if (!every) return result.replaceChildren();
    try {
      const p = await api(`${S.base}/backups/hours/preview`, { method: "POST", body: { every_hours: every, hours } });
      if (mine !== turn) return;
      const short = p?.stretch && p.needs > p.stretch;
      result.replaceChildren(...[
        h("p", {}, h("b", {}, `You could lose up to ${plural(p?.longest_wait_hours ?? every, "hour")} of work.`), " That is the longest that a machine goes without a backup, if each one has its turn."),
        p?.next_at && h("p", { class: "muted" }, `The next time is ${bothHours(p.next_at, p.zone)}. The time zone of the node is ${p.zone}.`),
        p?.zone === "UTC" && h("p", { class: "muted" }, "If that is not the hour of your place, choose the time zone of the node in ", h("a", { href: `${S.link}/setup` }, "How it should be"), "."),
        p?.error && h("p", { class: "bad" }, `${p.error}.`),
        short && h("p", { class: "bad" }, `Too short: by how long the last ones took, one of each takes about ${duration(p.needs)}. Those without a turn go first in the next one.`),
      ].filter(Boolean));
    } catch (e) {
      if (mine === turn) result.replaceChildren(h("p", { class: "bad" }, e.message));
    }
  };
  const from = field("From", "from", { type: "time", required: false, value: o?.from ?? "22:00" });
  const until = field("Until", "until", { type: "time", required: false, value: o?.until ?? "06:00" });
  const missed = select("If the node was off", "missed", [["now", "Make one as soon as it is back"], ["wait", "Wait for the next time"]], o?.missed ?? "now");
  const box = h("fieldset", {}, select("Begin", "when", [["", "At any hour"], ["hour", "From an hour on"], ["stretch", "Only between two hours"]], !o ? "" : o.until ? "stretch" : "hour"), from, until, missed,
    h("p", { class: "muted" }, "One that has begun goes on until it ends, also after the last hour. If the node missed several, it makes only one."));
  setTimeout(() => {
    // How often is another field of the same form.
    box.closest("form").addEventListener("input", () => { clearTimeout(timer); timer = setTimeout(look, 250); });
    look();
  });
  return [box, result];
}

export function editPolicy(S, nameOf) {
  const p = S.backups.policy, hours = p.every_hours, keep = unlessChanged(S.backups.revisions?.policy, async () => (await api(`${S.base}/backups`)).revisions?.policy);
  const every = (n) => (n % 24 === 0 ? `Every ${n / 24} days` : `Every ${plural(n, "hour")}`);
  const usual = [["", "Never"], [6, "Every 6 hours"], [12, "Every 12 hours"], [24, "Every day"], [168, "Every week"]];
  openDialog("Automatic backups", [
    // Whoever opens this while they are off wants them on.
    select("Back up", "every", usual.concat([null, 6, 12, 24, 168].includes(hours) ? [] : [[hours, every(hours)]]), hours ?? 24),
    // A node of an earlier version does not have them.
    ...(S.backups.hours === undefined ? [] : hoursFields(S)),
    ...ruleFields(p.keep, p.protect_days, longest(S), `${S.base}/backups/policy/preview`, nameOf),
    h("p", { class: "muted" }, "For every machine without a rule of its own."),
  ], "Save", (f) => keep((q) => run(`${S.base}/backups/policy${q}`, { method: "PUT", body: { every_hours: f.get("every") ? Number(f.get("every")) : null, keep: readKeep(f), protect_days: readProtect(f), ...(f.has("when") ? { hours: hoursOf(f) } : {}) } })), { wide: true });
}

/** The rule of one machine; the general one while it does not have its own. */
export function editOwnRule(S, vm, name) {
  const own = S.backups.own_rules?.[vm], now = own ?? S.backups.policy, url = `${S.base}/vms/${vm}/backups/policy`;
  const of = (b) => b.revisions && (b.revisions.own_rules[vm] ?? b.revisions.none), keep = unlessChanged(of(S.backups), async () => of(await api(`${S.base}/backups`)));
  const rule = h("div", { class: "fields inner", hidden: !own }, ruleFields(now.keep, now.protect_days, longest(S), `${url}/preview`));
  const which = select("Rule", "which", [["", `The general one: ${keepText(S.backups.policy.keep)}`], ["own", "One of its own"]], own ? "own" : "");
  which.addEventListener("change", (e) => { rule.hidden = !e.target.value; });
  openDialog(`Backups of ${name}`, [which, rule], "Save", (f) => keep((q) => run(url + q, { method: "PUT", body: { rule: f.get("which") ? { keep: readKeep(f), protect_days: readProtect(f) } : null } })), { wide: true });
}

export const protect = (b, S) => openDialog(`Protect the backup of ${b.name}`, [
  h("p", {}, `Made on ${date(b.created)}.${b.protected_until ? ` It is protected until ${date(b.protected_until)}, which can be put off but not brought forward.` : ""}`),
  field("Protect it for", "days", { type: "number", min: 1, max: longest(S), value: 30 }, "days from now"),
  h("p", {}, PROTECTION),
], "Protect", (f) => run(`${b.url}/protection`, { method: "PUT", body: { days: Number(f.get("days")) } }));
