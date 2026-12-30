// Menus, tables, charts and the command palette.

import { btn, h, icon, redraw, save, saved } from "./lib.js";

// ---- Menu ----

let openMenu = null;
export function closeMenu() {
  openMenu?.el.remove();
  const from = openMenu?.from;
  openMenu = null;
  from?.focus?.();
}

/** `items`: { label, icon, run, why, danger, on } or null for a separator. What cannot be done now can still be
 * reached, and `why` is above it, once for all that share it. It is the only thing that switches an action off. */
export function showMenu(x, y, items, from) {
  closeMenu();
  const el = h("div", { class: "menu", role: "menu" }, rows(items));
  let typed = "", since = 0;
  el.addEventListener("keydown", (e) => {
    const list = [...el.querySelectorAll("button")];
    const at = list.indexOf(document.activeElement);
    const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: -1 }[e.key];
    if (to !== undefined) { e.preventDefault(); list.at(to % list.length)?.focus(); }
    if (e.key === "Escape" || e.key === "Tab") { e.preventDefault(); e.stopPropagation(); closeMenu(); }
    // Its first letters lead to it, as in the menus of the system.
    if (e.key.length === 1 && e.key !== " " && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      typed = e.timeStamp - since < 800 ? typed + e.key.toLowerCase() : e.key.toLowerCase();
      since = e.timeStamp;
      const begins = list.filter((b) => b.textContent.trim().toLowerCase().startsWith(typed));
      // The same letter alone goes through all that begin with it.
      (typed.length > 1 ? begins[0] : begins.find((b) => list.indexOf(b) > at) ?? begins[0])?.focus();
    }
  });
  document.body.append(el);
  const r = el.getBoundingClientRect();
  el.style.left = `${Math.max(6, Math.min(x, innerWidth - r.width - 6))}px`;
  el.style.top = `${Math.max(6, Math.min(y, innerHeight - r.height - 6))}px`;
  openMenu = { el, from };
  (el.querySelector("button:not([aria-disabled])") ?? el.querySelector("button"))?.focus();
}
let whys = 0;
function rows(items) {
  let reason = "", id = "";
  return items.map((i) => {
    if (i === null) { reason = ""; return h("hr"); }
    // Whoever has the page open still gets the rest of the menu; the tests and the trials stop here.
    if (i.enabled === false && !i.why) reportError(new Error(`The action "${i.label}" is off and does not say why`));
    const off = i.enabled === false || Boolean(i.why), say = off && i.why && i.why !== reason;
    reason = off ? i.why ?? "" : "";
    if (say) id = `why-${++whys}`;
    return [say && h("p", { class: "why", id }, i.why),
      h("button", { type: "button", role: i.on === undefined ? "menuitem" : "menuitemradio", "aria-checked": i.on === undefined ? null : String(i.on), class: i.danger && "danger", "aria-disabled": off && "true", "aria-describedby": off && i.why ? id : null,
        onclick: () => { if (!off) { closeMenu(); i.run(); } } }, i.on === undefined ? icon(i.icon) : i.on ? icon("check") : h("span", { class: "icon" }), i.label)];
  });
}
addEventListener("pointerdown", (e) => { if (openMenu && !openMenu.el.contains(e.target)) closeMenu(); }, true);
addEventListener("resize", closeMenu);
// It is of the page that was there.
addEventListener("hashchange", closeMenu);

export function menuButton(items, label = "More actions") {
  return btn(icon("more"), ({ currentTarget: b }) => {
    const r = b.getBoundingClientRect();
    showMenu(r.right - 200, r.bottom + 4, items(), b);
  }, "square", { "aria-label": label, title: label, "aria-haspopup": "menu" });
}

// ---- Table ----

/** Rows that fill any window. */
const SCREENFUL = 60;
/**
 * Rows are kept by id and each cell is redrawn only when its value changes, so focus,
 * selection and scrolling survive the refreshes.
 * Column: { id, label, value(row), cell(row), sig(row), num, hide }
 * `apart(row)`: it cannot be selected.
 * `inside(row)` gives the rows that a row gathers, none while it is folded, and nothing for a common one.
 */
