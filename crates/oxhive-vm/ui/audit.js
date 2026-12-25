// Audit: who did what, when, from where and with what result.

import { api, btn, date, h, icon, plural, select, state } from "./lib.js";
import { showMenu, table } from "./widgets.js";

const RESULT = { ok: ["running", "Done"], refused: ["warn", "Refused"], failed: ["failed", "Failed"], running: ["busy", "In progress"], unknown: ["unknown", "Unknown"] };
const KIND = { user: "In the browser", token: "With an API token", node: "From another node", system: "Oxhive, on its own", command: "On the command line", nobody: "Did not prove who they are" };
/** What is only sent to another node ends there. Its log says how. */
const ended = (e) => (e.action === "node.ask" && e.result === "ok" ? state("running", "Sent") : state(...(RESULT[e.result] ?? RESULT.unknown)));
const second = (s) => new Date(s * 1000).toLocaleString("en", { dateStyle: "medium", timeStyle: "medium" });
const show = (v, k = "") => (v === null ? (k.includes("location") ? "data folder" : k.endsWith("vms") ? "everything" : "default") : Array.isArray(v) ? v.map((x) => show(x, k)).join(", ") || "none" : v === true ? "yes" : v === false ? "no" : String(v));
/** "vm.delete" and "deleted machine {vm}" */
const meaning = (text) => { const t = text.replace(/\{[^}]*\}/g, "…").replace(/^./, (c) => c.toUpperCase()); return t.length > 60 ? `${t.slice(0, 58)}…` : t; };

function look(title, ...content) {
  const dlg = h("dialog", { class: "wide", "aria-label": title, onclose: () => dlg.remove() }, h("h2", {}, title), h("div", { class: "fields panel" }, content),
    h("div", { class: "actions" }, btn("Close", () => dlg.close(), "primary")));
  document.body.append(dlg);
  dlg.showModal();
}

function detail(e) {
  const row = (name, v) => v !== undefined && v !== null && v !== "" && h("div", {}, h("dt", {}, name), h("dd", {}, v));
  look(e.text, h("dl", {},
    row("Result", ended(e)), row("Reason", e.reason), row("Started", second(e.at)), row("Ended", e.ended && second(e.ended)),
    row("Who", e.actor?.user ?? e.actor?.claims), row("How", KIND[e.actor?.kind]), row("Token", e.actor?.token), row("Node", e.actor?.node), row("Address", e.from),
    row("Machine", e.vm && `${e.vm.id} ${e.vm.name ?? ""}`), Object.entries(e.fields).map(([k, v]) => row(k.replaceAll(".*", "").replace(/[._]/g, " ").replace(/^./, (c) => c.toUpperCase()), show(v, k))),
    row("Action", e.action), row("Code", e.code), row("Record", e.id)));
}

