// The snapshots of a machine, the rule that makes and deletes them, and suspending it.

import { api, ask, attempt, btn, bytes, date, duration, field, h, openDialog, plural, redraw, run, select } from "./lib.js";
import { unlessChanged } from "./together.js";
import { menuButton } from "./widgets.js";
import { beyond, can } from "./users.js";
import { reached } from "./nodes.js";
import { snapshotNote } from "./security.js";
import { NAME, post } from "./settings.js";
import { keepFields, keepText, readKeep } from "./retain.js";

const WHY = {
  last: "one of the newest", day: "last of its day", week: "last of its week", month: "last of its month", year: "last of its year",
  manual: "made by hand", future: "dated in the future", unsure: "not of all the disks", off: "nothing is deleted while none are made",
};
const every = (n) => (n === 1 ? "every hour" : n === 24 ? "every day" : n % 24 === 0 ? `every ${n / 24} days` : `every ${plural(n, "hour")}`);
export const snapshotText = (r) => (r?.every_hours ? `One ${every(r.every_hours)}, keeping ${keepText(r.keep)}` : "None are made by themselves");
const nameOf = (x) => (x.automatic ? "Automatic" : x.copies == null ? x.name : "What its copies share");
const ago = (s) => (s < 3600 ? "now" : s < 172800 ? `${plural(Math.round(s / 3600), "hour")} ago` : s < 5184000 ? `${plural(Math.round(s / 86400), "day")} ago` : s < 63072000 ? `${plural(Math.round(s / 2629800), "month")} ago` : `${plural(Math.round(s / 31557600), "year")} ago`);

const readRule = (f) => ({ every_hours: f.get("every") ? Number(f.get("every")) : null, keep: readKeep(f) });

/** The numbers, and below them what they would do now and what there would be in time. */
function ruleFields(rule, previewUrl, vmName) {
  const result = h("div", { class: "preview", role: "status" });
  let turn = 0, timer;
  const list = (title, items, row, open) => items.length > 0 && h("details", { open }, h("summary", {}, title), h("ul", {}, items.slice(0, 200).map(row), items.length > 200 && h("li", {}, `and ${items.length - 200} more`)));
  const show = (p, body) => {
    const go = p.items.filter((i) => i.fate === "goes"), stay = p.items.filter((i) => i.fate !== "goes"), t = p.in_time;
    const one = (i) => h("li", {}, `${date(i.created)}${vmName ? `, ${vmName(i.vm) ?? i.vm}` : ""}`, h("small", {}, i.fate === "goes" ? "" : WHY[i.fate] ?? i.fate));
    result.replaceChildren(...[
      t && h("p", {}, h("b", {}, `In time each machine will have ${t.more ? "more than " : ""}${plural(t.items.length, "automatic snapshot")}`), t.items.length > 1 ? `, the oldest from ${ago(t.items.at(-1).ago)}.` : "."),
      t && list("Which ones", t.items, (i) => h("li", {}, ago(i.ago), h("small", {}, WHY[i.fate] ?? i.fate)), false),
      h("p", {}, !body.every_hours ? "None will be made, and those there are now stay until somebody deletes them." : !p.items.length ? "There are none yet: the first ones are made within a minute, of the machines that are running."
        : go.length ? [h("b", {}, `${plural(go.length, "snapshot")} of the ${p.items.length} there are now would go`), p.freed === null ? "." : `, which frees about ${bytes(p.freed)}.`] : `Of the ${p.items.length} there are now, none would go.`),
      go.length > 0 && h("p", { class: "muted" }, "Not when you save, but after the next automatic snapshot of each machine."),
      p.unread.length > 0 && h("p", {}, `The disks of ${plural(p.unread.length, "machine")} cannot be asked now, so theirs are not here.`),
      list("What would go", go, one, go.length < 8), list("What stays, and why", stay, one, false),
    ].flat().filter(Boolean));
  };
  const look = async () => {
    const mine = ++turn, body = readRule(new FormData(box.closest("form")));
    try {
      const p = await api(previewUrl, { method: "POST", body });
      if (mine === turn) show(p, body);
    } catch (e) {
      if (mine === turn) result.replaceChildren(h("p", { class: "muted" }, e.message));
    }
  };
  const hours = rule.every_hours, usual = [["", "Never"], [1, "Every hour"], [4, "Every 4 hours"], [12, "Every 12 hours"], [24, "Every day"], [168, "Every week"]];
  const box = h("fieldset", { oninput: () => { clearTimeout(timer); timer = setTimeout(look, 250); } },
    // Whoever opens this while they are off wants them on.
    select("Make one", "every", usual.concat([null, 1, 4, 12, 24, 168].includes(hours) ? [] : [[hours, every(hours)]]), hours ?? 24), keepFields(rule.keep));
  setTimeout(look);
  return [box, h("p", { class: "muted" }, "A snapshot stays if any line wants it. Those made by hand are only deleted by hand. Days begin at 00:00 UTC."), result,
    h("p", { class: "muted" }, "A snapshot is on the same drive as its machine: it is a way back, not a backup. While the drive is filling up none are made, and it is said which ones could be deleted. A machine with snapshots only moves to nodes that see its disks."),
    h("p", { class: "muted" }, "The machine stops while one is taken or deleted: nothing noticeable with small disks, and some seconds for each 100 GiB written in them.")];
}

