// The menu, always the same, and below it the machines: grouped, folded and filtered as each one likes.

import { h, icon, plural, redraw, save, saved, statusClass, statusName } from "./lib.js";
import { menuButton, showMenu } from "./widgets.js";
import { containerActions, containerRows } from "./containers.js";
import { limitTo } from "./users.js";
import { fleet, reached } from "./nodes.js";
import { entries, family, pageAt } from "./pages.js";
import { markOf, signsOf } from "./signs.js";
import { insideOf, markName, osMark } from "./marks.js";
import { KINDS, fullName, kindOf, vmMenu } from "./machines.js";

/** The address of a page for the node that is being looked at, if it is about one. */
export const pathFor = (p, N) => `${p.fleet || !N ? "#" : N.link}${p.path}`;

const GROUPS = { node: "Node", tag: "Tag", state: "State", none: "Nothing" };
const on = (v) => v.status !== "stopped" && reached(v.home);

/** How many things are being done, which is nothing bad. */
function going() {
  const n = fleet.tasks().filter((t) => t.state === "running").length;
  return n ? { count: n, text: `${n} going on`, now: true } : null;
}

/** `where()` gives { N, path }: the node and the page that are being shown. */
export function nav(where) {
  // ---- Pages ----
  const menu = h("nav", { "aria-label": "Pages" });
  let shown = "";
  function drawPages() {
    const { N, path } = where(), all = fleet.list().map((x) => [x, signsOf(x) ?? []]);
    const root = pageAt(path)?.under ?? path, every = all.flatMap(([, s]) => s), here = (all.find(([x]) => x === N) ?? [N, signsOf(N) ?? []])[1];
    const list = entries().map((p) => {
      const kin = family(p), mine = p.fleet ? every : here;
      // An entry is there if any of its tabs is.
      const may = kin.filter((x) => limitTo(N.limit, () => x.needs(x.fleet ? fleet.own() : N))), last = saved(`tab ${p.path}`), first = may.find((x) => x.path === last) ?? may[0];
      const mark = p.path === "/" ? null : p.path === "/tasks" ? going() : markOf(mine, kin.map((x) => x.path));
      const off = p.path === "/alerts" && N.alerts?.state === "absent" && first;
      return first && { p, href: pathFor(first, N), mark, off, on: root === p.path };
    }).filter(Boolean);
    const now = JSON.stringify(list.map((x) => [x.href, x.mark, x.off, x.on]));
    if (now === shown) return;
    shown = now;
    const at = menu.contains(document.activeElement) ? document.activeElement.dataset.path : null;
    const groups = [0, 1, 2, 3].map((g) => list.filter((x) => x.p.group === g)).filter((g) => g.length);
    redraw(menu, groups.map((g) => h("ul", {}, g.map(({ p, href, mark, off, on }) => h("li", { "data-key": p.path }, h("a", { href, "data-path": p.path, "aria-current": on && "page", title: mark?.text ?? null }, icon(p.icon), h("span", { class: "grow" }, p.label),
      mark && h("span", { class: `count ${mark.now ? "now" : mark.bad ? "bad" : "warn"}` }, h("span", { "aria-hidden": "true" }, String(mark.count)), h("span", { class: "sr" }, `, ${mark.text}`)),
      off && h("small", {}, "Off")))))));
    if (at) menu.querySelector(`[data-path="${at}"]`)?.focus();
  }

  // ---- Machines ----
  const filter = h("input", { type: "search", placeholder: "Find a machine", "aria-label": "Find a machine", oninput: () => draw(true) });
  const tree = h("ul", { class: "tree" }), closed = new Set(saved("closed", "").split("/").filter(Boolean));
  /** Containers go among them: whoever looks for something does not have to know which one it is. */
  const everything = () => [...fleet.vms(), ...fleet.list().flatMap(containerRows)];
  const several = () => fleet.several(), tagged = () => fleet.vms().some((v) => v.settings.tags?.length);
  const by = () => { const g = saved("group"); return (g === "node" && !several()) || (g === "tag" && !tagged()) || !GROUPS[g] ? (several() ? "node" : "none") : g; };
  const order = () => (saved("order") === "state" ? "state" : "name");
  const pick = (key, v) => { save(key, v); draw(true); };
  const how = menuButton(() => [
    ...Object.entries(GROUPS).filter(([k]) => k !== "tag" || tagged()).map(([k, text]) => ({ label: k === "none" ? "Do not group" : `Group by ${text.toLowerCase()}`, on: by() === k, run: () => pick("group", k),
      why: k === "node" && !several() ? "There is only one node" : null })),
    null, { label: "Sort by name", on: order() === "name", run: () => pick("order", "name") }, { label: "Those that are on first", on: order() === "state", run: () => pick("order", "state") }], "How the machines are listed");
  // The overview is already the list of machines, so there it is folded until somebody unfolds it.
  const memory = () => (where().path === "/" ? "machines-home" : "machines"), folded = () => saved(memory(), where().path === "/" ? "shut" : "open") === "shut";
  const count = h("small", { class: "num" }), total = h("button", { type: "button", class: "title", onclick: () => { save(memory(), folded() ? "open" : "shut"); draw(true); } }, icon("down"), h("span", { class: "grow" }, "Machines"), count);
  const find = h("div", { class: "find" }, filter, how), section = h("section", { class: "machines", "aria-label": "Machines" }, total, find, tree);

  const label = (v) => (reached(v.home) ? statusName(v.status) : "Not reachable");
  const item = (v) => h("li", { "data-key": v.key }, h("a", { href: v.href, title: [fullName(v), !v.kind && markName(insideOf(v)), label(v)].filter(Boolean).join(", "),
    oncontextmenu: (e) => { e.preventDefault(); showMenu(e.clientX, e.clientY, v.kind ? containerActions(v) : vmMenu(v.home.vms.find((x) => x.id === v.id) ?? v), e.currentTarget); } },
  h("span", { class: `vm ${!reached(v.home) ? "unknown" : v.problem ? "failed" : statusClass(v.status)}` }, v.kind ? icon("box") : osMark(v)), h("span", { class: "grow" }, v.settings.name), h("span", { class: "sr" }, `${v.kind ? ", container" : ""}, ${label(v)}`)));

  /** [key, name, machines, link, note] */
  function grouped(vms) {
    if (by() === "node") return fleet.list().map((N) => [`node:${N.name}`, N.name ?? "This node", vms.filter((v) => v.home === N), N.home, reached(N) ? "" : N.state === "waiting" ? "Connecting" : "Not reachable"]);
    if (by() === "state") return KINDS.map(([k, text]) => [`state:${k}`, text, vms.filter((v) => kindOf(v) === k)]).filter(([, , l]) => l.length);
    const tags = [...new Set(vms.flatMap((v) => v.settings.tags ?? []))].sort((a, b) => a.localeCompare(b, "en", { numeric: true })), bare = vms.filter((v) => !v.settings.tags?.length);
    return [...tags.map((t) => [`tag:${t}`, t, vms.filter((v) => v.settings.tags?.includes(t))]), ...(bare.length ? [["tag:", "Without tags", bare]] : [])];
  }
  let last = "", written = "", current = null;
  /** Which one is open. To see it, the page has to be laid out: it waits until all that changes with it is there. */
  function point(hash, force) {
    current?.removeAttribute("aria-current");
    current = [...tree.querySelectorAll("a")].find((a) => a.getAttribute("href") === hash) ?? null;
    current?.setAttribute("aria-current", "page");
    if (current && !force) requestAnimationFrame(() => current?.scrollIntoView({ block: "nearest" }));
  }
  function draw(force) {
    drawPages();
    const words = filter.value.trim().toLowerCase().split(/\s+/).filter(Boolean), all = everything(), shut = folded(), { hash } = location;
    const content = JSON.stringify([several(), fleet.list().map((N) => [N.name, N.state]), all.map((v) => [v.key, v.settings.name, v.settings.tags, kindOf(v), v.status, !v.kind && insideOf(v)])]);
    const key = `${shut} ${hash} ${content}`;
    if (key === last && !force) return;
    last = key;
    section.hidden = !all.length && !several();
    find.hidden = tree.hidden = shut;
    total.setAttribute("aria-expanded", String(!shut));
    count.textContent = String(all.length);
    if (shut) return;
    // Another page and the same machines.
    if (content === written && !force) return point(hash);
    written = content;
    const rank = (v) => (order() === "state" ? KINDS.findIndex(([k]) => k === kindOf(v)) : 0);
    const vms = all.filter((v) => words.every((w) => `${v.settings.name} ${v.id} ${(v.settings.tags ?? []).join(" ")}`.toLowerCase().includes(w)))
      .sort((a, b) => rank(a) - rank(b) || a.settings.name.localeCompare(b.settings.name, "en", { numeric: true }));
    const at = tree.contains(document.activeElement) ? document.activeElement : null, focused = at?.getAttribute("href"), fold = at?.dataset.fold;
    const nothing = (text) => h("li", { class: "muted" }, text);
    if (by() === "none") redraw(tree, vms.length ? vms.map(item) : [nothing("No match")]);
    else {
      const groups = grouped(vms).filter(([, , l]) => l.length || !words.length);
      redraw(tree, groups.length ? groups.map(([id, name, list, href, note]) => {
        const shut = !words.length && closed.has(id), bad = list.filter((v) => kindOf(v) === "trouble").length;
        const toggle = h("button", { type: "button", class: "fold", "aria-expanded": String(!shut), "aria-label": `Machines of ${name}`, "data-fold": id, onclick: () => {
          closed.has(id) ? closed.delete(id) : closed.add(id);
          save("closed", [...closed].join("/"));
          draw(true);
        } }, icon("down"));
        const count = h("small", { class: "num", title: `${list.filter(on).length} of ${list.length} on` }, note || `${list.filter(on).length}/${list.length}`, !note && h("span", { class: "sr" }, " on"));
        return h("li", { class: note ? "group away" : "group", "data-key": id }, h("div", {}, toggle, href ? h("a", { href }, h("span", { class: "grow" }, name), count) : h("span", { class: "name", onclick: () => toggle.click() }, h("span", { class: "grow" }, name), count),
          bad > 0 && h("span", { class: "count bad", title: plural(bad, "machine with problems", "machines with problems") }, String(bad))),
        h("ul", { hidden: shut }, list.length ? list.map(item) : nothing("No machines")));
      }) : [nothing("No match")]);
    }
    point(hash, force);
    if (focused) tree.querySelector(`a[href="${CSS.escape(focused)}"]`)?.focus();
    else if (fold !== undefined) tree.querySelector(`[data-fold="${CSS.escape(fold)}"]`)?.focus();
  }
  const el = h("aside", { class: "side", id: "side" }, menu, section);
  return { el, update: () => draw(false), filter };
}

/** The tabs of the page that is shown, and the node it is about when there are several. */
export function subnav(p, N) {
  const kin = family(p).filter((x) => limitTo(N.limit, () => x.needs(x.fleet ? fleet.own() : N)));
  if (kin.length < 2 || p.hidden) return null;
  return h("nav", { class: "subnav", "aria-label": pageAt(p.under ?? p.path).label }, kin.map((x) => h("a", { href: pathFor(x, N), "aria-current": x === p && "page" }, x.tab ?? x.label)));
}
