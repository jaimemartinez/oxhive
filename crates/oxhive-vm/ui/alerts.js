// Alerts: what is wrong now, who is told and what is silenced. The data comes from oxhive-watch,
// so the first thing to show is whether somebody is really watching.

import { ask, attempt, btn, date, field, h, openDialog, plural, run, select, state } from "./lib.js";
import { everywhere } from "./users.js";
import { menuButton, table } from "./widgets.js";
import { actions } from "./machines.js";
import { containerActions, containerRows } from "./containers.js";
import { freeSpace } from "./storage.js";
import { driveAct } from "./drives.js";
import { RESTART, guide, off, onLinux } from "./steps.js";

const SOURCE = { vm: "the machines", supervisor: "the services", cluster: "the cluster" };
/** Alerts about one machine or container. */
const OF_ONE = ["vm_stopped", "backup", "container_stopped", "container_space"];

/** What keeps us from trusting an empty list. */
function blind(a) {
  if (a.state === "absent") return "Nobody is watching this node";
  if (a.state !== "ok") return "The alerts module is not answering";
  if (!a.data.checked) return "The first check has not finished yet";
  if (!a.data.fresh) return `Nothing has been checked since ${date(a.data.checked)}`;
  const lost = a.data.sources.filter((s) => s.state === "error").map((s) => SOURCE[s.name] ?? s.name);
  return lost.length ? `There is no data about ${lost.join(" and ")}` : "";
}

/** What an alert is about, as the sign of its page names it: a place of the storage, where "" is the data folder, or a drive. */
export function placeOf(key) {
  const [rule, id] = [key.split(":")[0], key.split(":").at(-1)];
  if (rule.startsWith("drive_")) return `drive:${id}`;
  return rule !== "disk_space" || id === "backups" ? null : id.startsWith("location-") ? id.slice(9) : "";
}
const named = (list) => ({ backup: list.find((a) => a.label === "Back up now"), start: list.find((a) => a.label === "Start") });
/** What can be done about an alert: what cures it, if there is something, and where to look. */
function answer(N, x, act) {
  const [rule, id] = [x.key.split(":")[0], x.key.split(":").at(-1)], of = (v) => String(v.id) === x.key.split(":")[1], vm = OF_ONE.includes(rule) && (N.vms.find(of) ?? containerRows(N).find(of)), place = placeOf(x.key);
  const a = vm && (vm.container ? named(containerActions(vm)) : actions(vm)), cure = a && (rule === "backup" ? a.backup : rule !== "container_space" && vm.status === "stopped" && a.start), look = vm ? { label: "Open", href: vm.href } : act;
  if (cure && !cure.why) return { act: { label: cure.label, run: cure.run }, also: look };
  if (x.key === "disk_space:containers") return { act: { label: "Open images and volumes", href: `${N.link}/containers/images` }, also: act };
  if (place?.startsWith("drive:")) return driveAct(N, id, act);
  if (place !== null && !/not available$/.test(x.title)) return { act: { label: "Free space…", run: () => freeSpace(N, place || null) }, also: act };
  return { act: look };
}

