// The first screen: is everything all right and, if not, what to do. Then the machines.
// Also the page of one node, with its use over time and its machines.

import { attempt, btn, bytes, date, duration, h, icon, mib, pct, plural, save, saved, statusName } from "./lib.js";
import { menuButton, meter, spark, table } from "./widgets.js";
import { usagePanel } from "./usage.js";
import { everywhere } from "./users.js";
import { moveProgress } from "./migrate.js";
import { fleet, lastSeen, reached } from "./nodes.js";
import { guestAddress, guestWords } from "./guest.js";
import { progress } from "./backups.js";
import { signsOf } from "./signs.js";
import { chooseNode, makers, newVm } from "./settings.js";
import { actions, each, forceStop, fullName, go, leaving, mayOperate, memoryShare, minutes, networks, returning, vmLabel, vmMenu, waiting } from "./machines.js";

const idle = (v) => v.status === "stopped" || !reached(v.home);
const using = (percent, text) => [h("span", {}, text), meter(percent)];
const newButton = (N) => btn([icon("plus"), "New machine"], N ? () => newVm(N) : chooseNode, "primary");

// ---- The machines of one node or of all ----

const KINDS = [["", "All", () => true], ["on", "On", (v) => !idle(v)], ["off", "Off", (v) => v.status === "stopped" && !v.template && reached(v.home)], ["trouble", "With problems", (v) => Boolean(v.problem || v.migration?.decide || v.tpm_lost)], ["templates", "Templates", (v) => v.template]];

