// The first screen: is everything all right and, if not, what to do. Then the machines.
// Also the page of one node, with its use over time and its machines.

import { attempt, btn, bytes, date, duration, h, icon, mib, pct, plural, redraw, save, saved, statusName, usedOf } from "./lib.js";
import { menuButton, meter, table } from "./widgets.js";
import { usagePanel } from "./usage.js";
import { can, everywhere, limitTo } from "./users.js";
import { moveProgress } from "./migrate.js";
import { fleet, lastSeen, reached } from "./nodes.js";
import { guestAddress, guestWords } from "./guest.js";
import { progress } from "./backups.js";
import { insideOf, markName, osMark } from "./marks.js";
import { signsOf } from "./signs.js";
import { boxList, containerRows, mayContain, mayStart, newContainer } from "./containers.js";
import { makers, newVm } from "./create.js";
import { changes, tagAll } from "./settings.js";
import { KINDS, actions, each, fallen, forceStop, fullName, go, kindOf, leaving, mayOperate, memoryShare, minutes, networks, returning, vmLabel, vmMenu, waiting } from "./machines.js";

const idle = (v) => v.status === "stopped" || !reached(v.home);
const using = (percent, text) => h("span", { class: "use fixed" }, h("span", {}, text), meter(percent));
const boxButton = (N = fleet.own()) => (mayContain(N) || mayStart(N)) && btn("New container…", () => attempt(newContainer(N)));
const newButton = (N) => btn([icon("plus"), "New machine…"], N ? () => newVm(N) : () => newVm(fleet.own()), "primary");

// ---- The machines of one node or of all ----

const SHOWN = [["", "All"], ...KINDS];

