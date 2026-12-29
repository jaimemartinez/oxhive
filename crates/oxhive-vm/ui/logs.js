// Logs: what every part of Oxhive said on a node, together and in order, and a report to send to who helps.

import { api, btn, bytes, h, head, icon, openDialog, plural, redraw } from "./lib.js";
import { apart, bothHours } from "./hours.js";
import { copyText } from "./steps.js";
import { nameOf } from "./machines.js";

const NAMES = { activity: "Activity", advice: "Capacity", vm: "Machine manager", watch: "Alerts", cluster: "Cluster", ha: "Availability", far: "Backups of other servers", oxhive: "Supervisor", "oxhive-machines": "Machine shutdown", "oxhive-box": "Containers", "oxhive-front": "Services of several machines", "oxhive-keeper": "How the node is set up", "oxhive-mirror": "Mirror of the system", "oxhive-net": "Networks", "oxhive-node": "Reader of the node", "oxhive-devices": "Devices for machines", "oxhive-shares": "Network drives", "oxhive-store": "Replicated disks", "oxhive-trace": "Traffic", "oxhive-update": "Updates", "oxhive-volumes": "Volumes", "oxhive-folders": "Folders of the node" };
const day = (ms) => new Date(ms).toLocaleDateString("en", { weekday: "short", year: "numeric", month: "short", day: "numeric" });
const time = (ms) => new Date(ms).toLocaleTimeString("en", { hour12: false });

