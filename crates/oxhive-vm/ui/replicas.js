// Machines copied to the other site all the time, and how far behind each copy is. What is said
// here is what is whole there, never what is on its way.

import { api, ask, btn, bytes, date, field, h, openDialog, plural, run } from "./lib.js";
import { unlessChanged } from "./together.js";
import { can } from "./users.js";

const span = (s) => (s < 60 ? "less than a minute" : s < 7200 ? plural(Math.floor(s / 60), "minute") : s < 172800 ? plural(Math.floor(s / 3600), "hour") : plural(Math.floor(s / 86400), "day"));

/** How far behind it is, in a sentence. */
export function lagText(r) {
  if (r.there) return "It goes on in the other site, so it is not copied from here";
  if (!r.last) return r.copying ? "The first copy is on its way" : "Nothing has arrived there yet";
  if (r.unchanged) return "The machine is off, and the copy has everything";
  return r.lag < 60 ? "The copy is less than a minute behind" : `The copy is ${span(r.lag)} behind`;
}

export const lagState = (r) => h("span", { class: r.late ? "state failed" : r.last && !r.there ? "state running" : "state" }, lagText(r));

export function editReplica(S, vm, name) {
  const now = S.backups.replicas?.[vm], copy = S.backups.repositories?.copy, url = `${S.base}/vms/${vm}/replica`;
  const last = now?.last, of = (b) => b.revisions && (b.revisions.replicas[vm] ?? b.revisions.none);
  const keep = unlessChanged(of(S.backups), async () => of(await api(`${S.base}/backups`)));
  openDialog(`Copy ${name} to the other site`, [
    h("p", {}, `All its disks at one instant, again and again, to ${copy?.location ?? "the place of the second copy"}. If this site were lost, the machine could go on there from the last copy that arrived whole.`),
    field("At most behind", "lag", { type: "number", min: 2, max: 10080, value: now?.max_lag_minutes ?? 15 }, "minutes"),
    h("p", { class: "muted" }, "It is what could be lost, and it is a goal and not a promise: with much to send or a slow network it takes longer, and then this page and the alerts say so."),
    last && h("p", {}, `The last one is of ${date(last.instant)}. It took ${span(last.took)} and sent ${bytes(last.sent)}.`),
    h("label", { class: "check" }, h("input", { type: "checkbox", name: "hands", checked: now?.hands_over ?? false }), h("span", {}, "The other site can ask for it")),
    h("p", { class: "muted" }, "Then an administrator there can move it: it shuts down here, sends its last changes and starts there, without losing anything."),
    now?.error && h("p", { class: "error" }, `The last attempt failed: ${now.error}`),
    now && btn("Stop copying it…", (e) => { e.target.closest("dialog").close(); setTimeout(() => stop(url, name)); }, "plain"),
  ].filter(Boolean), "Save", (f) => keep((q) => run(url + q, { method: "PUT", body: { max_lag_minutes: Number(f.get("lag")), hands_over: f.has("hands") } })));
}

const stop = (url, name) => ask(`Stop copying ${name}`, "Nothing is deleted in the other site, but what is there gets older from now on.", "Stop copying", () => run(url, { method: "DELETE" }));

/** Where it went, or nothing if it is of this site. */
export function awayText(S, id) {
  const a = S.backups.away?.[id];
  return a && { leaving: "It is being handed over to the other site.", handed: `It was handed over to the other site on ${date(a.since)}, and does not start here.`, taken: `The other site took it over on ${date(a.since)}. Here it has no network and does not start.` }[a.state];
}

const may = (id) => can("administrator", "vm-start-anyway", id);

/** That it is, or may be, in the other site. */
export function awayNote(S, id, vm) {
  const a = S.backups.away?.[id];
  const risk = "Only if you know that it is not running in the other site. If it is, there would be two with the same addresses and different data.";
  const start = () => ask(`Start ${vm.settings.name} here anyway`, risk, "Start it here", () => run(`${vm.url}/start-anyway`, { method: "POST" }));
  // While that site cannot be asked, a normal start is refused.
  if (!a) return S.backups.replicas?.[id]?.takeable && vm.status === "stopped" && may(id) ? h("p", { class: "muted" }, "Before it starts, the other site is asked whether it has it. ", btn("Start without asking…", start, "plain")) : "";
  return h("p", {}, awayText(S, id), " ", may(id) && a.state !== "leaving" && vm.status === "stopped" && btn("Start here anyway…", start, "plain"));
}

/** The text of the row of the page of backups, or null if no machine is copied. */
export function replicasText(S, nameOf) {
  const every = Object.entries(S.backups.replicas ?? {}), all = every.filter(([, r]) => !r.there), gone = every.length - all.length;
  if (!every.length) return null;
  const there = gone ? `${plural(gone, "machine")} ${gone === 1 ? "goes" : "go"} on there` : "";
  if (!all.length) return there;
  const late = all.filter(([, r]) => r.late), names = late.map(([id]) => nameOf(Number(id)) ?? `machine ${id}`);
  if (late.length) return h("span", { class: "state failed" }, `${late.length} of ${plural(all.length, "machine")} further behind than its limit: ${names.slice(0, 4).join(", ")}${names.length > 4 ? ` and ${names.length - 4} more` : ""}`);
  const most = Math.max(...all.map(([, r]) => r.lag ?? 0));
  return `${there && `${there}. `}${plural(all.length, "machine")}, ${all.some(([, r]) => !r.last) ? "some still on the way for the first time" : most < 60 ? "all less than a minute behind" : `the furthest ${span(most)} behind`}`;
}