function machineList(vms, { all, empty }) {
  const fresh = (v) => vms().find((x) => x.key === v.key) ?? v;
  const selected = new Set();
  let kind = "";
  const filter = h("input", { type: "search", placeholder: "Filter", "aria-label": "Filter machines", oninput: () => draw() });
  const bulk = h("div", { class: "bulk", hidden: true });
  const kinds = h("div", { class: "ranges", role: "group", "aria-label": "Show" });
  const chosen = () => vms().filter((v) => selected.has(v.key));
  const work = (v) => v.backup ?? v.clone;
  const aside = (v) => (!reached(v.home) ? lastSeen(v, statusName(v.status).toLowerCase()) : work(v) ? `${v.backup ? "backing up" : "copying"} ${pct(progress(work(v)))}` : moveProgress(v));
  /** The one action that makes sense on a machine that is off, without opening anything. */
  const quick = (v) => { const a = actions(v).start; return a && !a.why && btn(icon("play"), () => actions(fresh(v)).start?.run(), "square quick", { "aria-label": `${a.label} ${fullName(v)}`, title: a.label }); };

  const list = table({
    label: "Machines", id: (v) => v.key, sort: "name", selected, onselect: tools, menu: (v) => vmMenu(fresh(v)), open: (v) => go(v.href), name: (v) => fullName(v),
    columns: [
      { id: "name", label: "Name", value: (v) => v.settings.name, sig: (v) => `${v.settings.name} ${v.href} ${v.settings.note} ${insideOf(v)}`, cell: (v) => h("a", { class: "name", href: v.href, title: v.settings.note || markName(insideOf(v)) || null }, osMark(v), v.settings.name) },
      { id: "tags", label: "Tags", hide: "medium roomy of-tag", value: (v) => (v.settings.tags ?? []).join(", ") || "\uffff", cell: (v) => h("span", { class: "cut tags", title: (v.settings.tags ?? []).join(", ") }, (v.settings.tags ?? []).join(", ")) },
      ...(all ? [{ id: "node", label: "Node", hide: "narrow of-node", value: (v) => v.home.name ?? "", cell: (v) => h("a", { href: v.home.home }, v.home.name) }] : []),
      { id: "id", label: "ID", num: true, hide: "narrow slim", value: (v) => v.id },
      { id: "status", label: "State", value: (v) => (reached(v.home) ? statusName(v.status) : "Not reachable"), sig: (v) => `${reached(v.home)} ${v.status} ${fallen(v)} ${v.aside?.done} ${Boolean(v.problem)} ${v.template} ${waiting(v)} ${changes(v).length} ${leaving(v)} ${returning(v)} ${v.migration?.stage} ${v.migration?.decide} ${aside(v)}`, cell: (v) => [vmLabel(v), aside(v) && h("span", { class: "muted narrow" }, `, ${aside(v)}`)] },
      { id: "cpu", label: "Processor", value: (v) => (idle(v) ? -1 : v.cpu_percent), hide: "medium", sig: (v) => `${idle(v)} ${Math.round(v.cpu_percent)} ${v.settings.cores}`,
        cell: (v) => (idle(v) ? plural(v.settings.cores, "core") : using(v.cpu_percent, `${pct(v.cpu_percent)} of ${plural(v.settings.cores, "core")}`)) },
      { id: "memory", label: "Memory", hide: "narrow", value: (v) => v.settings.memory_mib, sig: (v) => `${idle(v)} ${Math.round(memoryShare(v))} ${v.settings.memory_mib}`,
        cell: (v) => (idle(v) ? mib(v.settings.memory_mib) : using(memoryShare(v), usedOf(v.memory_used, v.settings.memory_mib * 2 ** 20))) },
      { id: "disk", label: "Disk", num: true, hide: "medium roomy", value: (v) => v.disks.reduce((n, d) => n + d.size_gib, 0), cell: (v) => (v.disks.length ? `${v.disks.reduce((n, d) => n + d.size_gib, 0)} GiB` : "–") },
      { id: "network", label: "Network", hide: "wide", value: (v) => networks(v.settings) },
      { id: "address", label: "Address", hide: "wide", value: guestAddress, cell: (v) => h("span", { class: "num" }, guestAddress(v)) },
      { id: "uptime", label: "On for", num: true, hide: "medium of-time", value: (v) => (v.started && !idle(v) ? Date.now() / 1000 - v.started : 0), sig: (v) => (v.started && !idle(v) ? Math.floor((Date.now() / 1000 - v.started) / 60) : ""), cell: (v) => (v.started && !idle(v) ? minutes(v.started) : "") },
      { id: "more", label: "", value: () => 0, sig: (v) => `${reached(v.home)} ${v.status} ${v.template} ${v.home.limit}`, cell: (v) => h("span", { class: "acts" }, quick(v), menuButton(() => vmMenu(fresh(v)), `Actions for ${fullName(v)}`)) },
    ],
    empty: () => (vms().length ? h("p", {}, "No machine matches.") : empty()),
  });

  function tools() {
    const vms = chosen();
    bulk.hidden = !vms.length;
    // Each one as far as its node allows, and only where there is somebody to ask.
    const some = (test) => vms.filter((v) => test(v) && mayOperate(v));
    const act = (label, targets, fn, none) => btn(targets.length && targets.length < vms.length ? `${label} ${targets.length}` : label, () => fn(targets), "", { why: !targets.length && none });
    const away = vms.filter((v) => !reached(v.home)).length;
    redraw(bulk, [h("span", {}, `${vms.length} selected${away ? `, ${away} not reachable` : ""}`),
      act("Start", some((v) => v.status === "stopped" && !v.template), (t) => attempt(each(t, "start")), "None of them can be started now"),
      act("Shut down", some((v) => v.status === "running"), (t) => attempt(each(t, "shutdown")), "None of them can be shut down now"),
      act("Force stop…", some((v) => v.status !== "stopped"), forceStop, "None of them is on, or you may not stop them"),
      act("Tags…", vms.filter((v) => reached(v.home) && limitTo(v.home.limit, () => can("administrator", "vm-configure", v.id))), tagAll, "You may not change them"),
      btn("Clear", () => { selected.clear(); draw(); }, "plain")]);
  }
  let key = "", tabs = "";
  function draw() {
    const words = filter.value.toLowerCase().split(/\s+/).filter(Boolean), total = vms();
    const counts = SHOWN.map(([k]) => (k ? total.filter((v) => kindOf(v) === k).length : total.length));
    if (kind && !counts[SHOWN.findIndex(([k]) => k === kind)]) kind = "";
    const now = JSON.stringify([counts, kind]);
    if (now !== tabs) {
      tabs = now;
      const at = [...kinds.children].findIndex((b) => b === document.activeElement), k = at >= 0 && kinds.children[at].dataset.k;
      kinds.replaceChildren(...SHOWN.flatMap(([k, text], i) => (counts[i] || !i ? [btn([text, h("span", { class: "num" }, String(counts[i]))], () => { kind = k; draw(); }, "plain", { "aria-pressed": String(kind === k), "data-k": k })] : [])));
      if (at >= 0) kinds.querySelector(`[data-k="${k}"]`)?.focus();
    }
    const some = total.filter((v) => (!kind || kindOf(v) === kind) && words.every((w) => `${v.id} ${v.settings.name} ${v.settings.tags ?? ""} ${all ? v.home.name : ""} ${reached(v.home) ? statusName(v.status) : "not reachable"} ${networks(v.settings)} ${guestWords(v)}`.toLowerCase().includes(w)));
    for (const key of selected) if (!some.some((v) => v.key === key)) selected.delete(key);
    list.el.classList.toggle("untagged", !total.some((v) => v.settings.tags?.length));
    list.set(some);
    const mine = JSON.stringify(chosen().map((v) => [v.key, v.status, v.home.state, v.home.limit]));
    if (mine !== key) { key = mine; tools(); }
  }
  const bar = h("div", { class: "bar" }, h("h2", {}, "Machines"), kinds, h("span", { class: "grow" }), filter);
  return { el: h("section", { "aria-label": "Machines" }, bar, bulk, list.el), update() { bar.hidden = !vms().length; draw(); } };
}

