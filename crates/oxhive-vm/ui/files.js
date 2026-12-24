// The files inside a backup: looking, and downloading files or folders without restoring it.

import { api, btn, bytes, date, h, icon, plural } from "./lib.js";
import { table } from "./widgets.js";

const KIND = { file: "File", folder: "Folder", link: "Link", other: "Special" };
const ICON = { file: "log", folder: "open", link: "open", other: "module" };

export function filesPage(S, id) {
  const title = h("h1", {}, "Files of a backup"), detail = h("p", { class: "muted" }), notes = h("ul", { class: "notes" });
  const volumes = h("div", { class: "inside", role: "tablist", "aria-label": "File systems" }), path = h("nav", { class: "path", "aria-label": "Folder" });
  const find = h("input", { type: "search", placeholder: "Find in this folder", "aria-label": "Find in this folder", oninput: () => { clearTimeout(timer); timer = setTimeout(() => show(), 250); } });
  const chosen = h("div", { class: "bulk", hidden: true }), area = h("div"), status = h("p", { class: "muted", role: "status" });
  const selected = new Set();
  let timer, started = false, turn = 0, list = [], at = null, items = [];
  /** The folders from the first one: { name, node }. */
  let trail = [];
  const backup = () => S.backups.items.find((b) => b.id === id);
  const url = () => `${S.base}/backups/${encodeURIComponent(id)}/files`;
  const query = (o) => new URLSearchParams(Object.entries(o).filter(([, v]) => v !== undefined && v !== null && v !== "")).toString();
  const machine = () => backup()?.name ?? "backup";
  const here = () => trail.at(-1)?.node;
  const save = (href, label, kind = "plain") => h("a", { class: `btn ${kind}`, href: `/api${href}`, download: "" }, label);
  const fileUrl = (i) => (i.kind === "folder" ? `${url()}/${at}/zip?${query({ node: i.node, name: `${i.name}.zip` })}` : `${url()}/${at}/${i.node}?${query({ name: i.name })}`);
  const key = (i) => `${i.node} ${i.name}`;

  const files = table({
    label: "Files", id: key, selected, onselect: pick, open: (i) => i.kind === "folder" && enter(i),
    columns: [
      { id: "name", label: "Name", value: (i) => `${i.kind === "folder" ? 0 : 1} ${i.name}`, cell: (i) => h("span", { class: "file" }, icon(ICON[i.kind]),
        h("span", {}, i.kind === "folder" ? h("button", { type: "button", class: "name", onclick: () => enter(i) }, i.name) : i.name,
          i.target && h("small", {}, `leads to ${i.target}`), i.refused && h("small", {}, `Cannot be read: ${i.refused}`))) },
      { id: "kind", label: "Kind", hide: "medium", value: (i) => KIND[i.kind] },
      { id: "size", label: "Size", num: true, value: (i) => (i.kind === "file" ? i.size : -1), cell: (i) => (i.kind === "file" ? bytes(i.size) : "") },
      { id: "modified", label: "Changed", num: true, hide: "narrow", value: (i) => i.modified, cell: (i) => (i.modified > 0 ? date(i.modified) : "") },
      { id: "get", label: "", value: () => 0, cell: (i) => ((i.kind === "file" || i.kind === "folder") && !i.refused ? save(fileUrl(i), i.kind === "folder" ? "Download as zip" : "Download") : "") },
    ],
    empty: () => h("p", {}, find.value ? "Nothing in this folder has that in its name." : "This folder is empty."),
  });

  function pick() {
    const some = items.filter((i) => selected.has(key(i)));
    chosen.hidden = !some.length;
    if (!some.length) return;
    // An address can only be so long.
    const many = some.length > 300;
    chosen.replaceChildren(h("span", {}, plural(some.length, "selected", "selected")),
      many ? h("span", { class: "muted" }, "Too many to choose one by one: download the whole folder")
        : save(`${url()}/${at}/zip?${query({ node: here(), only: some.map((i) => i.node).join(","), name: `${trail.at(-1)?.name ?? machine()}.zip` })}`, "Download as zip", "primary"),
      btn("Clear", () => { selected.clear(); files.set(items); pick(); }, "plain"));
  }

  const enter = (i) => { trail.push({ name: i.name, node: i.node }); find.value = ""; show(true); };
  const upTo = (n) => { trail = trail.slice(0, n); find.value = ""; show(true); };
  function crumbs() {
    const steps = [{ name: list[at].label || list[at].place }, ...trail];
    path.replaceChildren(...steps.map((s, n) => (n === steps.length - 1 ? h("b", { "aria-current": "page" }, s.name) : h("button", { type: "button", class: "name", onclick: () => upTo(n) }, s.name))));
  }

  async function show(moved = false) {
    const mine = ++turn;
    clearTimeout(timer);
    selected.clear();
    pick();
    crumbs();
    status.textContent = "Reading";
    try {
      const got = await api(`${url()}/${at}?${query({ node: here(), find: find.value.trim() })}`);
      if (mine !== turn) return;
      items = got.items;
      files.set(items);
      area.replaceChildren(files.el);
      status.textContent = got.found > items.length ? `The first ${items.length} of ${got.found}. Write part of a name to find the rest.`
        : find.value.trim() ? `${got.found} of ${got.total}` : plural(got.total, "item");
      if (moved) path.querySelector("[aria-current]")?.scrollIntoView({ block: "nearest" });
    } catch (e) {
      if (mine !== turn) return;
      status.textContent = "";
      area.replaceChildren(h("div", { class: "missing" }, h("h2", {}, "This folder cannot be read"), h("p", {}, `${e.message}. The backup itself is not changed by this.`), btn("Try again", () => show())));
    }
  }

  function open(n) {
    at = n;
    trail = [];
    find.value = "";
    volumes.querySelectorAll("button").forEach((b, i) => b.setAttribute("aria-selected", String(i === n)));
    const v = list[n];
    notes.replaceChildren(...v.notes.map((x) => h("li", {}, x)));
    tools.hidden = Boolean(v.problem);
    if (v.problem) {
      turn++;
      path.replaceChildren();
      status.textContent = "";
      area.replaceChildren(h("div", { class: "missing" }, h("h2", {}, `${v.kind} cannot be opened here`), h("p", {}, `${v.problem.charAt(0).toUpperCase()}${v.problem.slice(1)}.`)));
      return;
    }
    show();
  }

  async function begin() {
    status.textContent = "Looking for file systems in the disks";
    try {
      list = await api(url());
    } catch (e) {
      status.textContent = "";
      area.replaceChildren(h("div", { class: "missing" }, h("h2", {}, "The disks of this backup cannot be read"), h("p", {}, e.message), btn("Try again", begin)));
      return;
    }
    if (!list.length) {
      status.textContent = "";
      area.replaceChildren(h("div", { class: "missing" }, h("h2", {}, "No file system was recognised"), h("p", {}, "The disks are empty, or have something that is not read here. Restore the machine to see what is in them.")));
      return;
    }
    volumes.hidden = list.length < 2;
    volumes.replaceChildren(...list.map((v, n) => h("button", { type: "button", role: "tab", onclick: () => open(n) }, h("b", {}, v.label || v.kind), h("small", {}, `${v.place}, ${v.kind}${v.size ? `, ${bytes(v.size)}` : ""}`))));
    // The largest one that can be read is usually the one with what is being looked for.
    const best = list.map((v, n) => [v.problem ? -1 : v.size, n]).sort((a, b) => b[0] - a[0])[0][1];
    open(best);
  }

  const tools = h("div", { class: "bar" }, path, h("span", { class: "grow" }), find);
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, title, detail), h("div", { class: "tools" }, h("a", { class: "btn", href: `${S.link}/backups` }, "Back"))),
      volumes, notes, tools, chosen, area, status,
      h("p", { class: "muted" }, "The files are read from the backup by a separate process that can do nothing else, and are what the machine had: treat them as such. Links and special files are not included in a zip, which says so inside.")],
    update() {
      const b = backup();
      if (b) [title.textContent, detail.textContent] = [`Files of ${b.name}`, `As they were on ${date(b.created)}`];
      if (!started) { started = true; begin(); }
    },
    stop() { turn++; clearTimeout(timer); },
  };
}