/** For every machine without one of its own. */
async function editGeneral(S, vmName, after) {
  const r = await api(`${S.base}/snapshot-rule`);
  const keep = unlessChanged(r.revision, async () => (await api(`${S.base}/snapshot-rule`)).revision);
  openDialog("Automatic snapshots", [...ruleFields(r.rule, `${S.base}/snapshot-rule/preview`, vmName), h("p", { class: "muted" }, "For every machine without a rule of its own.")],
    "Save", async (f) => { await keep((q) => run(`${S.base}/snapshot-rule${q}`, { method: "PUT", body: readRule(f) })); after(); }, { wide: true });
}

function editOwn(url, name, r) {
  const own = r.rule, box = h("div", { class: "fields inner", hidden: !own }, ruleFields(own ?? r.general, `${url}/snapshot-rule/preview`));
  const which = select("Rule", "which", [["", `The general one: ${snapshotText(r.general).replace(/^./, (x) => x.toLowerCase())}`], ["own", "One of its own"]], own ? "own" : "");
  which.addEventListener("change", (e) => { box.hidden = !e.target.value; });
  const keep = unlessChanged(r.revision, async () => (await api(`${url}/snapshot-rule`)).revision);
  openDialog(`Automatic snapshots of ${name}`, [which, box], "Save", (f) => keep((q) => run(`${url}/snapshot-rule${q}`, { method: "PUT", body: { rule: f.get("which") ? readRule(f) : null } })), { wide: true });
}

const SHOWN = 6;

