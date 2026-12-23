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

/** `items`: { label, icon, run, enabled, danger } or null for a separator. */
export function showMenu(x, y, items, from) {
  closeMenu();
  const el = h("div", { class: "menu", role: "menu" }, items.map((i) => i === null ? h("hr")
    : h("button", { type: "button", role: "menuitem", class: i.danger && "danger", disabled: i.enabled === false,
      onclick: () => { closeMenu(); i.run(); } }, icon(i.icon), i.label)));
  el.addEventListener("keydown", (e) => {
    const list = [...el.querySelectorAll("button:enabled")];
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
  el.querySelector("button:enabled")?.focus();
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
export function table({ columns, id, label, empty, menu, open, selected, onselect, sort }) {
  const rows = new Map();
  let data = [], by = sort ?? null, up = true;
  const all = selected && h("input", { type: "checkbox", "aria-label": "Select all", onchange: () => {
    selected.clear();
    if (all.checked) data.forEach((r) => selected.add(id(r)));
    paint();
    onselect();
  } });
  const heads = columns.map((c) => h("th", { class: `${c.num ? "num" : ""} ${c.hide ?? ""}`, scope: "col" }, c.value && c.label
    ? h("button", { type: "button", onclick: () => { up = by === c.id ? !up : true; by = c.id; paint(); } }, c.label) : c.label));
  const body = h("tbody");
  const none = h("div", { class: "none" });
  const el = h("div", { class: "scroll" }, h("table", { "aria-label": label },
    h("thead", {}, h("tr", {}, all && h("th", { class: "pick" }, all), heads)), body), none);

  function create(key) {
    const row = { cells: columns.map((c) => ({ td: h("td", { class: `${c.num ? "num" : ""} ${c.hide ?? ""}` }), sig: undefined })) };
    if (selected) row.check = h("input", { type: "checkbox", "aria-label": `Select ${key}`, onchange: () => {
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

// ---- Charts: one series each, 0 to 100 %, newest on the right ----

const SPAN = 120;
const points = (values, w, ht, pad = 0) => values.map((v, i) => [w - (values.length - 1 - i) * (w / (SPAN - 1)), pad + (1 - v / 100) * (ht - 2 * pad)]);
const line = (p) => p.map(([x, y], i) => `${i ? "L" : "M"}${x.toFixed(1)} ${y.toFixed(1)}`).join("");

export function spark(values) {
  const p = points(values.slice(-SPAN), 72, 18, 1);
  return svg("svg", { class: "spark", viewBox: "0 0 72 18", "aria-hidden": "true" }, svg("path", { d: line(p) }));
}

export function chart(title) {
  const W = 480, H = 100;
  const area = svg("path", { class: "area" }), stroke = svg("path", { class: "stroke" });
  const grid = [0, 50, 100].map((y) => svg("path", { class: "grid", d: `M0 ${y}H${W}` }));
  const value = h("b", {}, "–"), note = h("span", { class: "muted" });
  const cross = h("i", { class: "cross", hidden: true }), tip = h("div", { class: "tip", hidden: true });
  const start = h("span");
  const plot = h("div", { class: "plot", tabindex: 0, role: "img" },
    svg("svg", { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none", "aria-hidden": "true" }, ...grid, area, stroke), cross, tip);
  let values = [], every = 5, at = null;

  function show(i) {
    at = i;
    cross.hidden = tip.hidden = i === null || !values.length;
    if (cross.hidden) return;
    const back = Math.max(0, Math.min(values.length - 1, i));
    at = back;
    const x = 100 - (back * 100) / (SPAN - 1);
    const s = back * every;
    cross.style.left = `${x}%`;
    tip.style.left = `${Math.max(12, Math.min(88, x))}%`;
    tip.replaceChildren(h("b", {}, `${values.at(-1 - back).toFixed(1)}%`), s ? ` ${s >= 60 ? `${Math.floor(s / 60)}m ` : ""}${s % 60}s ago` : " now");
  }
  plot.addEventListener("pointermove", (e) => {
    const r = plot.getBoundingClientRect();
    show(Math.round((1 - (e.clientX - r.left) / r.width) * (SPAN - 1)));
  });
  plot.addEventListener("pointerleave", () => show(null));
  plot.addEventListener("focus", () => { if (plot.matches(":focus-visible")) show(0); });
  plot.addEventListener("blur", () => show(null));
  plot.addEventListener("keydown", (e) => {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    show((at ?? 0) + (e.key === "ArrowLeft" ? 1 : -1));
  });
  return {
    el: h("figure", { class: "chart" }, h("figcaption", {}, h("span", {}, title), value, note), h("div", { class: "frame" }, plot,
      h("div", { class: "axis", "aria-hidden": "true" }, h("span", {}, "100%"), h("span", {}, "50"), h("span", {}, "0"))),
    h("div", { class: "times", "aria-hidden": "true" }, start, h("span", {}, "now"))),
    set(list, interval, current, detail) {
      [values, every] = [list, interval];
      start.textContent = `${Math.round((SPAN * interval) / 60)} min ago`;
      value.textContent = current === null ? "–" : pct(current);
      note.textContent = detail;
      const p = points(values, W, H);
      stroke.setAttribute("d", p.length > 1 ? line(p) : "");
      area.setAttribute("d", p.length > 1 ? `${line(p)}L${W} ${H}L${p[0][0].toFixed(1)} ${H}Z` : "");
      const peak = values.length ? `, highest ${pct(Math.max(...values))}` : "";
      plot.setAttribute("aria-label", `${title}: ${value.textContent} now${peak}. Use the left and right arrows to read earlier values.`);
      if (at !== null) show(at);
    },
  };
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