// ---- What there is to know ----

const LEVEL = { bad: ["failed", "Problem"], warn: ["warn", "Take a look"], note: ["stopped", "Worth doing"] };
const hidden = () => new Set(saved("hidden", "").split("\n").filter(Boolean));

/** Every sign with its action. The ones that are only advice can be put away, in this browser. */
export function signList() {
  const list = h("ul", { class: "signs" });
  let key = "";
  const act = (a, kind = "") => (!a ? null : a.run ? btn(a.label, a.run, kind) : h("a", { class: `btn ${kind}`, href: a.href }, a.label));
  return { el: list, set(signs) {
    const away = hidden(), shown = signs.filter((s) => s.level !== "note" || !away.has(s.id));
    // The same advice for several nodes is one line: following it begins with the first.
    const same = (s) => (s.level === "note" ? signs.filter((x) => x.level === "note" && x.title === s.title && !away.has(x.id)) : [s]);
    for (let i = shown.length; i--;) if (same(shown[i])[0] !== shown[i]) shown.splice(i, 1);
    const names = (s) => { const all = same(s).map((x) => x.home.name); return all.length > 3 ? plural(all.length, "node") : all.join(", ").replace(/, ([^,]*)$/, " and $1"); };
    const now = JSON.stringify(shown.map((s) => [names(s), s.id, s.level, s.title, s.detail, s.act?.label, s.also?.label]));
    if (now === key) return;
    key = now;
    const at = [...list.querySelectorAll(".btn")].indexOf(document.activeElement);
    redraw(list, shown.map((s) => h("li", { class: s.level, "data-key": `${s.home.name} ${s.id}` }, h("span", { class: `state ${LEVEL[s.level][0]}` }, h("span", { class: "sr" }, `${LEVEL[s.level][1]}: `)),
      h("div", { class: "grow" }, h("b", {}, s.title), fleet.several() && s.key !== "node" && h("span", { class: "muted" }, ` on ${names(s)}`), s.detail && h("p", {}, s.detail)),
      h("div", { class: "line" }, s.level === "note" && btn("Not now", () => { save("hidden", [...hidden(), ...same(s).map((x) => x.id)].join("\n")); key = ""; this.set(signs); }, "plain", { "aria-label": `Not now: ${s.title}` }), act(s.also, "plain"), act(s.act)))));
    if (at >= 0 && !list.contains(document.activeElement)) (list.querySelectorAll(".btn")[at] ?? list.querySelector(".btn"))?.focus();
  } };
}

/** One line, never more than is known. */
export function verdict(signs, known) {
  const bad = signs.filter((s) => s.level === "bad").length, warn = signs.filter((s) => s.level === "warn").length;
  if (bad) return `${plural(bad, "problem")}${warn ? `, and ${plural(warn, "thing")} to look at` : ""}`;
  if (warn) return `${plural(warn, "thing")} to look at`;
  return known ? "No problems found" : "Still looking";
}

const UNSEEN = ["Nothing to show here", "Your role does not include seeing this node nor its machines. What it includes is in the menu."];

/** What is left of the node, in one line. */
function room() {
  const el = h("dl", { class: "room" });
  let key = "";
  return { el, update(N) {
    const n = N.node, known = everywhere() && n.memory_used !== null && !fleet.several();
    el.hidden = !known;
    if (!known) return;
    const drives = N.storage.filter((l) => l.total), free = drives.reduce((a, l) => a + l.free, 0), total = drives.reduce((a, l) => a + l.total, 0);
    const now = `${Math.round(n.cpu_percent)} ${Math.round(n.memory_used / 2 ** 27)} ${free >> 28} ${total}`;
    if (now === key) return;
    key = now;
    const one = (name, text, share, href) => h("div", {}, h("dt", {}, name), h("dd", {}, h("a", { href }, text), meter(share)));
    redraw(el, [one("Processor", `${pct(n.cpu_percent)} of ${plural(n.cores, "core")}`, n.cpu_percent, "#/local"),
      one("Memory", `${bytes(n.memory_total - n.memory_used)} free of ${bytes(n.memory_total)}`, (n.memory_used / n.memory_total) * 100, "#/local"),
      ...(drives.length ? [one("Storage", `${bytes(free)} free of ${bytes(total)}`, ((total - free) / total) * 100, "#/storage")] : [])]);
  } };
}

