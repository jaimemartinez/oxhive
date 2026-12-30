// Roles of one's own, groups of people, what is given to each one, and why somebody can do something.
// Nothing is saved without showing first who gains and who loses what.

import { api, ask, attempt, btn, date, field, h, icon, openDialog, redraw, select, state } from "./lib.js";
import { menuButton, table } from "./widgets.js";
import { projectsPanel } from "./projects.js";
import { guests } from "./users.js";

const muted = (...text) => h("p", { class: "muted" }, text);
const NAMES = { viewer: "Viewer", operator: "Operator", administrator: "Administrator", user: "User of networks and storage" };
const roleName = (name) => NAMES[name] ?? name;
const machineName = (vms, id) => { const v = vms.find((x) => x.id === id); return v ? `${v.settings.name} (${id})` : `Machine ${id}`; };
const several = (list, most = 6, by = ", ") => (list.length > most ? `${list.slice(0, most).join(by)} and ${list.length - most} more` : list.join(by));

/** Over what, in words. */
function place(on, vms) {
  switch (on.kind) {
    case "all": return "everything";
    case "machines": return on.machines.length ? several(on.machines.map((id) => machineName(vms, id))) : "no machine";
    case "tag": return `machines with the tag ${on.tag}`;
    case "project": return `new machines of the project ${on.tag}`;
    case "network": return `the network ${on.network}`;
    default: return on.location === null ? "the data folder" : `the storage location ${on.location}`;
  }
}
const grantText = (g, vms) => `${roleName(g.role)} over ${place(g.on, vms)}`;

/** What there is to choose from. What does not answer only leaves its list empty. */
async function choices(S) {
  const [networks, storage] = await Promise.all([api(`${S.base}/networks`).catch(() => null), api(`${S.base}/storage`).catch(() => [])]);
  const named = networks?.data?.intent?.networks ?? [], shared = Array.isArray(networks?.data?.shared) ? networks.data.shared : [];
  return { networks: [...new Set([...named, ...shared].map((n) => n?.name ?? n).filter((n) => typeof n === "string"))].sort(), locations: storage.map((s) => s.name) };
}

// ---- What is given ----

let lists = 0;
/** A list of roles, each over something. `value()` is what the API takes. */
function grantsField(all, vms, there, initial) {
  const rows = h("div", { class: "fields given" }), tags = [...new Set([...vms.flatMap((v) => v.tags ?? v.settings.tags ?? []), ...Object.keys(all.projects ?? {})])].sort();
  const kinds = [["all", "Everything"], ["machines", "Some machines"], ["tag", "Machines and containers with a tag"], ["network", "A network"], ["location", "A storage location"]];
  const list = [];
  const add = (g) => {
    const role = select("Role", "", all.roles.map((r) => [r.name, roleName(r.name)]), g.role), kind = select("Over", "", kinds, g.on.kind), target = h("div");
    const pick = kind.querySelector("select");
    let read = () => ({});
    const one = (label, options, now, empty, take) => {
      const known = now === undefined || options.some(([v]) => v === now) ? options : [...options, [now, now]];
      if (!known.length) { read = () => { throw new Error(empty); }; return muted(empty); }
      const el = select(label, "", known, now ?? known[0][0]);
      read = () => take(el.querySelector("select").value);
      return el;
    };
    const draw = () => {
      const on = pick.value === g.on.kind ? g.on : {};
      const draws = {
        all: () => { read = () => ({}); return null; },
        machines: () => {
          const boxes = vms.map((v) => h("label", {}, h("input", { type: "checkbox", value: v.id, checked: on.machines?.includes(v.id) }), machineName(vms, v.id)));
          read = () => {
            const machines = boxes.map((b) => b.querySelector("input")).filter((i) => i.checked).map((i) => Number(i.value));
            if (!machines.length) throw new Error("Choose at least one machine");
            return { machines };
          };
          return h("div", { class: "choices" }, boxes.length ? boxes : muted("There are no machines"));
        },
        // It is written, and not only chosen: access is given before there is any machine with that tag.
        tag: () => {
          const id = `given-tags-${++lists}`, el = field("Tag", "", { value: on.tag ?? "", maxlength: 32, autocomplete: "off", list: id, placeholder: "laboratory" }), input = el.querySelector("input");
          const written = () => input.setCustomValidity(input.value.trim() ? "" : "Write a tag");
          input.addEventListener("input", written);
          written();
          read = () => ({ tag: input.value.trim() });
          return [el, h("datalist", { id }, tags.map((t) => h("option", { value: t })))];
        },
        network: () => one("Network", there.networks.map((n) => [n, n]), on.network, "There are no networks to choose", (network) => ({ network })),
        location: () => one("Location", there.locations.map((l) => [l ?? "", l ?? "Data folder"]), on.location === undefined ? undefined : on.location ?? "", "There are no storage locations", (l) => ({ location: l || null })),
      };
      target.replaceChildren(...[draws[pick.value]()].flat().filter(Boolean));
    };
    pick.addEventListener("change", () => {
      if (["network", "location"].includes(pick.value)) role.querySelector("select").value = "user";
      draw();
    });
    draw();
    const item = { value: () => ({ role: role.querySelector("select").value, on: { kind: pick.value, ...read() } }) };
    const el = h("div", { class: "fields given", role: "group", "aria-label": "Role" }, role, kind, target,
      h("div", {}, btn("Remove", () => { list.splice(list.indexOf(item), 1); el.remove(); }, "plain")));
    list.push(item);
    rows.append(el);
  };
  initial.forEach(add);
  return { el: [rows, h("div", {}, btn([icon("plus"), "Add a role"], () => add({ role: "viewer", on: { kind: "machines", machines: [] } }), "plain")),
    muted("A tag gives access only to the machines that an administrator has accepted for it. Networks and storage locations are given apart, to those who change machines.")], value: () => list.map((i) => i.value()) };
}