export function table({ columns, id, label, empty, menu, open, selected, onselect, apart = () => false, sort, name = id, inside = () => null }) {
  const rows = new Map();
  let data = [], by = sort ?? null, up = true;
  const all = selected && h("input", { type: "checkbox", "aria-label": "Select all", onchange: () => {
    selected.clear();
    if (all.checked) data.forEach((r) => apart(r) || selected.add(id(r)));
    paint();
    onselect();
  } });
  const heads = columns.map((c) => h("th", { class: `${c.num ? "num" : ""} ${c.hide ?? ""}`, scope: "col" }, !c.label ? h("span", { class: "sr" }, "Actions") : c.value
    ? h("button", { type: "button", onclick: () => { up = by === c.id ? !up : true; by = c.id; paint(); } }, c.label) : c.label));
  const body = h("tbody");
  const none = h("div", { class: "none" });
  const el = h("div", { class: "scroll", "data-key": label }, h("table", { "aria-label": label },
    h("thead", {}, h("tr", {}, all && h("th", { class: "pick" }, h("label", {}, all)), heads)), body), none);

  function create(key) {
    const row = { cells: columns.map((c) => ({ td: h("td", { class: `${c.num ? "num" : ""} ${c.hide ?? ""}` }), sig: undefined })) };
    if (selected) row.check = h("input", { type: "checkbox", "aria-label": `Select ${name(data.find((r) => id(r) === key))}`, onchange: () => {
      row.check.checked ? selected.add(key) : selected.delete(key);
      paint();
      onselect();
    } });
    row.tr = h("tr", {}, row.check && h("td", { class: "pick" }, h("label", {}, row.check)), row.cells.map((c) => c.td));
    if (menu) row.tr.addEventListener("contextmenu", (e) => { if (inside(row.data)) return; e.preventDefault(); showMenu(e.clientX, e.clientY, menu(row.data), row.tr.querySelector("a")); });
    if (open) row.tr.addEventListener("dblclick", (e) => { if (!e.target.closest("a, button, input, label")) open(row.data); });
    return row;
  }

  let rest = 0;
  function paint() {
    clearTimeout(rest);
    const col = columns.find((c) => c.id === by);
    const within = new Set(), sorted = (rows) => (col ? [...rows].sort((a, b) => {
      const [x, y] = [col.value(a), col.value(b)];
      return (typeof x === "number" && typeof y === "number" ? x - y : String(x).localeCompare(String(y), "en", { numeric: true })) * (up ? 1 : -1);
    }) : rows);
    const list = sorted(data).flatMap((r) => [r, ...sorted(inside(r) ?? []).map((x) => { within.add(id(x)); return x; })]);
    // The first time, what is seen answers at once, and the rest of a long list is written behind it.
    const some = !rows.size && list.length > 2 * SCREENFUL ? list.slice(0, SCREENFUL) : list;
    if (some !== list) rest = setTimeout(() => { if (el.isConnected) paint(); }, 20);
    const seen = new Set();
    some.forEach((r, i) => {
      const key = id(r);
      seen.add(key);
      let row = rows.get(key);
      if (!row) rows.set(key, row = create(key));
      row.data = r;
      row.tr.classList.toggle("within", within.has(key));
      columns.forEach((c, n) => {
        const sig = String(c.sig ? c.sig(r) : c.value(r));
        if (sig === row.cells[n].sig) return;
        row.cells[n].sig = sig;
        redraw(row.cells[n].td, [c.cell ? c.cell(r) : String(c.value(r))]);
      });
      if (row.check) {
        row.check.disabled = apart(r);
        if (row.check.disabled) selected.delete(key);
        row.check.checked = selected.has(key);
        row.tr.classList.toggle("on", row.check.checked);
      }
      if (body.children[i] !== row.tr) body.insertBefore(row.tr, body.children[i] ?? null);
    });
    for (const [key, row] of rows) if (!seen.has(key)) { row.tr.remove(); rows.delete(key); }
    heads.forEach((th, n) => {
      const on = columns[n].id === by;
      on ? th.setAttribute("aria-sort", up ? "ascending" : "descending") : th.removeAttribute("aria-sort");
    });
    if (all) {
      const can = data.filter((r) => !apart(r)), n = can.filter((r) => selected.has(id(r))).length;
      all.checked = n > 0 && n === can.length;
      all.indeterminate = n > 0 && n < can.length;
    }
    none.hidden = data.length > 0;
    el.classList.toggle("empty", !data.length);
  }
  return {
    el,
    set(list, emptyContent = empty) {
      const first = !none.hasChildNodes();
      data = list;
      if (!list.length && (first || none.dataset.kind !== String(emptyContent))) {
        none.dataset.kind = String(emptyContent);
        redraw(none, [emptyContent()].flat());
      }
      paint();
    },
  };
}

// ---- Meter ----

/** Warns when what it measures is almost full. With `going` it is work that advances, whose end is good. */
export function meter(percent, going) {
  const bar = h("i", { class: !going && percent > 90 && "high" });
  bar.style.width = `${Math.min(100, Math.max(0, percent))}%`;
  return h("span", { class: "meter", "aria-hidden": "true" }, bar);
}

// ---- Command palette ----