/** The panel in the page of a machine. */
export function snapshotsPanel(S, id) {
  const url = `${S.base}/vms/${id}`, el = h("section", { class: "panel" });
  let key = "", turn = 0, read = 0, list = [], rule = null, all = false;

  function draw(vm) {
    const name = vm.settings.name, template = vm.template && "Turn it back into a machine first", off = vm.status === "stopped" && !vm.template, asleep = vm.suspended && !vm.suspended.astray && "It is suspended";
    const no = !reached(S) ? `${S.name} does not answer` : vm.unread ? "Its files cannot be read" : !can("operator", "vm-snapshot", id) && beyond("operator", "vm-snapshot");
    const add = () => openDialog("Take snapshot", [field("Name", "name", { maxlength: 40, ...NAME, placeholder: "before-upgrade", autocomplete: "off" }),
      vm.status === "running" && !vm.disks.some((d) => d.encrypted) && h("label", { class: "check" }, h("input", { type: "checkbox", name: "memory" }), h("span", {}, "With its memory, to return to it running")),
      vm.status === "running" && !vm.disks.some((d) => d.encrypted) && h("p", { class: "muted" }, `With memory it takes about ${bytes(vm.settings.memory_mib * 2 ** 20)} more, up to twice that if the machine changes it a lot meanwhile, with the passwords and keys that its system has in it. The machine goes on while it is written and stops at the end: less than half a second if the drive is free, and several seconds, even 10, if it is slow or very busy. Without it, the disks are as after a power cut unless its guest agent answers.`)],
    "Take", (f) => post(`${url}/snapshots`, { name: f.get("name"), memory: f.get("memory") === "on" }));
    const back = (x) => attempt((async () => {
      const m = (await api(`${url}/memory`)).snapshots[x.name], reasons = m?.reasons ?? ["Its memory is no longer there"];
      if (reasons.length) throw new Error(`It cannot return to the memory of ${called(x)}: ${reasons.join(". ")}. Its disks can still be restored with the machine off`);
      const again = m.brings?.length ? `It will have again what was taken away from it since: ${m.brings.join("; ")}. ` : "";
      ask(`Return to ${called(x)}`, `The machine goes on running from ${date(x.created)}, with the memory, disks and settings of that instant. ${again}Everything since then is lost, and its connections will have closed. If it had a guest agent then, its clock is put right. If not, it goes on from that date until its own system sets it, and meanwhile logins, certificates and databases in it may fail. ${off ? "" : `Its ${bytes(m.bytes)} of memory are checked first, and the machine goes on running meanwhile. Then it is off while they are loaded. `}Writing them took ${duration(m.seconds)}: ${off ? "checking them and loading them may each take" : "each of the two may take"} about as long, or more if the drive is busier.`, "Return", () => run(`${one(x)}/rollback?memory=true`, { method: "POST" }));
    })());
    const one = (x) => `${url}/snapshots/${encodeURIComponent(x.name)}`, called = (x) => (x.automatic || x.copies != null ? `the one of ${date(x.created)}` : x.name);
    const items = (x) => [
      x.memory && { label: "Return to it, running…", icon: "play", why: no || template || asleep || (x.memory.lost && `Its memory cannot be used: ${x.memory.lost}`), run: () => back(x) },
      { label: x.memory ? "Restore only its disks…" : "Restore…", icon: "reset", why: no || template || asleep || (!off && "Shut it down first"), run: () => ask(`Restore ${called(x)}`, `The disks return to that point and everything written since then is lost.${snapshotNote(vm)}`, "Restore", () => post(`${one(x)}/rollback`)) },
      { label: "Delete…", icon: "trash", danger: true, why: no || template || asleep || (x.copies > 0 && "Its copies use it: separate them first"), run: () => ask(`Delete ${called(x)}`, `Only the snapshot is deleted: the current disks do not change.${x.copies == null || off ? "" : " The machine stops meanwhile: nothing noticeable with small disks, and some seconds for each 100 GiB written in them. With the machine off it goes by itself."}`, "Delete", () => run(one(x), { method: "DELETE" })) },
    ].filter(Boolean);
    const w = rule?.waiting, made = rule?.rule ?? rule?.general;
    // One after another: each one changes the same tables.
    const clear = () => ask(`Delete ${plural(w.go.length, "old automatic snapshot")} of ${name}`, `Those of ${w.go.map((n) => list.find((x) => x.name === n)).filter(Boolean).map((x) => date(x.created)).join("; ")}. The current disks do not change, but there is no way back to those moments.`, "Delete",
      async () => { for (const n of w.go) await run(one({ name: n }), { method: "DELETE" }); });
    const newest = [...list].sort((a, b) => b.created - a.created), shown = all ? newest : newest.slice(0, SHOWN);
    const held = Math.max(...(rule?.held_ms ?? [0]).map((x) => x ?? 0)), focused = el.contains(document.activeElement);
    redraw(el, [
      h("header", {}, h("h2", {}, "Snapshots"), btn("Take…", add, "plain", { why: no || template || asleep || (!vm.disks.length && "It has no disks") })),
      w && h("div", { class: "alert-text" }, h("p", {}, `No automatic ones have been made since ${date(w.since)}: only ${bytes(w.free)} are free in ${w.place}. ${w.go.length ? `Deleting the ${plural(w.go.length, "oldest one", "oldest ones")} ${w.freed === null ? "would free some" : `would free about ${bytes(w.freed)}`}${w.enough ? "" : ", which is not enough"}.` : "There are no old automatic ones to delete."}${w.by_hand ? ` There ${w.by_hand === 1 ? "is 1 made by hand, which only a person deletes" : `are ${w.by_hand} made by hand, which only a person deletes`}.` : ""}`),
        w.go.length > 0 && h("div", { class: "line" }, btn("Delete them…", clear, "plain", { why: no || template || asleep }))),
      rule?.kept && h("p", { class: "alert-text" }, `${rule.kept}.`),
      shown.length ? h("ul", {}, shown.map((x) => h("li", { "data-key": x.name }, h("span", { class: "grow" }, nameOf(x), h("small", {}, `${date(x.created)}${x.memory ? x.memory.lost ? ", with a memory that cannot be used" : `, with ${bytes(x.memory.bytes)} of memory` : ""}${x.copies == null ? "" : x.copies ? `, used by ${plural(x.copies, "copy", "copies")}` : ", no copy uses it any more"}`)), menuButton(() => items(x), `Actions for ${called(x)}`)))) : h("p", { class: "muted" }, "None yet"),
      newest.length > SHOWN && btn(all ? "Show fewer" : `Show all ${newest.length}`, () => { all = !all; draw(vm); }, "plain"),
      made && vm.disks.length > 0 && h("p", { class: "muted" }, `${snapshotText(made)}${rule.next && !w ? off ? ". The next one, as soon as it runs" : `. The next one, on ${date(rule.next)}` : ""}. `, can("administrator", "vm-configure", id) && reached(S) && !vm.template && !vm.unread && btn("Change…", () => editOwn(url, name, rule), "plain")),
      held > 1000 && h("p", { class: "muted" }, `The last one stopped the machine for ${(held / 1000).toFixed(1)} s, taking or deleting it. That grows with what its disks have written.${rule.spaced && !off ? " So the automatic ones are made further apart than their rule says." : ""}`),
    ]);
    if (focused && !el.contains(document.activeElement)) el.querySelector("button")?.focus();
  }

  return { el, async update(vm, now) {
    // The automatic ones are made without anybody touching the machine.
    if (now === key && Date.now() - read < 60000) return;
    [key, read] = [now, Date.now()];
    const mine = ++turn;
    if (vm.disks.length && reached(S)) {
      const again = () => { key = ""; };
      const [l, r] = await Promise.all([api(`${url}/snapshots`).catch(() => { again(); return list; }), api(`${url}/snapshot-rule`).catch(() => rule)]);
      // On a slow node one that began before may end after: it would say again how the machine was.
      if (mine !== turn) return;
      [list, rule] = [l, r];
    } else if (!vm.disks.length) list = [];
    draw(vm);
  } };
}