// ---- Before saving ----

function sideText(list, permissions, vms, word) {
  return list.map((x) => {
    const what = x.permissions.map((p) => permissions.find((a) => a.id === p)?.text ?? p);
    const still = x.still?.length ? `. Something of it is left over ${several(x.still.map((id) => machineName(vms, id)))}` : "";
    return h("li", { class: "plain" }, `${word}, over ${place(x.on, vms)}: ${what.join("; ")}${still}`);
  });
}

const NOT_YET = "Nothing was saved yet";
/** Shows what a change does, and only then makes it. `save` gets what the server has to compare.
 * It ends when it is saved: whoever goes back finds what they had written. */
export async function review(change, vms, save, danger) {
  const [seen, all] = await Promise.all([api("/access/preview", { method: "POST", body: change }), api("/access")]);
  const people = seen.people.map((p) => h("section", { class: "panel" }, h("h2", {}, p.user), h("ul", { class: "notes" },
    p.rules === true && h("li", {}, "Becomes an administrator of everything, who also decides what others may do"),
    p.rules === false && h("li", {}, "Is no longer an administrator of everything"),
    sideText(p.gains, all.permissions, vms, "Gains"), sideText(p.loses, all.permissions, vms, "Loses"))));
  const tags = seen.tags.map((t) => muted(`The tag ${t.tag} ${change.project ? "begins to have limits" : "begins to give access"}. It counts for ${[...t.machines.map((id) => machineName(vms, id)), ...(t.volumes ?? []).map((v) => `volume ${v}`)].length ? several([...t.machines.map((id) => machineName(vms, id)), ...(t.volumes ?? []).map((v) => `volume ${v}`)]) : "nothing yet"}. Later ones count when an administrator puts the tag.`));
  // Whoever takes something off wants it gone now: that is said before, not after.
  const cut = seen.cut_off ? [h("ul", { class: "notes" }, h("li", { class: "bad" }, `This node cannot tell the cluster now: ${seen.cut_off}. What you take off is taken off here at once. If this node fails before the cluster knows, a protected machine that starts on another node has there what the cluster knew last. When this node is back, what you took off is taken off there too.`))] : [];
  await new Promise((done, back) => {
    let saved = false;
    const d = openDialog("What changes", [cut, people.length ? people : h("p", {}, "Nobody gains or loses anything now."), tags], danger ?? "Save", async () => { await save(seen.seen); saved = true; },
      { wide: true, danger: Boolean(danger), onclose: () => (saved ? done() : back(new Error(NOT_YET))) });
    if (!danger) d.ok.focus();
  });
}