const KINDS = ["Machines", "Actions", "Pages", "With loss"];
/** How well something answers to what was typed; 0 if it does not. Its name counts more than what else is known of it. */
function answers(e, words) {
  const label = e.label.toLowerCase(), all = `${label} ${e.hint} ${e.find ?? ""}`.toLowerCase();
  let n = 0;
  for (const w of words) {
    if (!all.includes(w)) return 0;
    n += label === w ? 6 : label.startsWith(w) ? 4 : ` ${label.replace(/[^\p{L}\p{N}]+/gu, " ")}`.includes(` ${w}`) ? 3 : label.includes(w) ? 2 : 1;
  }
  return n / words.length;
}

/** `entries()`: [{ kind, label, hint, find, keys, icon, run, id }], and `of` if it is about one machine. What loses
 * something goes apart, at the end, and is never what Enter does without having chosen it. */
export function palette(entries) {
  if (document.querySelector("dialog")) return;
  const list = entries(), name = (e) => e.id ?? `${e.label}/${e.hint}`;
  let recent = [], found = [], at = 0;
  try { recent = JSON.parse(saved("recent", "[]")); } catch { /* written by something else */ }
  const input = h("input", { type: "text", placeholder: "Search machines, pages and actions", "aria-label": "Search machines, pages and actions",
    role: "combobox", "aria-expanded": "true", "aria-controls": "found", autocomplete: "off", spellcheck: "false" });
  const out = h("div", { id: "found", role: "listbox", "aria-label": "Found" });
  const dlg = h("dialog", { class: "palette", "aria-label": "Search", onclose: () => dlg.remove() }, h("div", { class: "query" }, icon("search"), input), out);
  const go = (e) => { save("recent", JSON.stringify([name(e), ...recent.filter((r) => r !== name(e))].slice(0, 8))); dlg.close(); e.run(); };
  const options = () => [...out.querySelectorAll("[role=option]")];
  function mark() {
    options().forEach((c, i) => c.setAttribute("aria-selected", String(i === at)));
    const on = options()[at];
    on?.scrollIntoView({ block: "nearest" });
    on ? input.setAttribute("aria-activedescendant", on.id) : input.removeAttribute("aria-activedescendant");
  }
  function search() {
    const words = input.value.toLowerCase().split(/\s+/).filter(Boolean), groups = [];
    // Used before counts a little, so that it goes first among equals.
    const used = (e) => { const i = recent.indexOf(name(e)); return i < 0 ? 0 : 0.9 - i / 10; };
    if (words.length) {
      const good = list.map((e) => ({ e, n: answers(e, words) })).filter((x) => x.n).map((x) => ({ ...x, n: x.n + used(x.e) }));
      for (const kind of KINDS) {
        const mine = good.filter((x) => x.e.kind === kind).sort((a, b) => b.n - a.n).slice(0, 12);
        if (mine.length) groups.push({ kind, best: kind === "With loss" ? -1 : mine[0].n, rows: mine.map((x) => x.e) });
      }
      groups.sort((a, b) => b.best - a.best);
    } else {
      const last = recent.map((r) => list.find((e) => name(e) === r)).filter((e) => e && e.kind !== "With loss").slice(0, 5), rest = (kind, n) => list.filter((e) => e.kind === kind && !e.of && !last.includes(e)).slice(0, n);
      for (const [kind, rows] of [["Used last", last], ["Actions", rest("Actions", 8)], ["Pages", rest("Pages", 40)], ["Machines", rest("Machines", 20)]]) if (rows.length) groups.push({ kind, rows });
    }
    found = groups.flatMap((g) => g.rows);
    at = groups[0]?.kind === "With loss" ? -1 : 0;
    let i = 0;
    out.replaceChildren(...(found.length ? groups.map((g) => h("div", { role: "group", "aria-label": g.kind }, h("p", { "aria-hidden": "true" }, g.kind), g.rows.map((e) => {
      const mine = i++;
      return h("div", { role: "option", id: `found-${mine}`, class: g.kind === "With loss" && "danger", onclick: () => go(e), onpointermove: () => { if (at !== mine) { at = mine; mark(); } } },
        e.mark?.() ?? icon(e.icon), h("span", { class: "grow" }, e.label), e.hint && h("span", { class: "muted" }, e.hint), e.keys && h("kbd", {}, e.keys));
    }))) : [h("p", { class: "muted", role: "status" }, "Nothing matches. Machines are found by their name, number, state or tags")]));
    out.scrollTop = 0;
    mark();
  }
  input.addEventListener("input", search);
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (found.length) at = at < 0 ? (e.key === "ArrowDown" ? 0 : found.length - 1) : (at + (e.key === "ArrowDown" ? 1 : -1) + found.length) % found.length;
      mark();
    } else if (e.key === "Enter") { e.preventDefault(); if (found[at]) go(found[at]); }
  });
  dlg.addEventListener("click", (e) => { if (e.target === dlg) dlg.close(); });
  document.body.append(dlg);
  dlg.showModal();
  search();
  input.focus();
}