export function auditPage(S) {
  const title = h("p", { class: "muted" }, "Checking the log"), notes = h("ul", { class: "notes" });
  let items = [], next = null, turn = 0, filled = false, checked = null, failing = null;

  const text = (label, name, props) => h("input", { name, "aria-label": label, placeholder: label, autocomplete: "off", ...props });
  const pick = (label, name, options) => select(label, name, options, "").querySelector("select");
  const action = pick("Action", "action", [["", "Any action"]]), result = pick("Result", "result", [["", "Any result"], ...Object.entries(RESULT).map(([k, [, t]]) => [k, t])]);
  action.setAttribute("aria-label", "Action");
  result.setAttribute("aria-label", "Result");
  const day = (label, name) => h("label", { class: "day" }, h("span", {}, label), h("input", { type: "date", name }));
  const form = h("form", { class: "sieve", role: "search", "aria-label": "Filter the log", onsubmit: (e) => { e.preventDefault(); load(); }, onchange: () => load() },
    text("Search", "q", { type: "search" }), text("User", "user"), text("Machine", "vm"), action, result, day("From", "since"), day("To", "until"),
    h("button", { class: "sr", tabindex: -1 }, "Search"), btn("Clear", () => { form.reset(); load(); }, "plain"));

  function query() {
    const q = new URLSearchParams();
    for (const [k, v] of new FormData(form)) {
      const t = v.trim();
      if (!t) continue;
      // Whole days, in the time of whoever looks.
      if (k === "since") q.set(k, Math.floor(new Date(`${t}T00:00:00`) / 1000));
      else if (k === "until") q.set(k, Math.floor(new Date(`${t}T23:59:59`) / 1000));
      else q.set(k, t);
    }
    return q;
  }

  const list = table({
    label: "Audit log", id: (e) => e.id, open: detail,
    columns: [
      { id: "at", label: "When", hide: "narrow", sig: (e) => e.at, cell: (e) => h("span", { class: "num", title: second(e.at) }, date(e.at)) },
      { id: "text", label: "What", sig: (e) => e.text, cell: (e) => h("div", { class: "alert-text" }, h("button", { type: "button", class: "deed", "aria-haspopup": "dialog", onclick: () => detail(items.find((x) => x.id === e.id) ?? e) }, e.text), h("small", { class: "when" }, date(e.at))) },
      { id: "from", label: "Address", hide: "medium", sig: (e) => e.from, cell: (e) => e.from ?? "" },
      { id: "result", label: "Result", sig: (e) => e.result, cell: ended },
    ],
    empty: () => h("p", {}, "Nothing matches."),
  });
  const more = btn("Show older", () => load(true));
  const older = h("div", { class: "bar" }, more);

  async function load(append = false) {
    const mine = ++turn, q = query();
    if (append && next) q.set("before", next);
    more.disabled = true;
    try {
      const v = await api(`${S.base}/audit?${q}`);
      // Another search was made in the meantime.
      if (mine !== turn) return;
      if (v.actions && !filled) {
        filled = true;
        action.append(...v.actions.map(([id, t]) => [id, meaning(t)]).sort((a, b) => a[1].localeCompare(b[1], "en")).map(([id, t]) => h("option", { value: id }, t)));
      }
      items = append ? [...items, ...v.items] : v.items;
      next = v.next;
      failing = v.failing;
      list.set(items);
      draw();
    } finally { if (mine === turn) { more.disabled = false; older.hidden = next === null; } }
  }

  function draw() {
    const r = checked?.report;
    if (r) title.textContent = `${plural(r.records, "record")}${r.since ? ` since ${date(r.since)}` : ""}. ${checked.sound ? "None was changed or removed" : "The log was changed or damaged"}`;
    const warnings = [
      ...(failing ? [`The log cannot be written: ${failing}. Until it can, nothing can be deleted and no permission changed; the rest works without a record.`,
        "It goes on by itself once there is room or the errors pass. If its drive stopped answering it does not: on the node, stop what uses that drive, unmount it, check it and mount it again. If it is the drive of the system, restart the node."] : []),
      ...(checked && !checked.sound ? r.problems.slice(0, 10).map((p) => `${p}.`) : [])];
    if (notes.dataset.key !== warnings.join("\n")) { notes.dataset.key = warnings.join("\n"); notes.replaceChildren(...warnings.map((w) => h("li", {}, w))); }
  }
  async function check() {
    checked = await api(`${S.base}/audit/verify`);
    draw();
  }

  const head = () => {
    const last = checked?.report.head;
    look("Prove it later",
      h("p", {}, "Whoever controls this node could write the whole log again without leaving a trace in it. Keep this line somewhere else, and one day you can check that everything up to it is still the same."),
      h("pre", {}, last ? `${last.seq}:${last.hash}` : "The log is empty"),
      h("p", { class: "muted" }, "To compare it, on the node:"), h("pre", {}, "oxhive-vm audit verify --head LINE"));
  };
  const save = (format) => { const q = query(); q.set("format", format); h("a", { href: `/api${S.base}/audit/export?${q}`, download: "" }).click(); };
  const out = btn(["Export", icon("down")], () => {
    const r = out.getBoundingClientRect();
    showMenu(r.right - 200, r.bottom + 4, [{ label: "For a spreadsheet (CSV)", icon: "save", run: () => save("csv") }, { label: "For programs (JSON lines)", icon: "save", run: () => save("jsonl") }], out);
  }, "", { "aria-haspopup": "menu" });

  let first = true;
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Audit"), title), h("div", { class: "tools" }, btn("Prove it later", head), out)), notes, form, list.el, older],
    async update() {
      if (!first) return;
      first = false;
      older.hidden = true;
      try {
        await load();
        await check();
      } catch (e) { title.textContent = `The log cannot be read: ${e.message}`; }
    },
  };
}

/** For "My account". */
export function signIns() {
  const told = (e) => (e.result !== "ok" ? e.why && e.why.replace(/^./, (c) => c.toUpperCase()) : e.action === "session.code" ? "Right password, code asked for" : e.action === "session.company_code" ? "Company account, code asked for" : [e.company && "With the company account", e.directory && "With the directory", e.passkey && "With a passkey", e.second_factor && "with a second factor"].filter(Boolean).join(", ").replace(/^./, (c) => c.toUpperCase()));
  const list = table({
    label: "Recent logins", id: (e) => e.id,
    columns: [
      { id: "at", label: "When", sig: (e) => e.at, cell: (e) => h("div", {}, date(e.at), h("small", { class: "when" }, e.from ?? ""), told(e) && h("div", { class: "muted" }, told(e))) },
      { id: "from", label: "Address", hide: "narrow", sig: (e) => e.from, cell: (e) => e.from ?? "" },
      { id: "result", label: "Result", sig: (e) => e.result, cell: (e) => (e.result !== "ok" ? state("failed", "Failed") : e.action !== "session.login" ? state("stopped", "Not yet") : state("running", "Logged in")) },
    ],
    empty: () => h("p", {}, "None is recorded."),
  });
  return { el: list.el, async load() { list.set(await api("/account/sign-ins")); } };
}
