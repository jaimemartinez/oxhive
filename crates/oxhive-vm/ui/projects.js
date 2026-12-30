// Projects: a tag with limits for its machines and containers together, inside which people create their own.

import { api, ask, btn, bytes, field, h, mib, openDialog, plural } from "./lib.js";
import { menuButton, table } from "./widgets.js";
import { review } from "./access.js";
import { fleet } from "./nodes.js";
import { guests } from "./users.js";

/** Those of whoever is here. */
export const readProjects = () => api("/projects");

const PARTS = [
  ["machines", (n) => plural(n, "machine or container", "machines or containers")], ["cores", (n) => plural(n, "core")],
  ["memory_mib", (n) => `${mib(n)} of memory`], ["disk_gib", (n) => `${n} GiB of disk`],
];
/** What still fits, or null where there is no limit. Nothing fits while it is not known what there is. */
export const left = (p, key) => (p.limits[key] === null ? null : p.used ? Math.max(0, p.limits[key] - p.used[key]) : 0);
/** The same, in words. */
export const leftText = (p) => (!p.used ? "not known now, so nothing can grow" : PARTS.filter(([k]) => p.limits[k] !== null).map(([k, say]) => say(left(p, k))).join(", "));
const amount = (key, n) => (key === "memory_mib" ? mib(n) : key === "disk_gib" ? `${n} GiB` : String(n));
const usedText = (p, key) => (!p.used ? "Not known now" : p.limits[key] === null ? `${amount(key, p.used[key])}, no limit` : `${amount(key, p.used[key])} of ${amount(key, p.limits[key])}`);

const columns = (more = []) => [
  { id: "tag", label: "Project", value: (p) => p.tag },
  ...[["machines", "Machines and containers"], ["cores", "Cores"], ["memory_mib", "Memory"], ["disk_gib", "Disk"]].map(([k, label]) => ({
    id: k, label, num: true, hide: k === "machines" ? undefined : "narrow", value: (p) => p.used?.[k] ?? -1, sig: (p) => usedText(p, k),
    cell: (p) => { const past = p.limits[k] !== null && p.used?.[k] > p.limits[k]; return h("span", { class: past && "error" }, usedText(p, k), past && ", past the limit"); },
  })),
  { id: "copies", label: "Snapshots of containers", num: true, hide: "medium", value: (p) => p.snapshot_bytes ?? 0, cell: (p) => (p.snapshot_bytes ? bytes(p.snapshot_bytes) : "") }, ...more];

/** On the page of roles and groups, for whoever decides. */
export function projectsPanel(S, changed) {
  let all = [];
  const url = (tag) => `/projects/${encodeURIComponent(tag)}`;
  const load = async () => { all = await readProjects(); list.set(all); };

  const edit = (p) => {
    const limit = (label, name, now, unit, props) => field(label, name, { type: "number", min: 0, required: false, placeholder: "No limit", value: now ?? "", ...props }, unit);
    const l = p?.limits ?? {}, tags = [...new Set(fleet.guests().flatMap((v) => v.tags ?? v.settings.tags ?? []))].sort();
    openDialog(p ? `Project ${p.tag}` : "New project", [
      !p && field("Tag", "tag", { maxlength: 32, autocomplete: "off", list: "project-tags", placeholder: "laboratory" }), !p && h("datalist", { id: "project-tags" }, tags.map((t) => h("option", { value: t }))),
      limit("Machines and containers", "machines", l.machines, "together"), limit("Processor", "cores", l.cores, "cores"),
      limit("Memory", "memory", l.memory_mib == null ? null : l.memory_mib / 1024, "GiB", { step: "any" }), limit("Disk", "disk", l.disk_gib, "GiB"),
      field("Snapshots", "snapshots", { type: "number", min: 0, max: 1000, value: p?.snapshots ?? 8 }, "for each container"),
      h("p", { class: "muted" }, "It counts what its machines, containers and volumes are given, on or off. Snapshots and backups are not counted, and each snapshot of a container is a whole copy: that is why they have a number. Setting less than there is stops nothing: only growing is refused."),
      h("p", { class: "muted" }, "Whoever has a role that creates machines over this tag can create them here. Give them also a place for the disks and, if they need one, a network: the role User of networks and storage does it. Administrators of everything are not limited."),
    ], "Continue", (f) => {
      const n = (k, by = 1) => (f.get(k) === "" ? null : Math.round(Number(f.get(k)) * by));
      const tag = p?.tag ?? f.get("tag").trim(), limits = { machines: n("machines"), cores: n("cores"), memory_mib: n("memory", 1024), disk_gib: n("disk") };
      if (Object.values(limits).every((x) => x === null)) throw new Error("Set at least one limit");
      if (!p && all.some((x) => x.tag === tag)) throw new Error("That tag is already a project");
      const snapshots = Number(f.get("snapshots"));
      return review({ project: { tag, limits, snapshots } }, guests(S), async (seen) => { await api(url(tag), { method: "PUT", body: { limits, snapshots, seen } }); await changed(); });
    }, { wide: true });
  };
  const menu = (p) => [{ label: "Limits…", icon: "edit", run: () => edit(p) }, null,
    { label: "Remove the limits…", icon: "trash", danger: true, run: () => ask(`Remove the limits of ${p.tag}`, "Its machines and containers stay, and those who have them keep them, without any limit. Nobody creates more here by this tag.", "Remove the limits", async () => { await api(url(p.tag), { method: "DELETE" }); await changed(); }) }];
  const list = table({
    label: "Projects", id: (p) => p.tag, sort: "tag", menu,
    columns: columns([{ id: "more", label: "", value: () => 0, cell: (p) => menuButton(() => menu(all.find((x) => x.tag === p.tag) ?? p), `Actions for ${p.tag}`) }]),
    empty: () => h("p", {}, "A project lets people create their own machines up to a limit, without giving them the node."),
  });
  return { el: [h("div", { class: "bar" }, h("h2", {}, "Projects"), h("span", { class: "grow" }), btn("New project…", () => edit())), list.el], load };
}

/** On the page of one's own account. */
export function myProjects() {
  const list = table({ label: "Projects", id: (p) => p.tag, sort: "tag", columns: columns(), empty: () => h("p", {}, "None") });
  const el = h("section", { hidden: true }, h("div", { class: "bar" }, h("h2", {}, "Projects")), list.el);
  return { el, async update() { const all = await readProjects(); el.hidden = !all.length; list.set(all); } };
}