function machineList(vms, { all, empty }) {
  const fresh = (v) => vms().find((x) => x.key === v.key) ?? v;
  const selected = new Set();
  let kind = "";
  const filter = h("input", { type: "search", placeholder: "Filter", "aria-label": "Filter machines", oninput: () => draw() });
  const bulk = h("div", { class: "bulk", hidden: true });
  const kinds = h("div", { class: "ranges", role: "group", "aria-label": "Show" });
  const chosen = () => vms().filter((v) => selected.has(v.key));
  const recent = (v) => v.home.history?.vms[v.id]?.cpu ?? [];
  const work = (v) => v.backup ?? v.clone;
  const aside = (v) => (!reached(v.home) ? lastSeen(v, statusName(v.status).toLowerCase()) : work(v) ? `${v.backup ? "backing up" : "copying"} ${pct(progress(work(v)))}` : moveProgress(v));
  /** The one action that makes sense on a machine that is off, without opening anything. */
  const quick = (v) => { const a = actions(v).start; return a && !a.why && btn(icon("play"), () => actions(fresh(v)).start?.run(), "square quick", { "aria-label": `${a.label} ${fullName(v)}`, title: a.label }); };

  const list = table({
    label: "Machines", id: (v) => v.key, sort: "name", selected, onselect: tools, menu: (v) => vmMenu(fresh(v)), open: (v) => go(v.href), name: (v) => fullName(v),
    columns: [
      { id: "name", label: "Name", value: (v) => v.settings.name, sig: (v) => `${v.settings.name} ${v.href}`, cell: (v) => h("a", { class: "name", href: v.href }, v.settings.name) },
      ...(all ? [{ id: "node", label: "Node", hide: "narrow of-node", value: (v) => v.home.name ?? "", cell: (v) => h("a", { href: v.home.home }, v.home.name) }] : []),
      { id: "id", label: "ID", num: true, hide: "narrow", value: (v) => v.id },
      { id: "status", label: "State", value: (v) => (reached(v.home) ? statusName(v.status) : "Not reachable"), sig: (v) => `${reached(v.home)} ${v.status} ${Boolean(v.problem)} ${v.template} ${waiting(v)} ${leaving(v)} ${returning(v)} ${v.migration?.stage} ${v.migration?.decide} ${aside(v)}`, cell: (v) => [vmLabel(v), aside(v) && h("span", { class: "muted narrow" }, `, ${aside(v)}`)] },
      { id: "cpu", label: "Processor", value: (v) => (idle(v) ? -1 : v.cpu_percent), hide: "medium", sig: (v) => (idle(v) ? "" : `${recent(v)}`),
        cell: (v) => (idle(v) ? "" : h("span", { class: "use" }, spark(recent(v)), h("span", {}, pct(v.cpu_percent)))) },
      { id: "cores", label: "Cores", num: true, hide: "medium", value: (v) => v.settings.cores },
      { id: "memory", label: "Memory", hide: "narrow", value: (v) => v.settings.memory_mib, sig: (v) => `${idle(v)} ${Math.round(memoryShare(v))} ${v.settings.memory_mib}`,
        cell: (v) => h("span", { class: "use" }, idle(v) ? h("span", {}, mib(v.settings.memory_mib)) : using(memoryShare(v), `${bytes(v.memory_used)} of ${mib(v.settings.memory_mib)}`)) },
      { id: "disk", label: "Disk", num: true, hide: "medium", value: (v) => v.disks.reduce((n, d) => n + d.size_gib, 0), cell: (v) => (v.disks.length ? `${v.disks.reduce((n, d) => n + d.size_gib, 0)} GiB` : "–") },
      { id: "network", label: "Network", hide: "wide", value: (v) => networks(v.settings) },
      { id: "address", label: "Address", hide: "wide", value: guestAddress, cell: (v) => h("span", { class: "num" }, guestAddress(v)) },
      { id: "uptime", label: "On for", num: true, hide: "medium", value: (v) => (v.started && !idle(v) ? Date.now() / 1000 - v.started : 0), sig: (v) => (v.started && !idle(v) ? Math.floor((Date.now() / 1000 - v.started) / 60) : ""), cell: (v) => (v.started && !idle(v) ? minutes(v.started) : "") },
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
    bulk.replaceChildren(h("span", {}, `${vms.length} selected${away ? `, ${away} not reachable` : ""}`),
      act("Start", some((v) => v.status === "stopped" && !v.template), (t) => attempt(each(t, "start")), "None of them can be started now"),
      act("Shut down", some((v) => v.status === "running"), (t) => attempt(each(t, "shutdown")), "None of them can be shut down now"),
      act("Force stop…", some((v) => v.status !== "stopped"), forceStop, "None of them is on, or you may not stop them"),
      btn("Clear", () => { selected.clear(); draw(); }, "plain"));
  }
  let key = "", tabs = "";
  function draw() {
    const words = filter.value.toLowerCase().split(/\s+/).filter(Boolean), total = vms();
    const counts = KINDS.map(([, , test]) => total.filter(test).length);
    if (kind && !counts[KINDS.findIndex(([k]) => k === kind)]) kind = "";
    const now = JSON.stringify([counts, kind]);
    if (now !== tabs) {
      tabs = now;
      const at = [...kinds.children].findIndex((b) => b === document.activeElement), k = at >= 0 && kinds.children[at].dataset.k;
      kinds.replaceChildren(...KINDS.flatMap(([k, text], i) => (counts[i] || !i ? [btn([text, h("span", { class: "num" }, String(counts[i]))], () => { kind = k; draw(); }, "plain", { "aria-pressed": String(kind === k), "data-k": k })] : [])));
      if (at >= 0) kinds.querySelector(`[data-k="${k}"]`)?.focus();
    }
    const test = KINDS.find(([k]) => k === kind)[2];
    const some = total.filter((v) => test(v) && words.every((w) => `${v.id} ${v.settings.name} ${all ? v.home.name : ""} ${reached(v.home) ? statusName(v.status) : "not reachable"} ${networks(v.settings)} ${guestWords(v)}`.toLowerCase().includes(w)));
    for (const key of selected) if (!some.some((v) => v.key === key)) selected.delete(key);
    list.set(some);
    const mine = JSON.stringify(chosen().map((v) => [v.key, v.status, v.home.state, v.home.limit]));
    if (mine !== key) { key = mine; tools(); }
  }
  const bar = h("div", { class: "bar" }, h("h2", {}, "Machines"), kinds, h("span", { class: "grow" }), filter);
  return { el: h("section", { "aria-label": "Machines" }, bar, bulk, list.el), update() { bar.hidden = !vms().length; draw(); } };
}

// ---- What there is to know ----

const LEVEL = { bad: ["failed", "Problem"], warn: ["paused", "Take a look"], note: ["stopped", "Worth doing"] };
const hidden = () => new Set(saved("hidden", "").split("\n").filter(Boolean));

/** Every sign with its action. The ones that are only advice can be put away, in this browser. */
export function signList() {
  const list = h("ul", { class: "signs" });
  let key = "";
  const act = (a) => (!a ? null : a.run ? btn(a.label, a.run) : h("a", { class: "btn", href: a.href }, a.label));
  return { el: list, set(signs) {
    const away = hidden(), shown = signs.filter((s) => s.level !== "note" || !away.has(s.id));
    const now = JSON.stringify(shown.map((s) => [s.id, s.level, s.title, s.detail, s.act?.label]));
    if (now === key) return;
    key = now;
    const at = [...list.querySelectorAll(".btn")].indexOf(document.activeElement);
    list.replaceChildren(...shown.map((s) => h("li", { class: s.level }, h("span", { class: `state ${LEVEL[s.level][0]}` }, h("span", { class: "sr" }, `${LEVEL[s.level][1]}: `)),
      h("div", { class: "grow" }, h("b", {}, s.title), fleet.several() && s.key !== "node" && h("span", { class: "muted" }, ` on ${s.home.name}`), s.detail && h("p", {}, s.detail)),
      h("div", { class: "line" }, s.level === "note" && btn("Not now", () => { save("hidden", [...hidden(), s.id].join("\n")); key = ""; this.set(signs); }, "plain", { "aria-label": `Not now: ${s.title}` }), act(s.act)))));
    if (at >= 0) (list.querySelectorAll(".btn")[at] ?? list.querySelector(".btn"))?.focus();
  } };
}

/** One line, never more than is known. */
export function verdict(signs, known) {
  const bad = signs.filter((s) => s.level === "bad").length, warn = signs.filter((s) => s.level === "warn").length;
  if (bad) return `${plural(bad, "problem")}${warn ? `, and ${plural(warn, "thing")} to look at` : ""}`;
  if (warn) return `${plural(warn, "thing")} to look at`;
  return known ? "No problems found" : "Still looking";
}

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
    el.replaceChildren(one("Processor", `${pct(n.cpu_percent)} of ${plural(n.cores, "core")}`, n.cpu_percent, "#/local"),
      one("Memory", `${bytes(n.memory_total - n.memory_used)} free of ${bytes(n.memory_total)}`, (n.memory_used / n.memory_total) * 100, "#/local"),
      ...(drives.length ? [one("Storage", `${bytes(free)} free of ${bytes(total)}`, ((total - free) / total) * 100, "#/storage")] : []));
  } };
}