/** Nothing yet: what to do, in the place of the machines. */
const firstSteps = () => {
  const admin = makers().length > 0;
  return admin ? h("div", { class: "begin" }, h("h2", {}, "No machines yet"),
    h("p", {}, "To make one you need a name and the installation disc of its system, which can be uploaded on the way."),
    h("div", { class: "line" }, newButton(), everywhere("administrator", "images-manage") && h("a", { class: "btn", href: "#/imports" }, "Import from another platform")))
    : h("p", {}, "There are no machines that you can use yet. An administrator can give you access to them.");
};

export function overviewPage() {
  const S = fleet.own(), title = h("h1"), detail = h("p", { class: "muted" }), signs = signList(), space = room();
  const list = machineList(fleet.vms, { all: true, empty: firstSteps }), boxes = boxList(fleet.list);
  const make = h("span", {}, newButton()), contain = h("span");
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, title, detail), h("div", { class: "tools" }, contain, make)), signs.el, space.el, list.el, boxes.el],
    update() {
      const nodes = fleet.list(), all = nodes.map(signsOf), found = all.flatMap((x) => x ?? []), vms = fleet.vms(), held = nodes.flatMap(containerRows).length;
      found.sort((a, b) => ["bad", "warn", "note"].indexOf(a.level) - ["bad", "warn", "note"].indexOf(b.level));
      title.textContent = S.lost ? "Not known now" : verdict(found, all.every(Boolean) && !S.backups.late && (!everywhere() || S.known));
      const away = nodes.filter((N) => !reached(N)).length;
      detail.textContent = S.lost ? `This is how it was at ${date(S.lost / 1000)}` : [fleet.several() && `${plural(nodes.length, "node")}${away ? `, ${away} not reachable` : ""}`,
        vms.length > 0 && plural(vms.length, "machine"), held > 0 && plural(held, "container")].filter(Boolean).join(", ") || S.node.hostname || "";
      make.hidden = !vms.length || !makers().length;
      if (!contain.firstChild) contain.append(...[boxButton()].filter(Boolean));
      if (S.node.refused && !fleet.several()) [title.textContent, detail.textContent] = UNSEEN;
      list.el.hidden = boxes.el.hidden = Boolean(S.node.refused && !fleet.several());
      signs.set(found);
      space.update(S);
      list.update();
      boxes.update();
    },
  };
}

/** One node: what it uses and what runs on it. */
export function nodePage(N) {
  const title = h("h1"), detail = h("p", { class: "muted" }), could = h("p", { class: "muted" }), signs = signList();
  const use = usagePanel(`${N.base}/node/metrics`, () => { const n = N.node; return { on: true, cpu: n.cpu_percent, coresText: `of ${plural(n.cores, "core")}`, memory: n.memory_used, total: n.memory_total, linux: n.bridge_supported }; });
  const list = machineList(() => N.vms, { all: false, empty: () => h("p", {}, "There are no machines on this node.") }), boxes = boxList(() => [N]), contain = h("span");
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, title, detail, could), h("div", { class: "tools" }, contain, makers().includes(N) && newButton(N))), signs.el, use.el, list.el, boxes.el],
    update() {
      const n = N.node;
      title.textContent = N.base ? N.name : n.hostname ?? "This node";
      detail.textContent = n.refused ? UNSEEN[1] : `${n.os ?? ""}, on for ${duration(n.uptime)}, Oxhive ${n.version}`;
      // A node from before does not say it.
      could.hidden = !reached(N) || !n.memory_could;
      could.textContent = could.hidden ? "" : `All that runs here together could take ${bytes(n.memory_could)} of memory: ${bytes(n.memory_could - n.memory_besides)} that it was given and ${bytes(n.memory_besides)} for the programs that run the machines. There are ${bytes(n.memory_room)} for it.${n.memory_could > n.memory_room ? " It is not refused, but if all of it used what it has, the node would run out." : ""}`;
      signs.set(signsOf(N) ?? []);
      // Limited users do not get the load of the node.
      use.el.hidden = !everywhere() || !reached(N) || Boolean(n.refused);
      if (!use.el.hidden) use.update();
      if (!contain.firstChild) contain.append(...[boxButton(N)].filter(Boolean));
      list.update();
      boxes.update();
    },
  };
}
