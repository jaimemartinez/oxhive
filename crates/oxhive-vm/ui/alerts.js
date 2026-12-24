// Alerts: what is wrong now, who is told and what is silenced. The data comes from oxhive-watch,
// so the first thing to show is whether somebody is really watching.

import { ask, attempt, btn, date, field, h, openDialog, plural, run, select, state } from "./lib.js";
import { everywhere } from "./users.js";
import { menuButton, table } from "./widgets.js";

const SOURCE = { vm: "the machines", supervisor: "the modules", cluster: "the cluster" };

/** What keeps us from trusting an empty list. */
function blind(a) {
  if (a.state === "absent") return "Nobody is watching this node";
  if (a.state !== "ok") return "The alerts module is not answering";
  if (!a.data.checked) return "The first check has not finished yet";
  if (!a.data.fresh) return `Nothing has been checked since ${date(a.data.checked)}`;
  const lost = a.data.sources.filter((s) => s.state === "error").map((s) => SOURCE[s.name] ?? s.name);
  return lost.length ? `There is no data about ${lost.join(" and ")}` : "";
}

/** What is wrong and, if nobody is watching, that. A service that is off is no alarm: it is something to know. */
export function alertSigns(N) {
  const a = N.alerts, act = { label: "Open alerts", href: `${N.link}/alerts` }, one = (level, title, detail, more) => ({ key: `alerts:${title}`, level, path: "/alerts", title, detail, act, ...more });
  if (!a || (a.state === "absent" && !N.vms.length)) return [];
  if (a.state === "absent") return [one("note", "Nobody would tell you if something failed", "The alerts service is not running on this node.", { act: { ...act, label: "How to turn it on" } })];
  if (a.state !== "ok") return [one("warn", "The alerts service does not answer", `${a.message ?? ""}. Something may be wrong without showing here.`.replace(/^\. /, ""))];
  const why = a.data.checked && blind(a);
  return [
    ...a.data.alerts.filter((x) => !x.silenced_until).map((x) => {
      const vm = N.vms.find((v) => /^(vm_stopped|backup):/.test(x.key) && x.key.endsWith(`:${v.id}`));
      return one(x.critical ? "bad" : "warn", x.title, x.stale ? `${x.detail} There is no news of it.` : x.detail, { alert: x.key, ...(vm && { act: { label: `Open ${vm.settings.name}`, href: vm.href } }) });
    }),
    ...(why ? [one("warn", why, "Something may be wrong without showing here.")] : []),
    ...a.data.destinations.filter((d) => d.error).map((d) => one("warn", `Alerts do not reach ${d.name}`, d.error)),
    ...(a.data.destinations.length ? [] : [one("note", "Alerts are not sent to anybody", "They are only seen by whoever opens this page.", { act: { ...act, label: "How to send them" } })])];
}