/** Nothing yet: what to do, in the place of the machines. */
const firstSteps = () => {
  const admin = makers().length > 0;
  return admin ? h("div", { class: "begin" }, h("h2", {}, "No machines yet"),
    h("p", {}, "To make one you need a name and the installation disc of its system, which can be uploaded on the way."),
    h("div", { class: "line" }, newButton(), h("a", { class: "btn", href: "#/imports" }, "Import from another platform")))
    : h("p", {}, "There are no machines that you can use yet. An administrator can give you access to them.");
};

export function overviewPage() {
  const S = fleet.own(), title = h("h1"), detail = h("p", { class: "muted" }), signs = signList(), space = room();
  const list = machineList(fleet.vms, { all: true, empty: firstSteps });
  const make = h("span", {}, newButton());
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, title, detail), h("div", { class: "tools" }, make)), signs.el, space.el, list.el],
    update() {
      const nodes = fleet.list(), all = nodes.map(signsOf), found = all.flatMap((x) => x ?? []), vms = fleet.vms();
      found.sort((a, b) => ["bad", "warn", "note"].indexOf(a.level) - ["bad", "warn", "note"].indexOf(b.level));
      title.textContent = S.lost ? "Not known now" : verdict(found, all.every(Boolean) && (!everywhere() || S.known));
      const away = nodes.filter((N) => !reached(N)).length;
      detail.textContent = S.lost ? `This is how it was at ${date(S.lost / 1000)}` : [fleet.several() && `${plural(nodes.length, "node")}${away ? `, ${away} not reachable` : ""}`,
        vms.length > 0 && `${vms.filter((v) => !idle(v)).length} of ${plural(vms.length, "machine")} on`].filter(Boolean).join(", ") || S.node.hostname || "";
      make.hidden = !vms.length || !makers().length;
      signs.set(found);
      space.update(S);
      list.update();
    },
  };
}

/** One node: what it uses and what runs on it. */
export function nodePage(N) {
  const title = h("h1"), detail = h("p", { class: "muted" }), signs = signList();
  const use = usagePanel(`${N.base}/node/metrics`, () => { const n = N.node; return { on: true, cpu: n.cpu_percent, coresText: `of ${plural(n.cores, "core")}`, memory: n.memory_used, total: n.memory_total, linux: n.bridge_supported }; });
  const list = machineList(() => N.vms, { all: false, empty: () => h("p", {}, "There are no machines on this node.") });
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, title, detail), h("div", { class: "tools" }, everywhere("administrator") && newButton(N))), signs.el, use.el, list.el],
    update() {
      const n = N.node;
      title.textContent = N.base ? N.name : n.hostname ?? "This node";
      detail.textContent = `${n.os ?? ""}, on for ${duration(n.uptime)}, Oxhive ${n.version}`;
      signs.set(signsOf(N) ?? []);
      // Limited users do not get the load of the node.
      use.el.hidden = !everywhere() || !reached(N);
      if (!use.el.hidden) use.update();
      list.update();
    },
  };
}