export function logsPage(N, first = "") {
  const notes = h("ul", { class: "notes" }), out = h("div", { class: "log", role: "log", "aria-label": "Messages", tabindex: 0 }), more = btn("Show older", () => load("older")), older = h("div", { class: "bar" }, more);
  const machine = (id) => nameOf(id, N) ?? `Machine ${id}`;
  const called = (s) => (s.startsWith("machine-") ? machine(Number(s.slice(8))) : NAMES[s] ?? s);
  const choice = (name, label, options, value) => { const s = h("select", { name, "aria-label": label }, options.map(([v, t]) => h("option", { value: v }, t))); s.value = value; return s; };
  const about = /^machine-(\d+)$/.exec(first)?.[1] ?? "";
  const source = choice("source", "From", [["", "Everything"], ...(first && !about ? [[first, called(first)]] : [])], about ? "" : first);
  const vm = choice("vm", "Machine", [["", "Any machine"], ...N.vms.map((v) => [String(v.id), v.settings.name])], about);
  /** The containers come later than the machines. */
  function join() {
    const boxes = N.containers?.state === "ok" ? N.containers.data.filter((c) => ![...vm.options].some((o) => o.value === String(c.id))) : [];
    if (!boxes.length) return;
    vm.append(...boxes.map((c) => h("option", { value: c.id }, c.settings.name)));
    vm.options[0].textContent = "Any machine or container";
    vm.setAttribute("aria-label", "Machine or container");
  }
  const problems = h("input", { type: "checkbox", name: "problems" });
  const form = h("form", { class: "sieve", role: "search", "aria-label": "Search the logs", onsubmit: (e) => { e.preventDefault(); load(); }, onchange: () => load() },
    h("input", { type: "search", name: "q", placeholder: "Search", "aria-label": "Search", autocomplete: "off" }), source, vm, h("label", { class: "check" }, problems, h("span", {}, "Only problems")), h("button", { class: "sr", tabindex: -1 }, "Search"));
  let lines = [], next = null, turn = 0, at = 0, reading = false, wrong = "", filled = false;

  function draw() {
    const rows = [];
    let shown = "";
    for (const l of lines) {
      const d = day(l.at);
      if (d !== shown) { shown = d; rows.push(h("h2", { "data-key": d }, d)); }
      rows.push(h("p", { "data-key": `${l.at} ${l.source}`, class: l.level === "error" ? "bad" : l.level === "warning" ? "warn" : "" }, h("time", { datetime: new Date(l.at).toISOString() }, time(l.at)), h("span", { class: "from" }, called(l.source)),
        l.level !== "info" && h("span", { class: "sr" }, l.level === "error" ? "Error: " : "Warning: "), h("span", { class: "said-text" }, l.text)));
    }
    redraw(out, rows.length ? rows : [h("p", { class: "muted" }, wrong ? "Nothing could be read." : "Nothing matches.")]);
    older.hidden = next === null;
  }

  async function load(how = "") {
    if (how === "again" && (reading || document.hidden)) return;
    const mine = ++turn, q = new URLSearchParams();
    reading = true;
    for (const [k, v] of new FormData(form)) if (k !== "problems" && v.trim()) q.set(k, v.trim());
    if (problems.checked) q.set("problems", "true");
    if (how === "older" && next !== null) q.set("before", next);
    // Only what is new. The last lines may still change their time a little.
    const from = how === "again" && lines.length ? lines[0].at - 20000 : null;
    if (from !== null) { q.set("after", from); q.set("limit", 1000); }
    more.disabled = true;
    try {
      const v = await api(`${N.base}/logs?${q}`, { signal: AbortSignal.timeout(70000) });
      if (mine !== turn) return;
      const got = Array.isArray(v.lines) ? v.lines.filter((l) => Number.isFinite(l?.at)).map((l) => ({ ...l, source: String(l.source), text: String(l.text) })) : [];
      if (!filled) {
        filled = true;
        const value = source.value, all = [...new Set([...(v.sources ?? []).map(String), ...N.vms.map((x) => `machine-${x.id}`)])].filter((s) => s !== first || about);
        source.append(...all.map((s) => [s, s.startsWith("machine-") ? `QEMU of ${called(s)}` : called(s)]).map(([s, t]) => h("option", { value: s }, t)));
        source.value = value;
      }
      const before = JSON.stringify(lines), added = from !== null && !v.next, touched = new Set(got.map((l) => l.source));
      // Of a file without times, all of it comes again when it grows.
      if (added) lines = [...got, ...lines.filter((l) => l.at < from && (l.dated || !touched.has(l.source)))];
      // There was more than fits in one answer: it begins again from the newest.
      else { lines = how === "older" ? [...lines, ...got] : got; next = v.next ?? null; }
      const same = how === "again" && JSON.stringify(lines) === before;
      wrong = "";
      const text = (v.missing ?? []).map((m) => `${NAMES[m.source] ?? m.source} could not be read, so something may be missing here: ${m.why}.`);
      if (typeof v.zone === "string" && apart(v.zone)) text.push(`These hours are of your computer. An hour written inside a message is usually of the node (${v.zone}), where it is now ${bothHours(Date.now() / 1000, v.zone, "there")}.`);
      redraw(notes, text.map((t) => h("li", {}, t)));
      if (!same) draw();
    } catch (e) {
      if (mine !== turn) return;
      wrong = e.message;
      notes.replaceChildren(h("li", { class: "bad" }, `The logs could not be read: ${wrong}`));
      if (!lines.length) draw();
    } finally { if (mine === turn) { [reading, at] = [false, Date.now()]; more.disabled = false; } }
  }

  async function report(e) {
    const b = e.currentTarget;
    b.disabled = true;
    try {
      const v = await api(`${N.base}/logs/report`, { signal: AbortSignal.timeout(100000) });
      const text = String(v.text), name = /^[\w.-]+$/.test(v.name) ? v.name : "oxhive-report.txt", hidden = Object.entries(v.hidden ?? {}).map(([k, n]) => plural(n, k === "address" ? "address" : k, k === "address" ? "addresses" : undefined));
      const copy = btn("Copy", async () => { copy.textContent = await copyText(text, copy.parentElement) ? "Copied" : "Select it and copy it"; });
      openDialog("Report for whoever helps you", [
        h("p", {}, `The state of the node and its logs, in one text of ${bytes(text.length)}. What looks like a password or a key was taken out.${hidden.length ? ` Replaced by made-up names: ${hidden.join(", ")}.` : ""}`),
        h("p", { class: "muted" }, "Oxhive sends it to nobody. Read it before you do: a program can write anything in its log."),
        h("pre", { class: "report", tabindex: 0 }, text), h("div", { class: "line" }, copy),
      ], "Save", () => {
        const a = h("a", { href: URL.createObjectURL(new Blob([text], { type: "text/plain" })), download: name });
        a.click();
        setTimeout(() => URL.revokeObjectURL(a.href), 10000);
      }, { wide: true });
    } catch (err) { notes.replaceChildren(h("li", { class: "bad" }, `The report could not be made: ${err.message}`)); } finally { b.disabled = false; }
  }

  return {
    el: [head("Logs", h("p", { class: "muted" }, "What the services, the machines and whoever used them left written on this node"), btn([icon("save"), "Report…"], report)), form, notes, out, older],
    async update() {
      join();
      if (!at) { out.replaceChildren(h("p", { class: "muted" }, "Reading")); older.hidden = true; }
      if (!at || Date.now() - at > 10000) load(at ? "again" : "").catch(console.error);
    },
  };
}