export function alertsPage(S) {
  const title = h("p", { class: "muted" }), notes = h("ul", { class: "notes" }), out = h("div");
  let shown = "";
  const label = (key) => {
    const [name, ...rest] = key.split(":"), rule = S.alerts.data?.rules.find((r) => r.name === name);
    return `${rule?.label ?? name}${rest.length ? `, ${rest.join(":")}` : ""}`;
  };
  const silence = (target, text) => openDialog("Silence", [
    h("p", {}, text),
    select("For", "minutes", [[60, "1 hour"], [240, "4 hours"], [1440, "1 day"], [10080, "1 week"], [43200, "30 days"]], 240),
    field("Reason", "reason", { required: false, maxlength: 200, autocomplete: "off" }),
    h("p", { class: "muted" }, "It is still shown here. If it is still wrong when the silence ends, the message is sent then."),
  ], "Silence", (f) => run(`${S.base}/alerts/silences`, { method: "POST", body: { target, minutes: Number(f.get("minutes")), reason: f.get("reason") } }));
  const menu = (a) => [
    { label: "Silence…", icon: "pause", run: () => silence(a.key, `${a.title}. No messages about this will be sent.`) },
    { label: "Silence all like this…", icon: "pause", run: () => silence(a.key.split(":")[0], `No messages will be sent about: ${label(a.key.split(":")[0])}.`) },
    ...(a.acceptable ? [{ label: "It is meant to be stopped", icon: "stop", run: () => attempt(run(`${S.base}/alerts/${encodeURIComponent(a.key)}/accept`, { method: "POST" })) }] : []),
  ];

  const alerts = table({
    label: "Alerts", id: (a) => a.key, sort: "since", menu: everywhere("operator") ? menu : undefined,
    columns: [
      { id: "state", label: "State", value: (a) => (a.stale ? 2 : a.critical ? 0 : 1), sig: (a) => `${a.stale} ${a.critical} ${a.silenced_until}`,
        cell: (a) => [a.stale ? state("paused", "No news") : a.critical ? state("failed", "Critical") : state("paused", "Warning"), a.silenced_until && h("small", {}, `Silenced until ${date(a.silenced_until)}`)] },
      { id: "title", label: "Alert", value: (a) => a.title, sig: (a) => `${a.title} ${a.detail}`, cell: (a) => h("div", { class: "alert-text" }, a.title, h("small", {}, a.detail)) },
      { id: "since", label: "Since", hide: "narrow", value: (a) => a.since, cell: (a) => date(a.since) },
      { id: "more", label: "", value: () => 0, cell: (a) => everywhere("operator") && menuButton(() => menu(S.alerts.data?.alerts.find((x) => x.key === a.key) ?? a), `Actions for ${a.title}`) },
    ],
    empty: () => h("p", {}, "Nothing to show."),
  });
  const silences = table({
    label: "Silences", id: (s) => s.id, sort: "until",
    columns: [
      { id: "target", label: "Silenced", value: (s) => label(s.target) },
      { id: "until", label: "Until", value: (s) => s.until, cell: (s) => date(s.until) },
      { id: "reason", label: "Reason", hide: "narrow", value: (s) => s.reason },
      { id: "act", label: "", value: () => 0, cell: (s) => everywhere("operator") && btn("End now", () => attempt(run(`${S.base}/alerts/silences/${s.id}`, { method: "DELETE" })), "plain") },
    ],
    empty: () => h("p", {}, "Nothing is silenced."),
  });
  const destinations = table({
    label: "Destinations", id: (d) => d.name, sort: "name",
    columns: [
      { id: "name", label: "Name", value: (d) => d.name },
      { id: "kind", label: "Kind", hide: "medium", value: (d) => d.kind },
      { id: "target", label: "Sent to", hide: "narrow", value: (d) => d.target },
      { id: "state", label: "State", value: (d) => (d.error ? 2 : d.last_sent ? 0 : 1), sig: (d) => `${d.error} ${d.last_sent}`,
        cell: (d) => (d.error ? h("div", { class: "alert-text" }, state("failed", "Failing"), h("small", { class: "error" }, d.error)) : d.last_sent ? state("running", "Works") : state("stopped", "Not used yet")) },
      { id: "last", label: "Last sent", hide: "medium", value: (d) => d.last_sent ?? 0, cell: (d) => (d.last_sent ? date(d.last_sent) : "Never") },
      { id: "queued", label: "Waiting", num: true, value: (d) => d.queued },
      { id: "dropped", label: "Lost", num: true, hide: "medium", value: (d) => d.dropped },
      { id: "act", label: "", value: () => 0, cell: (d) => everywhere("administrator") && btn("Send a test", () => ask("Send a test", `A test message is sent to ${d.target}.`, "Send", () => run(`${S.base}/alerts/destinations/${encodeURIComponent(d.name)}/test`, { method: "POST" })), "plain") },
    ],
    empty: () => h("p", {}, "Alerts are only shown here: nobody is told. Add a webhook or a mail server to ", h("b", {}, S.alerts.data?.config_file ?? "watch.toml"), " and restart the module."),
  });
  const ended = table({
    label: "Ended", id: (a) => `${a.key} ${a.since}`,
    columns: [
      { id: "title", label: "Alert", value: (a) => a.title, cell: (a) => h("div", { class: "alert-text" }, a.title) },
      { id: "since", label: "Since", hide: "narrow", value: (a) => a.since, cell: (a) => date(a.since) },
      { id: "ended", label: "Ended", value: (a) => a.ended, cell: (a) => date(a.ended) },
    ],
    empty: () => h("p", {}, "No alert has ended yet."),
  });
  const bar = (text) => h("div", { class: "bar" }, h("h2", {}, text));
  const missing = (head, text, command) => h("div", { class: "missing" }, h("h2", {}, head), h("p", {}, text), command && h("pre", {}, command));

  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Alerts"), title)), notes, out],
    update() {
      const a = S.alerts;
      if (!a) return;
      const d = a.data, why = blind(a);
      if (a.state !== shown) {
        shown = a.state;
        out.replaceChildren(...(a.state === "ok" ? [bar("Now"), alerts.el, bar("Destinations"), destinations.el, bar("Silences"), silences.el, bar("Ended"), ended.el]
          : a.state === "absent" ? [missing("Nobody is watching this node", "If something goes wrong, nobody will be told. The supervisor starts the alerts module by default; to start it by hand:", "oxhive-watch serve")]
            : [missing("The alerts module is not answering", a.message)]));
      }
      const loud = d?.alerts.filter((x) => !x.silenced_until).length ?? 0;
      title.textContent = a.state !== "ok" ? "Not available" : why && !d.alerts.length ? "Unknown: see below"
        : `${d.alerts.length ? plural(loud, "alert") : "Nothing wrong"}${d.alerts.length > loud ? `, ${d.alerts.length - loud} silenced` : ""}, checked ${date(d.checked)}`;
      const warnings = a.state !== "ok" ? [] : [
        ...(why ? [`${why}, so something may be wrong without showing here.`] : []), ...d.notes,
        ...d.sources.filter((s) => s.message).map((s) => `About ${SOURCE[s.name] ?? s.name}: ${s.message}.`),
        ...(d.backups_scheduled === false ? ["Automatic backups are off, so a machine without backups is not reported."] : []),
        ...(d.rules.some((r) => r.disabled) ? [`Turned off in the configuration: ${d.rules.filter((r) => r.disabled).map((r) => r.label).join(", ")}.`] : [])];
      if (notes.dataset.key !== warnings.join("\n")) { notes.dataset.key = warnings.join("\n"); notes.replaceChildren(...warnings.map((w) => h("li", {}, w))); }
      if (a.state !== "ok") return;
      alerts.set(d.alerts, why ? unknownNow : allWell);
      silences.set(d.silences);
      destinations.set(d.destinations);
      ended.set(d.ended);
    },
  };
}
const allWell = () => h("p", {}, "Everything that is watched is fine.");
const unknownNow = () => h("p", {}, "No alert, but not everything could be checked.");
