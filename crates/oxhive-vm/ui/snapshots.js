// The snapshots of a machine, and the rule that makes and deletes them.

import { api, ask, attempt, btn, bytes, date, field, h, openDialog, plural, run, select } from "./lib.js";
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
const every = (n) => (n === 24 ? "every day" : n % 24 === 0 ? `every ${n / 24} days` : `every ${plural(n, "hour")}`);
export const snapshotText = (r) => (r?.every_hours ? `One ${every(r.every_hours)}, keeping ${keepText(r.keep)}` : "None are made by themselves");
const nameOf = (x) => (x.automatic ? "Automatic" : x.name);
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
  openDialog("Automatic snapshots", [...ruleFields(r.rule, `${S.base}/snapshot-rule/preview`, vmName), h("p", { class: "muted" }, "For every machine without a rule of its own.")],
    "Save", async (f) => { await run(`${S.base}/snapshot-rule`, { method: "PUT", body: readRule(f) }); after(); }, { wide: true });
}

function editOwn(url, name, r) {
  const own = r.rule, box = h("div", { class: "fields inner", hidden: !own }, ruleFields(own ?? r.general, `${url}/snapshot-rule/preview`));
  const which = select("Rule", "which", [["", `The general one: ${snapshotText(r.general).replace(/^./, (x) => x.toLowerCase())}`], ["own", "One of its own"]], own ? "own" : "");
  which.addEventListener("change", (e) => { box.hidden = !e.target.value; });
  openDialog(`Automatic snapshots of ${name}`, [which, box], "Save", (f) => run(`${url}/snapshot-rule`, { method: "PUT", body: { rule: f.get("which") ? readRule(f) : null } }), { wide: true });
}

const SHOWN = 6;

/** The panel in the page of a machine. */
export function snapshotsPanel(S, id) {
  const url = `${S.base}/vms/${id}`, el = h("section", { class: "panel" });
  let key = "", read = 0, list = [], rule = null, all = false;

  function draw(vm) {
    const name = vm.settings.name, template = vm.template && "Turn it back into a machine first", off = vm.status === "stopped" && !vm.template;
    const no = !reached(S) ? `${S.name} does not answer` : vm.unread ? "Its files cannot be read" : !can("operator", "vm-snapshot", id) && beyond("operator", "vm-snapshot");
    const add = () => openDialog("Take snapshot", field("Name", "name", { maxlength: 40, ...NAME, placeholder: "before-upgrade", autocomplete: "off" }), "Take", (f) => post(`${url}/snapshots`, { name: f.get("name") }));
    const one = (x) => `${url}/snapshots/${encodeURIComponent(x.name)}`, called = (x) => (x.automatic ? `the one of ${date(x.created)}` : x.name);
    const items = (x) => [
      { label: "Restore…", icon: "reset", why: no || template || (!off && "Shut it down first"), run: () => ask(`Restore ${called(x)}`, `The disks return to that point and everything written since then is lost.${snapshotNote(vm)}`, "Restore", () => post(`${one(x)}/rollback`)) },
      { label: "Delete…", icon: "trash", danger: true, why: no || template, run: () => ask(`Delete ${called(x)}`, "Only the snapshot is deleted: the current disks do not change.", "Delete", () => run(one(x), { method: "DELETE" })) },
    ];
    const w = rule?.waiting, made = rule?.rule ?? rule?.general;
    // One after another: each one changes the same tables.
    const clear = () => ask(`Delete ${plural(w.go.length, "old automatic snapshot")} of ${name}`, `Those of ${w.go.map((n) => list.find((x) => x.name === n)).filter(Boolean).map((x) => date(x.created)).join("; ")}. The current disks do not change, but there is no way back to those moments.`, "Delete",
      async () => { for (const n of w.go) await run(one({ name: n }), { method: "DELETE" }); });
    const newest = [...list].sort((a, b) => b.created - a.created), shown = all ? newest : newest.slice(0, SHOWN);
    const held = Math.max(...(rule?.held_ms ?? [0]).map((x) => x ?? 0)), focused = el.contains(document.activeElement);
    el.replaceChildren(...[
      h("header", {}, h("h2", {}, "Snapshots"), btn("Take", add, "plain", { why: no || template || (!vm.disks.length && "It has no disks") })),
      w && h("div", { class: "alert-text" }, h("p", {}, `No automatic ones are made since ${date(w.since)}: only ${bytes(w.free)} are free in ${w.place}. ${w.go.length ? `Deleting the ${plural(w.go.length, "oldest one", "oldest ones")} ${w.freed === null ? "would free some" : `would free about ${bytes(w.freed)}`}${w.enough ? "" : ", which is not enough"}.` : "There are no old automatic ones to delete."}${w.by_hand ? ` There ${w.by_hand === 1 ? "is 1 made by hand, which only a person deletes" : `are ${w.by_hand} made by hand, which only a person deletes`}.` : ""}`),
        w.go.length > 0 && h("div", { class: "line" }, btn("Delete them…", clear, "plain", { why: no || template }))),
      rule?.kept && h("p", { class: "alert-text" }, `${rule.kept}.`),
      shown.length ? h("ul", {}, shown.map((x) => h("li", {}, h("span", { class: "grow" }, nameOf(x), h("small", {}, date(x.created))), menuButton(() => items(x), `Actions for ${called(x)}`)))) : h("p", { class: "muted" }, "None yet"),
      newest.length > SHOWN && btn(all ? "Show fewer" : `Show all ${newest.length}`, () => { all = !all; draw(vm); }, "plain"),
      made && vm.disks.length > 0 && h("p", { class: "muted" }, `${snapshotText(made)}${rule.next && !w ? off ? ". The next one, as soon as it runs" : `. The next one, on ${date(rule.next)}` : ""}. `, can("administrator", "vm-configure", id) && reached(S) && !vm.template && !vm.unread && btn("Change…", () => editOwn(url, name, rule), "plain")),
      held > 1000 && h("p", { class: "muted" }, `The last one stopped the machine for ${(held / 1000).toFixed(1)} s, taking or deleting it. That grows with what its disks have written.`),
    ].filter(Boolean));
    if (focused) el.querySelector("button")?.focus();
  }

  return { el, async update(vm, now) {
    // The automatic ones are made without anybody touching the machine.
    if (now === key && Date.now() - read < 60000) return;
    [key, read] = [now, Date.now()];
    if (vm.disks.length && reached(S)) {
      const again = () => { key = ""; };
      const [l, r] = await Promise.all([api(`${url}/snapshots`).catch(() => { again(); return list; }), api(`${url}/snapshot-rule`).catch(() => rule)]);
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
  return [text, allowed && btn("Change", () => attempt(editGeneral(S, vmName, read)), "plain")];
};