// ---- Why ----

/** Asks the server, which answers with the same that decides each request. */
export async function why(S, user, machine) {
  const vms = guests(S), [users, there, { projects = {} }] = await Promise.all([api("/users"), choices(S), api("/access")]);
  const out = h("div", { class: "fields given", role: "status" });
  const who = select("Who", "user", users.map((u) => [u.name, u.name]), user ?? users[0].name);
  const about = select("About", "about", [["node", "The node and everything on it"], ...vms.map((v) => [`machine:${v.id}`, machineName(vms, v.id)]), ...there.networks.map((n) => [`network:${n}`, `Network ${n}`]),
    ...there.locations.map((l) => (l === null ? ["data", "Data folder"] : [`location:${l}`, `Storage location ${l}`])), ...Object.keys(projects).map((t) => [`project:${t}`, `New machines of the project ${t}`])], machine ? `machine:${machine}` : "node");
  const line = (p) => {
    const by = p.because.map((b) => `${roleName(b.role)} over ${place(b.on, vms)}${b.group ? `, by the group ${b.group}` : ""}`);
    const text = p.allowed ? `Because of: ${by.join("; ")}` : `${p.elsewhere ? "They may do it somewhere else, not here" : "Nothing given to them includes it"}. These roles do: ${several(p.roles.map(roleName))}`;
    return h("div", {}, h("h2", {}, p.text), state(p.allowed ? "running" : "stopped", p.allowed ? "Yes" : "No"), h("span", { class: "grow" }, text));
  };
  let turn = 0;
  const look = async () => {
    const mine = ++turn, [kind, ...rest] = about.querySelector("select").value.split(":"), name = rest.join(":");
    const body = { user: who.querySelector("select").value, ...(kind === "machine" && { machine: Number(name) }), ...(kind === "network" && { network: name }), ...(kind === "location" && { location: name }), ...(kind === "project" && { project: name }), ...(kind === "data" && { data_folder: true }) };
    try {
      const v = await api("/access/explain", { method: "POST", body });
      if (mine !== turn) return;
      out.replaceChildren(...[v.disabled && h("p", {}, h("strong", {}, `${v.user} is disabled and cannot get in. This is what they would have:`)),
        v.rules && h("p", {}, "An administrator of everything, who also decides what others may do."),
        v.waiting?.length && h("p", {}, `This machine has the tag ${several(v.waiting)}, which gives access, but nobody has accepted it for this machine.`),
        h("div", { class: "rules" }, v.permissions.map(line))].filter(Boolean));
    } catch (e) { if (mine === turn) out.replaceChildren(h("p", { class: "error" }, e.message)); }
  };
  [who, about].forEach((s) => s.addEventListener("change", look));
  openDialog("Who can do what, and why", [who, about, out], "Close", () => {}, { wide: true, only: true });
  await look();
}

/** The roles of one person, besides the access of the user. */
export async function editGrants(S, name, done = async () => {}) {
  const vms = guests(S), [all, there] = await Promise.all([api("/access"), choices(S)]);
  if (all.damaged) throw new Error("The file with the groups and roles is damaged: repair it first");
  const grants = grantsField(all, vms, there, all.people[name] ?? []);
  openDialog(`Roles given to ${name}`, [muted("They are added to the access of the user and to those of their groups."), grants.el], "Continue", () => {
    const value = grants.value();
    return review({ person: { name, grants: value } }, vms, async (seen) => { await api(`/access/people/${encodeURIComponent(name)}`, { method: "PUT", body: { grants: value, seen } }); await done(); });
  }, { wide: true });
}

// ---- The page ----

