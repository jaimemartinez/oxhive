// Rules that wait for something to happen: how they are made, and what they did the last times. What there is to wait
// for and how it is said come from the server.

import { api, attempt, btn, changed, field, h, openDialog, plural, select } from "./lib.js";
import { saveRule } from "./together.js";
import { can, everywhere, me } from "./users.js";

const DEEDS = [["tell", "Send a message"], ["start", "Start a machine"], ["stop", "Shut down a machine"], ["restart", "Restart a machine"], ["snapshot", "Take a snapshot of a machine"]];
const PERMISSION = { start: "vm-power", stop: "vm-power", restart: "vm-power", snapshot: "vm-snapshot" };
const here = () => { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC"; } catch { return "UTC"; } };
const capital = (t) => t[0].toUpperCase() + t.slice(1);
const some = (l, most = 5) => (l.length > most ? `${l.slice(0, most).join(", ")} and ${l.length - most} more` : l.join(", "));
/** What anybody can cause from outside, or is of the whole node, is for whoever may see it. */
const offered = (e) => (e.only_tells ? me().rules : e.machine || everywhere());

function read(f, zone) {
  const [event, how] = f.get("event").split(":"), what = f.get("what"), over = f.get("over"), machines = f.getAll("vm").map(Number), tag = f.get("tag");
  if (over === "machines" && !machines.length) throw new Error("Choose at least one machine");
  if (over === "tag" && !tag) throw new Error("Choose a tag");
  if (what === "tell" && !f.get("destination")) throw new Error("There is nobody to tell yet");
  if (what !== "tell" && f.get("machine") === "none") throw new Error("Choose the machine");
  return { name: f.get("name").trim(), on: over === "machines" ? { machines } : over === "tag" ? { tag } : { all: true }, when: { kind: "event", event, how }, zone,
    then: { what, machine: what !== "tell" && f.get("machine") ? Number(f.get("machine")) : null, destination: what === "tell" ? f.get("destination") : null, reason: what === "tell" && f.has("reason") } };
}

/** What it would do, as it is being written. */
function preview(N, id, zone) {
  const el = h("div", { class: "preview", role: "status" });
  let turn = 0, timer;
  const look = async () => {
    const mine = ++turn;
    let p;
    try {
      const action = read(new FormData(el.closest("form")), zone);
      action.name ||= "New rule";
      p = await api(`${N.base}/actions/preview`, { method: "POST", body: { action, rule: id ?? null } });
    } catch (e) { p = e; }
    if (mine !== turn) return;
    if (p instanceof Error) return void el.replaceChildren(h("p", { class: "muted" }, p.message));
    el.replaceChildren(...[
      h("p", {}, h("b", {}, p.words)),
      p.of_machine && h("p", {}, p.machines.length ? `It waits for ${plural(p.machines.length, "machine")} now: ${some(p.machines.map((m) => `${m.name} (${m.id})`))}.` : "It waits for no machine now."),
      p.would !== null && h("p", {}, p.would ? `With the last 200 tasks it would have acted ${p.would === 1 ? "once" : `${p.would} times`}.` : "With the last 200 tasks it would not have acted."),
    ].filter(Boolean));
  };
  return { el, soon: () => { clearTimeout(timer); timer = setTimeout(look, 250); } };
}

/** `all` is what the server says of the rules: the events, the destinations and whether the alerts work. */
export function editReaction(N, all, r, { done = changed } = {}) {
  const t = r?.then, was = r && `${r.when.event}:${r.when.how}`, zone = r?.zone ?? here();
  const events = all.events.filter((e) => e.event === r?.when.event || (offered(e) && (!e.alert || all.alerts === "ok")));
  const event = select("When", "event", events.flatMap((e) => e.hows.map((x) => [`${e.event}:${x.how}`, capital(x.words)])), was ?? "backup:failed");
  const tags = [...new Set(N.vms.flatMap((v) => v.settings.tags ?? []))].sort(), tag = r?.on.tag, on = new Set(r?.on.machines?.map((m) => m.id) ?? []);
  if (tag && !tags.includes(tag)) tags.push(tag);
  const over = select("Of which machines", "over", [["all", "Any that I may see"], ["machines", "The ones I choose"], ["tag", "Those with a tag or of a project"]], tag ? "tag" : on.size ? "machines" : "all");
  const vms = N.vms.filter((v) => !v.template);
  const list = h("div", { class: "choices" }, vms.length ? vms.map((v) => h("label", {}, h("input", { type: "checkbox", name: "vm", value: v.id, checked: on.has(v.id) }), `${v.settings.name} (${v.id})`)) : h("p", { class: "muted" }, "There are no machines"));
  const which = tags.length ? select("Tag", "tag", tags.map((x) => [x, x]), tag ?? tags[0]) : h("p", { class: "muted" }, "No machine has a tag yet");
  const what = select("Do this", "what", DEEDS, t?.what ?? "tell");
  const machine = select("Which machine", "machine", [["", "The one that it happened to"], ["none", "Choose one…"], ...vms.map((v) => [String(v.id), `${v.settings.name} (${v.id})`])], t?.machine ? String(t.machine.id) : "");
  const to = [...new Set([...all.destinations.map((d) => d.name), ...(t?.destination ? [t.destination] : [])])];
  const destination = to.length ? select("Who is told", "destination", to.map((d) => [d, d]), t?.destination ?? to[0])
    : h("p", { class: "muted" }, all.alerts !== "ok" ? "The alerts service of this node does not answer, and it is the one that sends the messages." : me().rules ? "The alerts are not sent to anybody yet: add somebody in Alerts." : "An administrator has to add somebody in Alerts, and let everybody use it.");
  const reason = h("label", { class: "check" }, h("input", { type: "checkbox", name: "reason", checked: t?.reason ?? false }), h("span", {}, "Say also why, which may name folders and servers"));
  const seen = preview(N, r?.id, zone);
  const show = (el, yes) => { el.hidden = !yes; el.querySelectorAll("input, select").forEach((i) => { i.disabled = !yes; }); };
  const value = (el) => el.querySelector("select").value;
  const fit = () => {
    const [name, how] = value(event).split(":"), e = events.find((x) => x.event === name), pick = what.querySelector("select"), one = machine.querySelector("select");
    for (const o of pick.options) o.disabled = e.only_tells && o.value !== "tell";
    if (e.only_tells) pick.value = "tell";
    // It is not of a machine, or that machine is gone when it happens.
    const none = !e.machine || (["deleted", "moved"].includes(name) && how === "ok");
    one.options[0].disabled = none;
    if (none && one.value === "") one.value = "none";
    for (const o of [...one.options].slice(2)) o.disabled = !can("operator", PERMISSION[pick.value] ?? "vm-power", Number(o.value));
    const tells = pick.value === "tell";
    show(over, e.machine); show(list, e.machine && value(over) === "machines"); show(which, e.machine && value(over) === "tag");
    show(machine, !tells); show(destination, tells); show(reason, tells && ["failed", "begins"].includes(how));
  };
  const box = h("div", { class: "fields inner", oninput: () => { fit(); seen.soon(); } },
    field("Name", "name", { maxlength: 60, autocomplete: "off", value: r?.name ?? "", placeholder: "Tell us of the backups" }), event, over, list, which, what, machine, destination, reason);
  fit();
  openDialog(r ? `Change ${r.name}` : "New rule for when something happens", [box, seen.el,
    all.alerts !== "ok" && h("p", { class: "muted" }, "The alerts service does not answer, so what it notices, like a machine that stops by itself, cannot be chosen now."),
    h("p", { class: "muted" }, "It works with your permission, and only while you have it. It does not see containers nor protected machines. What a rule does never sets off another one. After acting 3 times in an hour with the same machine, or 20 in all, it pauses itself and tells it in Alerts.")].filter(Boolean),
  r ? "Save" : "Make the rule", async (f) => { const rule = read(f, zone); await (r ? saveRule(`${N.base}/actions/${r.id}`, r, rule, N.vms) : api(`${N.base}/actions`, { method: "POST", body: rule })); await done(); }, { wide: true });
  seen.soon();
}

/** What it waits for, in the column of the machines. */
export const waitsFor = (r) => (r.on.all ? "Any" : r.on.tag ? `Tag ${r.on.tag}, ${plural(r.machines.length, "machine")} now` : some(r.on.machines.map((m) => m.name), 3) || "None is left");
export const lastOf = (r) => (r.times[0] ? `${r.times[0].text}: ${r.times[0].words}. ${r.times[0].end ?? "Under way"}` : "");

/** Asked when it is opened, and while it is open: the list may have been read before the rule acted. */
export function showTimes(N, r) {
  const el = h("div", { class: "preview", role: "status" }, h("p", { class: "muted" }, "Looking…"));
  const { dlg } = openDialog(`The last times of ${r.name}`, el, "Close", () => {}, { only: true });
  let sig;
  const look = async () => {
    const v = await api(`${N.base}/actions`, { signal: AbortSignal.timeout(15000) }).catch((e) => e);
    if (!dlg.open) return;
    const now = v instanceof Error ? v : v.rules.find((x) => x.id === r.id), s = now instanceof Error ? now.message : JSON.stringify(now?.times ?? null);
    if (s !== sig) {
      sig = s;
      el.replaceChildren(now instanceof Error ? h("p", { class: "error" }, `Its last times cannot be read now: ${now.message}`) : !now ? h("p", { class: "muted" }, "This rule is not here any more.")
        : now.times.length ? h("ul", {}, now.times.map((t) => h("li", {}, h("span", {}, `${t.words}. `, h("small", { class: t.ok === false && "error" }, t.end ?? "Under way")), h("small", {}, t.text))))
          : h("p", { class: "muted" }, "It has not acted yet."));
    }
    setTimeout(() => { if (dlg.open) look(); }, 5000);
  };
  look();
}

export const tryRule = (N, r, done) => openDialog(`Try ${r.name}`, h("p", {}, `A message that says that it is a test is sent to ${r.then.destination}. Nothing is done to any machine.`), "Send it", async () => {
  await api(`${N.base}/actions/${r.id}/try`, { method: "POST" });
  await done();
});

/** For administrators: which destinations of the alerts others may use. */
export function whoMayTell(N, all, done) {
  if (!me().rules || N.base || !all.destinations?.length) return "";
  const set = (d, box) => attempt((async () => { try { await api(`/alerts/destinations/${encodeURIComponent(d.name)}/everyone`, { method: "PUT", body: { everyone: box.checked } }); } finally { await done(); } })());
  return h("section", { class: "panel" }, h("header", {}, h("h2", {}, "Who may be told by a rule")), h("p", { class: "muted" }, "Administrators may use any destination of the alerts in their rules. The others, only the ones that you mark."),
    all.destinations.map((d) => h("label", { class: "check" }, h("input", { type: "checkbox", checked: d.everyone, onchange: (e) => set(d, e.target) }), h("span", {}, `${d.name}, ${d.kind.toLowerCase()}`))));
}