/** What is wrong and, if nobody is watching, that. A service that is off is no alarm: it is something to know. */
export function alertSigns(N) {
  const a = N.alerts, act = { label: "Open alerts", href: `${N.link}/alerts` }, one = (level, title, detail, more) => ({ key: `alerts:${title}`, level, path: "/alerts", title, detail, act, ...more });
  if (!a || (a.state === "absent" && !N.vms.length && !containerRows(N).length)) return [];
  if (a.state === "absent") return [one("note", "Nobody would tell you if something failed", "The alerts service is not running on this node.", { act: { ...act, label: "How to turn it on" } })];
  if (a.state !== "ok") return [one("warn", "The alerts service does not answer", `${a.message ?? ""}. Something may be wrong without showing here.`.replace(/^\. /, ""))];
  const why = a.data.checked && blind(a);
  return [
    ...a.data.alerts.filter((x) => !x.silenced_until).map((x) => one(x.critical ? "bad" : "warn", x.title, x.stale ? `${x.detail} There is no news of it.` : x.detail, { alert: x.key, ...answer(N, x, act) })),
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

  const signature = (a) => JSON.stringify(answer(S, a)), fix = (a) => { const { act } = answer(S, a); return act && (act.run ? btn(act.label, act.run) : h("a", { class: "btn", href: act.href }, act.label)); };
  const alerts = table({
    label: "Alerts", id: (a) => a.key, sort: "state", menu: everywhere("operator", "alerts-handle") ? menu : undefined,
    columns: [
      { id: "state", label: "State", value: (a) => (a.stale ? 2 : a.critical ? 0 : 1), sig: (a) => `${a.stale} ${a.critical} ${a.silenced_until}`,
        cell: (a) => [a.stale ? state("warn", "No news") : a.critical ? state("failed", "Critical") : state("warn", "Warning"), a.silenced_until && h("small", {}, `Silenced until ${date(a.silenced_until)}`)] },
      { id: "title", label: "Alert", value: (a) => a.title, sig: (a) => `${a.title} ${a.detail} ${signature(a)}`, cell: (a) => h("div", { class: "alert-text" }, a.title, h("small", {}, a.detail), h("div", { class: "only-narrow" }, fix(a))) },
      { id: "since", label: "Since", hide: "narrow", value: (a) => a.since, cell: (a) => date(a.since) },
      { id: "cure", label: "", hide: "narrow", value: () => 0, sig: signature, cell: fix },
      { id: "more", label: "", value: () => 0, cell: (a) => everywhere("operator", "alerts-handle") && menuButton(() => menu(S.alerts.data?.alerts.find((x) => x.key === a.key) ?? a), `Actions for ${a.title}`) },
    ],
    empty: () => h("p", {}, "Nothing to show."),
  });
  const silences = table({
    label: "Silences", id: (s) => s.id, sort: "until",
    columns: [
      { id: "target", label: "Silenced", value: (s) => label(s.target) },
      { id: "until", label: "Until", value: (s) => s.until, cell: (s) => date(s.until) },
      { id: "reason", label: "Reason", hide: "narrow", value: (s) => s.reason },
      { id: "act", label: "", value: () => 0, cell: (s) => everywhere("operator", "alerts-handle") && btn("End now", () => attempt(run(`${S.base}/alerts/silences/${s.id}`, { method: "DELETE" })), "plain") },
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
    empty: () => h("p", {}, "Nobody is told: alerts are only seen on this page.", admin && [" ", btn("Send them by mail or to a webhook…", () => tell(S), "plain")]),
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
  const bar = (text, ...tools) => h("div", { class: "bar" }, h("h2", {}, text), tools.length > 0 && [h("span", { class: "grow" }), tools]);
  const admin = everywhere("administrator");
  const quiet = h("div", {}, bar("Silences"), silences.el), past = h("div", {}, bar("Ended"), ended.el);

  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Alerts"), title)), notes, out],
    update() {
      const a = S.alerts;
      if (!a) return;
      const d = a.data, why = blind(a);
      if (a.state !== shown) {
        shown = a.state;
        out.replaceChildren(...(a.state === "ok" ? [bar("Now"), alerts.el, bar("Who is told", admin && btn("Add…", () => tell(S), "plain")), destinations.el, quiet, past]
          : a.state === "absent" ? [off("Nobody is watching this node", "A machine or a container that stops, a drive that fills up or a backup that fails would only be noticed by whoever looks.", "What this page cannot know now, the first page still checks each time it is open.",
            onLinux(S) ? [["With the package installed, the alerts start with the service of the system.", "sudo systemctl enable --now oxhive"], ["Without the package, leave it running next to this server.", "oxhive-watch serve"]] : [["Leave it running next to this server, or start everything together with: oxhive run", "oxhive-watch serve"]])]
            : [off("The alerts service is not answering", a.message, "Something may be wrong without showing here. What runs is not affected.")]));
      }
      const loud = d?.alerts.filter((x) => !x.silenced_until).length ?? 0;
      title.textContent = a.state !== "ok" ? "" : why && !d.alerts.length ? "Unknown: see below"
        : `${d.alerts.length ? plural(loud, "alert") : "Nothing wrong"}${d.alerts.length > loud ? `, ${d.alerts.length - loud} silenced` : ""}, checked ${date(d.checked)}`;
      const warnings = a.state !== "ok" ? [] : [
        ...(why ? [`${why}, so something may be wrong without showing here.`] : []), ...d.notes,
        ...d.sources.filter((s) => s.message).map((s) => `About ${SOURCE[s.name] ?? s.name}: ${s.message}.`),
        ...(d.backups_scheduled === false ? ["Automatic backups are off, so a machine or a container without backups is not reported."] : []),
        ...(d.rules.some((r) => r.disabled) ? [`Turned off in the configuration: ${d.rules.filter((r) => r.disabled).map((r) => r.label).join(", ")}.`] : [])];
      if (notes.dataset.key !== warnings.join("\n")) { notes.dataset.key = warnings.join("\n"); notes.replaceChildren(...warnings.map((w) => h("li", {}, w))); }
      if (a.state !== "ok") return;
      alerts.set(d.alerts, why ? unknownNow : allWell);
      quiet.hidden = !d.silences.length;
      past.hidden = !d.ended.length;
      silences.set(d.silences);
      destinations.set(d.destinations);
      ended.set(d.ended);
    },
  };
}
/** The destinations are in a file with its secrets, which this server cannot read: the text for it is made here. */
export const tell = (S) => guide("Send the alerts to somebody", ["Mail goes through a server of yours. A webhook is the address of a program of yours that receives each alert, signed."],
  [["By", "kind", "email", [["email", "Mail"], ["webhook", "Webhook"]]], ["Name", "name", "admins"], ["Sent to", "to", "admins@example.com", { placeholder: "admins@example.com or https://…" }], ["Mail server", "server", "smtp.example.com", { placeholder: "Only for mail" }]],
  ({ kind, name, to, server }) => {
    const linux = onLinux(S), file = S.alerts.data?.config_file ?? (linux ? "/etc/oxhive/watch.toml" : "watch.toml"), q = (t) => JSON.stringify(t), secret = `${name.replace(/[^A-Za-z0-9._-]/g, "-")}.secret`, folder = file.replace(/[^\\/]*$/, "");
    const text = kind === "email" ? `[[email]]\nname = ${q(name)}\nserver = ${q(server)}\ntls = "implicit"   # port 465; "starttls" uses 587\nfrom = ${q(`Oxhive <${to.split(",")[0].trim()}>`)}\nto = [${to.split(",").map((t) => q(t.trim())).join(", ")}]\nuser = ${q(to.split(",")[0].trim())}\npassword_file = ${q(secret)}`
      : `[[webhooks]]\nname = ${q(name)}\nurl = ${q(/^https?:/.test(to) ? to : "https://hooks.example.com/oxhive")}\nsecret_file = ${q(secret)}`;
    const what = kind === "email" ? "the password of that account" : "a secret of at least 16 characters, with which the messages are signed";
    return [["Add these lines to the file of the alerts.", linux ? `sudoedit ${file}` : `notepad ${q(file)}`, text], [`Write ${what} in the file ${secret}, next to it.${linux ? "" : " Only your user should be able to read it."}`, linux ? `sudoedit ${folder}${secret}` : null],
      linux && ["Only the service may read both.", `sudo chown root:oxhive ${file} ${folder}${secret} && sudo chmod 640 ${file} ${folder}${secret}`],
      linux ? RESTART : ["Start the alerts again."], ["Come back here: it will be in the list, with a button to send a test."]];
  });
const allWell = () => h("p", {}, "Everything that is watched is fine.");
const unknownNow = () => h("p", {}, "No alert, but not everything could be checked.");