export const generalSnapshots = (S, vmName, allowed) => {
  const text = h("span", {}, "…");
  const read = () => api(`${S.base}/snapshot-rule`).then((r) => {
    const own = Object.keys(r.own).length, wait = Object.keys(r.waiting).length;
    text.textContent = `${r.rule.every_hours ? `Every machine that is running, ${every(r.rule.every_hours)}, keeping ${keepText(r.rule.keep)}` : "Off"}${own ? `. ${plural(own, "machine")} with a rule of ${own === 1 ? "its" : "their"} own` : ""}${wait ? `. ${plural(wait, "machine")} without new ones until there is free space` : ""}`;
  }).catch((e) => { text.textContent = e.message; });
  read();
  return [text, allowed && btn("Change…", () => attempt(editGeneral(S, vmName, read)), "plain")];
};

// ---- Suspended machines ----

export const suspendAction = (vm) => ({
  label: "Suspend…", icon: "suspend", why: vm.status !== "running" ? "It is not running" : vm.disks.some((d) => d.encrypted) ? "Its disks are encrypted, and its memory has their keys" : vm.protected && "High availability protects it, and its memory would be only on this node",
  run: () => attempt((async () => {
    const { reasons, agent } = await api(`${vm.url}/memory`);
    if (reasons.length) throw new Error(`It cannot be suspended: ${reasons.join(". ")}`);
    openDialog(`Suspend ${vm.settings.name}`, [
      h("p", {}, "Its memory is written to the drive of the node and it goes off. When it is started again it goes on where it was, also if the node was restarted in the meantime."),
      h("p", {}, `It takes up to ${bytes(vm.settings.memory_mib * 2 ** 20)}, and has whatever its system had in memory, such as passwords and keys: only this node can read it, like its disks.`),
      h("p", { class: agent ? "" : "alert-text" }, agent ? "Its clock stops meanwhile, and its guest agent puts it right when it goes on." : "No guest agent answers in it. When it goes on its clock will be late by as long as it was suspended, until its own system sets it. Meanwhile logins, certificates and databases in it may fail."),
      h("p", { class: "muted" }, "Until it goes on its disks cannot change, and it stays on this node. It cannot go on with its memory after changing the version of QEMU or the processor of the node, only from its disks. Its connections will probably have closed."),
    ], "Suspend", () => run(`${vm.url}/power/suspend`, { method: "POST" }));
  })()),
});