export function rolesPage(S) {
  const notes = h("ul", { class: "notes" }), hint = h("p", { class: "muted" });
  let all = { roles: [], groups: {}, people: {}, tags: [], permissions: [] }, users = [];
  const load = async () => {
    const [a, u] = await Promise.all([api("/access"), api("/users"), projects.load()]);
    users = u;
    if (!a.damaged) all = a;
    draw(a.damaged);
  };
  const text = (id) => all.permissions.find((p) => p.id === id)?.text ?? id;
  const NAME = { maxlength: 40, pattern: "[a-z0-9][a-z0-9._\\-]*", title: "Lowercase letters, digits, dot, hyphen or underscore", autocomplete: "off" };
  const url = (kind, name) => `/access/${kind}/${encodeURIComponent(name)}`;

  const group = async (g) => {
    const there = await choices(S), grants = grantsField(all, guests(S), there, g?.grants ?? []);
    openDialog(g ? `Group ${g.name}` : "New group", [
      !g && field("Name", "name", NAME),
      h("div", {}, h("span", { class: "muted" }, "Members"), h("div", { class: "choices" }, users.map((u) => h("label", {}, h("input", { type: "checkbox", name: "member", value: u.name, checked: g?.members.includes(u.name) }), u.name)))),
      grants.el,
    ], "Continue", (f) => {
      const name = g?.name ?? f.get("name"), to = { members: f.getAll("member"), grants: grants.value() };
      if (!g && all.groups[name]) throw new Error("There is already a group with that name");
      return review({ group: { name, to } }, guests(S), async (seen) => { await api(url("groups", name), { method: "PUT", body: { ...to, seen } }); await load(); });
    }, { wide: true });
  };
  const removeGroup = (g) => attempt(review({ group: { name: g.name, to: null } }, guests(S), async () => { await api(url("groups", g.name), { method: "DELETE" }); await load(); }, "Delete the group").catch((e) => { if (e.message !== NOT_YET) throw e; }));

  const role = (r, copy = false) => openDialog(r && !copy ? `Role ${r.name}` : "New role", [
    (!r || copy) && field("Name", "name", NAME),
    [["machine", "On the machines it is given over"], ["network", "On networks"], ["location", "On storage locations"], ["node", "On the whole node: only counts when it is given over everything. Creating machines also counts over the tag of a project"]].map(([of, title]) => h("div", {}, h("span", { class: "muted" }, title),
      h("div", { class: "choices whole" }, all.permissions.filter((p) => p.of === of).map((p) => h("label", {}, h("input", { type: "checkbox", name: "permission", value: p.id, checked: r?.permissions.includes(p.id) }), p.text))))),
    muted("Deciding what others may do is only for administrators of everything: no role of your own includes it."),
    muted("It only counts on this node. To see the other ones from here, give also Viewer, Operator or Administrator over everything."),
  ], "Continue", (f) => {
    const name = r && !copy ? r.name : f.get("name"), permissions = f.getAll("permission");
    if ((!r || copy) && all.roles.some((x) => x.name === name)) throw new Error("There is already a role with that name");
    return review({ role: { name, permissions } }, guests(S), async (seen) => { await api(url("roles", name), { method: "PUT", body: { permissions, seen } }); await load(); });
  }, { wide: true });
  const given = (name) => [...Object.entries(all.groups).filter(([, g]) => g.grants.some((x) => x.role === name)).map(([n]) => `group ${n}`), ...Object.entries(all.people).filter(([, l]) => l.some((x) => x.role === name)).map(([n]) => n)];

  const groupMenu = (g) => [{ label: "Edit…", icon: "edit", run: () => attempt(group(g)) }, null, { label: "Delete…", icon: "trash", danger: true, run: () => removeGroup(g) }];
  const roleMenu = (r) => {
    const by = given(r.name);
    return [{ label: "Edit…", icon: "edit", why: r.built_in && "The built-in roles cannot be changed: copy it instead", run: () => role(r) }, { label: "Copy as a new one…", icon: "copy", run: () => role(r, true) }, null,
      { label: "Delete…", icon: "trash", danger: true, why: r.built_in ? "The built-in roles cannot be deleted" : by.length ? `It is given to ${several(by)}` : false, run: () => ask(`Delete the role ${r.name}`, "Nobody has it now.", "Delete", async () => { await api(url("roles", r.name), { method: "DELETE" }); await load(); }) }];
  };
  const projects = projectsPanel(S, load);
  const groups = table({
    label: "Groups", id: (g) => g.name, sort: "name", menu: groupMenu,
    columns: [
      { id: "name", label: "Name", value: (g) => g.name },
      { id: "members", label: "Members", num: true, value: (g) => g.members.length, sig: (g) => g.members.join(), cell: (g) => h("span", { title: g.members.join(", ") }, String(g.members.length)) },
      { id: "grants", label: "What it gives", hide: "narrow", value: (g) => several(g.grants.map((x) => grantText(x, guests(S))), 3) || "Nothing", cell: (g) => h("div", { class: "alert-text" }, several(g.grants.map((x) => grantText(x, guests(S))), 3) || "Nothing") },
      { id: "more", label: "", value: () => 0, cell: (g) => menuButton(() => groupMenu(all.groups[g.name] ? { name: g.name, ...all.groups[g.name] } : g), `Actions for ${g.name}`) },
    ],
    empty: () => h("p", {}, "People with the same work are given the same once, in a group."),
  });
  const roles = table({
    label: "Roles", id: (r) => r.name, menu: roleMenu,
    columns: [
      { id: "name", label: "Name", value: (r) => roleName(r.name) },
      { id: "from", label: "Kind", hide: "medium", value: (r) => (r.built_in ? "Built in" : "Your own") },
      { id: "what", label: "What it includes", hide: "narrow", value: (r) => r.permissions.map(text).join("; "), cell: (r) => h("div", { class: "alert-text", title: r.permissions.map(text).join("\n") }, several(r.permissions.map(text), 4, "; ")) },
      { id: "more", label: "", value: () => 0, cell: (r) => menuButton(() => roleMenu(all.roles.find((x) => x.name === r.name) ?? r), `Actions for ${roleName(r.name)}`) },
    ],
    empty: () => h("p", {}, "No roles"),
  });

  // Which machine is in for which tag, and who said so, also if it was on another node.
  const accepted = table({
    label: "Machines accepted by tag", id: (a) => `${a.tag} ${a.machine}`,
    columns: [
      { id: "tag", label: "Tag", value: (a) => a.tag },
      { id: "machine", label: "Machine", value: (a) => machineName(guests(S), a.machine) },
      { id: "by", label: "Accepted", value: (a) => `Accepted in ${a.node}${a.by ? ` by ${a.by}` : ""}` },
      { id: "at", label: "When", hide: "medium", value: (a) => a.at, cell: (a) => date(a.at) },
    ],
    empty: () => h("p", {}, "No machine has been accepted for a tag that gives access"),
  });

  function draw(damaged) {
    const names = (ids, volumes) => several([...ids.map((id) => machineName(guests(S), id)), ...(volumes ?? []).map((v) => `volume ${v}`)]);
    const waiting = all.tags.filter((t) => t.waiting.length || t.volumes_waiting?.length), missing = all.tags.filter((t) => t.missing?.containers.length || t.missing?.volumes.length);
    redraw(notes, [...(damaged ? [h("li", { class: "bad" }, "The file with the groups and roles (access.json) cannot be read, so they give nothing now. Repair it or bring it back from a copy, and restart.")] : []),
      ...(all.lost ?? []).map((l) => h("li", { class: "bad" }, `The role ${l.role} no longer gives this: ${l.permissions.join("; ")}. An earlier version of Oxhive, or somebody by hand, changed the file with the groups and roles, so it is not known whether it is still the same role. Edit it and save it with what it has to give.`)),
      ...(all.lost_unread ? [h("li", { class: "bad" }, "The file with the newer permissions of the roles (access-later.json) could not be read, so no role gives them. Look at your roles and save them with what they have to give.")] : []),
      ...(all.untold ?? []).map((u) => h("li", { class: "bad", "data-key": `untold ${u.machine ?? u.name}` }, u.gone
        ? `Not yet known by the cluster: ${[u.tags?.length && `the tags ${several(u.tags)}`, u.groups?.length && `the groups of networks ${several(u.groups)}`].filter(Boolean).join(" and ")}, taken off here of ${u.name}, which is on another node by now. It may still give access there${u.why ? `: ${u.why}` : ""}. If this node was removed from the cluster, it cannot tell it: take it off there.`
        : `Not yet known by the cluster: who has access to ${machineName(guests(S), u.machine)}. If this node fails now, what the cluster knew last counts on the other one. ${u.why}.`)),
      ...waiting.map((t) => h("li", { "data-key": `give ${t.tag}` }, `The tag ${t.tag} gives access, but nobody has accepted it yet for ${names(t.waiting, t.volumes_waiting)}. `,
        h("div", { class: "line" }, btn("Give access…", () => ask(`Give access by the tag ${t.tag}`, `Whoever has a role over that tag will have it over ${names(t.waiting, [])}.${t.volumes_waiting?.length ? " The volumes give nothing to anybody: they count in the limits of a project." : ""}`, "Give access", async () => { await api("/access/tags", { method: "POST", body: { tag: t.tag, machines: t.waiting, volumes: t.volumes_waiting ?? [] } }); await load(); }), "plain")))),
      ...missing.map((t) => h("li", { "data-key": `gone ${t.tag}` }, `The node no longer has ${several([...t.missing.containers.map((id) => `container ${id}`), ...t.missing.volumes.map((v) => `volume ${v}`)])}, which counted for the tag ${t.tag}. They may come back, so what that project has is not known and nothing of it grows. `,
        h("div", { class: "line" }, btn("Forget them…", () => ask(`Forget what the tag ${t.tag} had`, "They stop counting. If one of them comes back with that tag, somebody has to accept it again.", "Forget them", async () => { await api("/access/tags/forget", { method: "POST", body: { tag: t.tag } }); await load(); }), "plain"))))]);
    const operator = all.roles.find((r) => r.name === "operator");
    redraw(hint, all.roles.some((r) => !r.built_in) || !operator ? [] : ["A role of your own gives exactly what somebody needs, for example only the console and the power. ", btn("Make one from Operator…", () => role(operator, true), "plain")]);
    groups.set(Object.entries(all.groups).map(([name, g]) => ({ name, ...g })));
    roles.set(all.roles);
    accepted.set(all.tags.flatMap((t) => (t.accepted ?? []).map((a) => ({ tag: t.tag, ...a }))));
  }
  let first = true;
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Roles and groups"), muted("What is given to several people, or over tags, networks and storage locations")),
      h("div", { class: "tools" }, btn([icon("search"), "Who can do what?"], () => attempt(why(S))), btn([icon("plus"), "New group…"], () => attempt(group()), "primary"))), notes,
      h("div", { class: "bar" }, h("h2", {}, "Groups")), groups.el,
      h("div", { class: "bar" }, h("h2", {}, "Roles"), h("span", { class: "grow" }), btn("New role…", () => role())), hint, roles.el,
      h("div", { class: "bar" }, h("h2", {}, "Machines accepted by tag")), accepted.el, ...projects.el],
    async update() { if (first) { first = false; await load(); } },
  };
}

/** For "My account": what somebody has, in words. */
export const rightsText = (rights, vms) => rights.filter((r) => r.on.machines?.length !== 0).map((r) => `${grantText(r, vms)}${r.group ? `, by the group ${r.group}` : ""}`).filter((t, i, l) => l.indexOf(t) === i);

/** What somebody has besides the access of their user, in a few words. */
export const besides = (given, name, vms) => [...Object.entries(given.groups ?? {}).filter(([, g]) => g.members.includes(name)).map(([n]) => `group ${n}`), ...(given.people?.[name] ?? []).map((g) => grantText(g, vms))].join("; ");
