// Menus, tables, charts and the command palette.

import { btn, h, icon, pct, svg } from "./lib.js";

// ---- Menu ----

let openMenu = null;
export function closeMenu() {
  openMenu?.el.remove();
  const from = openMenu?.from;
  openMenu = null;
  from?.focus?.();
}

/** `items`: { label, icon, run, enabled, why, danger, on } or null for a separator. What cannot be done now can
 * still be reached, and its reason is above it, once for all that share it. */
export function showMenu(x, y, items, from) {
  closeMenu();
  const el = h("div", { class: "menu", role: "menu" }, rows(items));
  el.addEventListener("keydown", (e) => {
    const list = [...el.querySelectorAll("button")];
    const at = list.indexOf(document.activeElement);
    const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: -1 }[e.key];
    if (to !== undefined) { e.preventDefault(); list.at(to % list.length)?.focus(); }
    if (e.key === "Escape" || e.key === "Tab") { e.preventDefault(); e.stopPropagation(); closeMenu(); }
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

export function menuButton(items, label = "More actions") {
  const b = btn(icon("more"), () => {
    const r = b.getBoundingClientRect();
    showMenu(r.right - 200, r.bottom + 4, items(), b);
  }, "square", { "aria-label": label, title: label, "aria-haspopup": "menu" });
  return b;
}

// ---- Table ----

/**
 * Rows are kept by id and each cell is redrawn only when its value changes, so focus,
 * selection and scrolling survive the refreshes.
 * Column: { id, label, value(row), cell(row), sig(row), num, hide }
 */
export function table({ columns, id, label, empty, menu, open, selected, onselect, sort, name = id }) {
  const rows = new Map();
  let data = [], by = sort ?? null, up = true;
  const all = selected && h("input", { type: "checkbox", "aria-label": "Select all", onchange: () => {
    selected.clear();
    if (all.checked) data.forEach((r) => selected.add(id(r)));
    paint();
    onselect();
  } });
  const heads = columns.map((c) => h("th", { class: `${c.num ? "num" : ""} ${c.hide ?? ""}`, scope: "col" }, !c.label ? h("span", { class: "sr" }, "Actions") : c.value
    ? h("button", { type: "button", onclick: () => { up = by === c.id ? !up : true; by = c.id; paint(); } }, c.label) : c.label));
  const body = h("tbody");
  const none = h("div", { class: "none" });
  const el = h("div", { class: "scroll" }, h("table", { "aria-label": label },
    h("thead", {}, h("tr", {}, all && h("th", { class: "pick" }, all), heads)), body), none);

  function create(key) {
    const row = { cells: columns.map((c) => ({ td: h("td", { class: `${c.num ? "num" : ""} ${c.hide ?? ""}` }), sig: undefined })) };
    if (selected) row.check = h("input", { type: "checkbox", "aria-label": `Select ${name(data.find((r) => id(r) === key))}`, onchange: () => {
      row.check.checked ? selected.add(key) : selected.delete(key);
      paint();
      onselect();
    } });
    row.tr = h("tr", {}, row.check && h("td", { class: "pick" }, row.check), row.cells.map((c) => c.td));
    if (menu) row.tr.addEventListener("contextmenu", (e) => { e.preventDefault(); showMenu(e.clientX, e.clientY, menu(row.data), row.tr.querySelector("a")); });
    if (open) row.tr.addEventListener("dblclick", (e) => { if (!e.target.closest("a, button, input")) open(row.data); });
    return row;
  }

  function paint() {
    const col = columns.find((c) => c.id === by);
    const list = col ? [...data].sort((a, b) => {
      const [x, y] = [col.value(a), col.value(b)];
      return (typeof x === "number" && typeof y === "number" ? x - y : String(x).localeCompare(String(y), "en", { numeric: true })) * (up ? 1 : -1);
    }) : data;
    const seen = new Set();
    list.forEach((r, i) => {
      const key = id(r);
      seen.add(key);
      let row = rows.get(key);
      if (!row) rows.set(key, row = create(key));
      row.data = r;
      columns.forEach((c, n) => {
        const sig = String(c.sig ? c.sig(r) : c.value(r));
        if (sig === row.cells[n].sig) return;
        row.cells[n].sig = sig;
        row.cells[n].td.replaceChildren(...[c.cell ? c.cell(r) : String(c.value(r))].flat().filter((x) => x || x === 0));
      });
      if (row.check) {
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
      const n = data.filter((r) => selected.has(id(r))).length;
      all.checked = n > 0 && n === data.length;
      all.indeterminate = n > 0 && n < data.length;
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
        none.replaceChildren(...[emptyContent()].flat());
      }
      paint();
    },
  };
}

// ---- Small lines for the tables, 0 to 100 %, newest on the right ----

const SPAN = 120;
const points = (values, w, ht, pad = 0) => values.map((v, i) => [w - (values.length - 1 - i) * (w / (SPAN - 1)), pad + (1 - v / 100) * (ht - 2 * pad)]);
const line = (p) => p.map(([x, y], i) => `${i ? "L" : "M"}${x.toFixed(1)} ${y.toFixed(1)}`).join("");

export function spark(values) {
  const p = points(values.slice(-SPAN), 72, 18, 1);
  return svg("svg", { class: "spark", viewBox: "0 0 72 18", "aria-hidden": "true" }, svg("path", { d: line(p) }));
}

export function meter(percent) {
  const bar = h("i", { class: percent > 90 && "high" });
  bar.style.width = `${Math.min(100, Math.max(0, percent))}%`;
  return h("span", { class: "meter", "aria-hidden": "true" }, bar);
}

// ---- Command palette ----

/** `entries()`: [{ label, hint, icon, run }] */
export function palette(entries) {
  if (document.querySelector("dialog")) return;
  const list = entries();
  let found = [], at = 0;
  const input = h("input", { type: "text", placeholder: "Search machines and actions", "aria-label": "Search machines and actions",
    role: "combobox", "aria-expanded": "true", "aria-controls": "found", autocomplete: "off", spellcheck: "false" });
  const out = h("div", { id: "found", role: "listbox" });
  const dlg = h("dialog", { class: "palette", "aria-label": "Search", onclose: () => dlg.remove() }, h("div", { class: "query" }, icon("search"), input), out);
  const go = (e) => { dlg.close(); e.run(); };
  function mark() {
    [...out.children].forEach((c, i) => c.setAttribute("aria-selected", String(i === at)));
    const on = out.children[at];
    on?.scrollIntoView({ block: "nearest" });
    on?.id ? input.setAttribute("aria-activedescendant", on.id) : input.removeAttribute("aria-activedescendant");
  }
  function search() {
    const words = input.value.toLowerCase().split(/\s+/).filter(Boolean);
    found = list.filter((e) => words.every((w) => `${e.label} ${e.hint ?? ""}`.toLowerCase().includes(w))).slice(0, 40);
    at = 0;
    out.replaceChildren(...(found.length ? found.map((e, i) => h("div", { role: "option", id: `found-${i}`, onclick: () => go(e), onpointermove: () => { if (at !== i) { at = i; mark(); } } },
      icon(e.icon), h("span", { class: "grow" }, e.label), h("span", { class: "muted" }, e.hint ?? "")))
      : [h("p", { class: "muted" }, "Nothing matches")]));
    mark();
  }
  input.addEventListener("input", search);
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (found.length) at = (at + (e.key === "ArrowDown" ? 1 : -1) + found.length) % found.length;
      mark();
    } else if (e.key === "Enter" && found[at]) { e.preventDefault(); go(found[at]); }
  });
  dlg.addEventListener("click", (e) => { if (e.target === dlg) dlg.close(); });
  document.body.append(dlg);
  dlg.showModal();
  search();
  input.focus();
}