const checks = new Map();
/** What a suspended machine says at the top of its page. */
export function suspendedNotes(vm) {
  const m = vm.suspended, late = vm.agent?.late;
  if (!m) return late?.seconds > 1 ? [h("li", { class: "plain" }, `It went on again on ${date(late.at)}, and its clock lost ${duration(late.seconds)} meanwhile. No guest agent has put it right: check the time in its system.`)] : [];
  const forget = () => ask(`Forget the memory of ${vm.settings.name}`, "It will start from its disks, as after a power cut: what its programs had not saved is lost.", "Forget", () => run(`${vm.url}/memory`, { method: "DELETE" }));
  if (m.astray) return [h("li", { class: "bad" }, `It was interrupted while it returned to a snapshot, and it is not known which: ${m.astray}. Return to one of its snapshots.`)];
  // The rest of the page says why, and that nothing of it is touched.
  if (vm.unread) return [h("li", { class: "plain" }, m.at ? `Suspended since ${date(m.at)}. Its memory is kept with the rest.` : "It is suspended. Its memory is kept with the rest.")];
  if (m.returning && m.under_way) return [h("li", { class: "plain" }, `It is returning to snapshot ${m.returning}.`)];
  if (m.returning) return [h("li", { class: "bad" }, `It was interrupted while it returned to snapshot ${m.returning}. Start it to finish.`)];
  const text = h("p", {}, m.lost ? "It is suspended." : `Suspended since ${date(m.at)}. Its memory takes up ${bytes(m.bytes)}.`), key = `${vm.url} ${m.at}`;
  // Not possible to go on: without its memory it is one step, not two.
  const fromDisks = () => ask(`Start ${vm.settings.name} from its disks`, "Its memory is lost, with what its programs had not saved. Its system starts as after a power cut.", "Start and lose its memory", async () => { await run(`${vm.url}/memory`, { method: "DELETE" }); await run(`${vm.url}/power/start`, { method: "POST" }); });
  const why = !can("operator", "vm-power", vm.id) && beyond("operator", "vm-power"), line = h("div", { class: "line" }, btn("Forget its memory…", forget, "plain", { why }));
  const show = ({ reasons: r, way_back: w }) => {
    if (!r.length) return;
    text.textContent = `It is suspended, and it cannot go on where it was: ${r.join(". ")}. ${w ? `You can ${w} and resume it, or start it from its disks and lose its memory.` : "You can start it from its disks and lose its memory."}`;
    redraw(line, [btn("Start from its disks…", fromDisks, "plain", { why })]);
  };
  const had = checks.get(key);
  if (had) show(had);
  if (!had || Date.now() - had.at > 60000) api(`${vm.url}/memory`).then((c) => { checks.set(key, { ...c, at: Date.now() }); show(c); }).catch(() => {});
  return [h("li", { class: "plain" }, text, line)];
}
