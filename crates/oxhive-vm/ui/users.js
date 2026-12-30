// Who is using the console and what they may do; users and own account pages.
// Hiding things here is a courtesy: the server decides.

import { api, ask, attempt, btn, date, field, h, icon, openDialog, plural, redraw, select, state } from "./lib.js";
import { unlessChanged } from "./together.js";
import { companyPanel } from "./oidc.js";
import { besides, editGrants, review, rightsText, why } from "./access.js";
import { menuButton, table } from "./widgets.js";
import { myProjects } from "./projects.js";
import { signIns } from "./audit.js";
import { passkeysPanel } from "./passkeys.js";
import { devicesPanel } from "./vpn.js";
import { rulesButton } from "./signing.js";
import { qr } from "./qr.js";

export const ROLES = { viewer: "Viewer", operator: "Operator", administrator: "Administrator" };
const RANK = Object.keys(ROLES);
let current = { user: "", access: { role: "viewer", vms: [] } };

// On a node managed from here, at most what that node allows.
let ceiling = null;
/** From now on or, with `fn`, only while it runs. */
export function limitTo(role, fn) {
  const before = ceiling;
  ceiling = role ?? null;
  if (!fn) return undefined;
  try { return fn(); } finally { ceiling = before; }
}
export const me = () => current;
export async function loadMe(signal) { current = await api("/me", { signal }); }
/** Whether what they may do is not what it was when `drawn` was read. `known` are the numbers that are on the page: a new
 * machine, or one that is gone, changes the lists of whoever has a tag, and its row says it already. */
export function changedSince(drawn, known) {
  const seen = known.filter((id) => limitTo(null, () => can("viewer", "vm-view", id)));
  const key = (rights = []) => JSON.stringify(rights.map((r) => ({ ...r, on: r.on.machines ? { ...r.on, machines: r.on.machines.filter((id) => seen.includes(id)).sort((a, b) => a - b) } : r.on })));
  return key(drawn) !== key(current.rights);
}
/** Another node only takes the built-in roles over everything, so there a permission of one's own counts for nothing. */
function has(role, what, over) {
  const enough = (r) => RANK.indexOf(r) >= RANK.indexOf(role), far = ceiling !== null;
  if (far && !enough(ceiling)) return false;
  return (current.rights ?? []).some((r) => (far ? r.on.kind === "all" : over(r.on)) && (enough(r.role) || (!far && r.permissions.includes(what))));
}
/** On machine `id` or, without it, on some machine. `what` is the permission that is enough in a role of one's own. */
export const can = (role, what, id) => has(role, what, (on) => on.kind === "all" || (id === undefined ? ["machines", "tag"].includes(on.kind) : on.machines?.includes(id)));
/** The tags of the projects where they may create machines, without having the whole node. */
export const projects = () => (ceiling === null ? [...new Set((current.rights ?? []).filter((r) => r.on.kind === "project").map((r) => r.on.tag))].sort() : []);
/** On every machine and on the node itself. */
export const everywhere = (role = "viewer", what = role === "viewer" ? "node-view" : undefined) => has(role, what, (on) => on.kind === "all");

/** Some machine, or the node with all of them. Without this the server refuses their lists, and each refusal is recorded. */
export const sees = () => has("viewer", "vm-view", () => true);

/** The permissions that the page names when one is missing, with the words of the server. */
export const NAMES = {
  "vm-power": "Start, stop and pause", "vm-snapshot": "Make, restore and delete snapshots", "vm-backup": "Back up, verify and look for signs of an attack", "vm-files": "Read and download the files inside the backups",
  "vm-configure": "Change settings and disks", "vm-delete": "Delete machines and containers", "vm-delete-backups": "Delete backups, protect them and decide how long they stay", "vm-put-back": "Restore a backup over its machine, and undo it",
  "vm-clone": "Copy machines and containers", "vm-migrate": "Move machines to other nodes", "vm-priority": "Decide what each machine gets of the node: its importance, its guarantees and its limits", "folder-share": "Share folders of the node with machines",
  "vm-restore": "Restore backups as new machines, and test them", "backups-copy": "Make and verify second copies", "backups-manage": "Decide when backups and snapshots are made and how long they are kept", "networks-manage": "Change networks and the firewall",
  "vm-create": "Create machines and containers, and import machines", "images-manage": "Upload, download and delete images", "storage-manage": "Add and remove storage locations, and volumes of containers",
};
/** What is missing, and the first of the built-in roles that has it. On another node only those count. */
export const beyond = (role, what) => `Your role does not include this: it needs ${NAMES[what] && ceiling === null ? `“${NAMES[what]}”, which ${ROLES[role]} has` : ROLES[role]}`;
/** Why somebody cannot do it, or null. The second also needs to see the whole node. */
export const less = (role, what, vm) => (can(role, what, vm) ? null : beyond(role, what));
export const lessHere = (role, what) => less(role, what) ?? (everywhere(role, what) ? null : "You see only some machines, and this is for those who see the whole node");
const OPERATOR = ["start", "menu", "shutdown", "reboot", "trim", "pause", "reset", "stop", "backup"];
const PERMISSION = { backup: "vm-backup", migrate: "vm-migrate", linked: "vm-clone", clone: "vm-clone", export: "vm-export", remove: "vm-delete", edit: "vm-configure", guest: "vm-configure", security: "vm-configure", template: "vm-configure" };
/** Says which actions on a machine are beyond the role; an unknown one needs an administrator. */
export function allow(actions, id) {
  for (const [key, a] of Object.entries(actions)) {
    const role = OPERATOR.includes(key) ? "operator" : "administrator";
    const what = PERMISSION[key] ?? (role === "operator" ? "vm-power" : undefined);
    if (!can(role, what, id)) a.why = beyond(role, what);
  }
  return actions;
}

// ---- Shared by users and tokens ----

/** Containers have their numbers above those of the machines. */
export const isBox = (id) => id > 1_000_000;
/** "2 machines and 1 container", of their numbers. */
export const counted = (ids) => {
  const boxes = ids.filter(isBox).length, machines = ids.length - boxes;
  return [(machines || !boxes) && plural(machines, "machine"), boxes && plural(boxes, "container")].filter(Boolean).join(" and ");
};
export const scope = (a) => (a.vms === null ? "Everything" : counted(a.vms));

/** What access may be given to: containers are in the same list as machines. */
export const guests = (S) => [...S.vms, ...(S.containers.data ?? [])];
/** Role and machines, never beyond `limit`. */
export function accessFields(vms, access, limit) {
  const roles = RANK.slice(0, RANK.indexOf(limit.role) + 1).map((r) => [r, ROLES[r]]);
  const where = select("Applies to", "where", [...(limit.vms === null ? [["all", "Everything"]] : []), ["some", vms.some((v) => v.image) ? "Only these machines and containers" : "Only these machines"]], access.vms === null ? "all" : "some");
  const list = h("div", { class: "choices" }, vms.length ? vms.map((v) => h("label", {}, h("input", { type: "checkbox", name: "vm", value: v.id, checked: access.vms?.includes(v.id) }), `${v.settings.name} (${v.id})`))
    : h("p", { class: "muted" }, "There are no machines"));
  const choice = where.querySelector("select");
  const sync = () => { list.hidden = choice.value === "all"; };
  choice.addEventListener("change", sync);
  sync();
  return [
    select("Role", "role", roles, access.role),
    h("p", { class: "muted" }, "Viewers look. Operators also use the power, console, snapshots and backups. Administrators change and delete."),
    where, list];
}
export const readAccess = (f) => ({ role: f.get("role"), vms: f.get("where") === "all" ? null : f.getAll("vm").map(Number) });
const secret = (label, name, props = {}) => field(label, name, { type: "password", autocomplete: name === "password" ? "current-password" : "new-password", ...props });
const fresh = (label, name, props) => secret(label, name, { minlength: 10, ...props });

/** For what is shown only once. */
function showOnce(title, text, value) {
  const close = btn("I have saved it", () => dlg.close(), "primary");
  const dlg = h("dialog", { "aria-label": title, onclose: () => dlg.remove(), oncancel: (e) => e.preventDefault() },
    h("h2", {}, title), h("div", { class: "fields" }, h("p", {}, text), h("pre", { class: "secret" }, value)), h("div", { class: "actions" }, close));
  document.body.append(dlg);
  dlg.showModal();
}

// ---- Users ----

export function usersPage(S) {
  let users = [];
  const load = async () => {
    const [all, given] = await Promise.all([api("/users"), api("/access").catch(() => ({}))]);
    users = all.map((u) => ({ ...u, besides: besides(given, u.name, guests(S)) }));
    list.set(users);
  };
  const url = (u) => `/users/${encodeURIComponent(u.name)}`;
  const send = async (path, method, body) => { await api(path, { method, body }); await load(); };

  /** Changes `more` and nothing else: if somebody changed the user in the meantime, the rest is theirs from then on. */
  const change = async (u, more) => {
    await unlessChanged(u.revision, async () => { await load(); Object.assign(u, users.find((x) => x.name === u.name)); })(
      (q) => api(url(u) + q, { method: "PUT", body: { access: u.access, disabled: u.disabled, ...more } }));
    await load();
  };

  const create = () => openDialog("New user", [
    field("Name", "name", { maxlength: 32, pattern: "[a-z0-9][a-z0-9._\\-]*", title: "Lowercase letters, digits, dot, hyphen or underscore", autocomplete: "off" }),
    fresh("Password", "new"),
    ...accessFields(guests(S), { role: "viewer", vms: [] }, current.access),
  ], "Create", (f) => send("/users", "POST", { name: f.get("name"), password: f.get("new"), access: readAccess(f) }), { wide: true });
  const access = (u) => openDialog(`Access of ${u.name}`, accessFields(guests(S), u.access, current.access), "Save",
    (f) => { const access = readAccess(f); return review({ person: { name: u.name, access } }, guests(S), () => change(u, { access })); }, { wide: true });
  const password = (u) => openDialog(`New password for ${u.name}`, [
    fresh("New password", "new"), h("p", { class: "muted" }, "Their sessions end, their API tokens are revoked and their devices lose the remote access."),
  ], "Change", (f) => change(u, { password: f.get("new") }));
  const enable = (u, disabled) => change(u, { disabled });
  const menu = (u) => {
    const mine = u.name === current.user, theirs = u.directory ? "directory" : "company account";
    const own = mine && "You change yours in My account", self = mine && "You cannot do this to your own user";
    return [
      { label: "Access…", icon: "edit", why: u.managed && `Their access comes from the rules of the ${theirs}`, run: () => access(u) },
      { label: "Roles…", icon: "shield", run: () => attempt(editGrants(S, u.name, load)) },
      { label: "What can they do, and why?", icon: "search", run: () => attempt(why(S, u.name)) },
      { label: "New password…", icon: "reset", why: own || (u.managed && `Their password is the one of the ${theirs}`), run: () => password(u) },
      ...(u.company && !u.managed ? [{ label: "Unlink company account…", icon: "exit", run: () => ask(`Unlink the company account of ${u.name}`, `They will sign in only with their password, and their sessions end. The account is ${u.company}.`, "Unlink", () => send(`${url(u)}/company`, "DELETE")) }] : []),
      { label: u.passkeys ? "Remove second factor and passkeys…" : "Turn off second factor…", icon: "stop", why: own || (!u.second_factor && !u.passkeys && "They have no second factor here"), run: () => ask(`Turn off the second factor of ${u.name}`, `Do it only if you are sure who is asking. The password alone will be enough until it is set up again.${u.passkeys ? ` Their passkeys (${u.passkeys}) are removed too.` : ""}`, "Turn off", () => send(`${url(u)}/totp`, "DELETE")) },
      null,
      u.disabled ? { label: "Enable", icon: "play", run: () => attempt(enable(u, false)) }
        : { label: "Disable…", icon: "pause", why: self, run: () => ask(`Disable ${u.name}`, "They cannot get in, not even with an account of the company. Their sessions end, their API tokens are revoked and their devices are cut and removed. You can enable the user again.", "Disable", () => enable(u, true)) },
      { label: "Delete…", icon: "trash", danger: true, why: self, run: () => ask(`Delete ${u.name}`, `The user, their sessions and their API tokens are deleted. Machines are not affected.${u.managed ? " If a rule still gives them access, they are created again when they sign in: to keep them out, disable them instead." : ""}`, "Delete", () => send(url(u), "DELETE")) },
    ];
  };
  const list = table({
    label: "Users", id: (u) => u.name, sort: "name", menu,
    columns: [
      { id: "name", label: "Name", value: (u) => u.name },
      { id: "state", label: "State", value: (u) => (u.disabled ? "Disabled" : "Enabled"), cell: (u) => (u.disabled ? state("stopped", "Disabled") : state("running", "Enabled")) },
      { id: "role", label: "Role", value: (u) => ROLES[u.access.role], sig: (u) => `${u.access.role} ${u.besides}`, cell: (u) => [ROLES[u.access.role], u.besides && h("small", {}, `And ${u.besides}`)] },
      { id: "scope", label: "Applies to", hide: "narrow", value: (u) => scope(u.access) },
      { id: "from", label: "Access from", hide: "medium", value: (u) => (u.directory ? "Directory groups" : u.managed ? "Company groups" : "Here"), sig: (u) => `${u.managed} ${u.company}`, cell: (u) => [u.directory ? "Directory groups" : u.managed ? "Company groups" : "Here", u.company && h("small", {}, u.company)] },
      { id: "factor", label: "Second factor", hide: "medium", value: (u) => (u.managed && !u.directory ? "At the company" : u.second_factor ? "On" : "Off") },
      { id: "tokens", label: "API tokens", num: true, hide: "medium", value: (u) => u.tokens },
      { id: "more", label: "", value: () => 0, cell: (u) => menuButton(() => menu(users.find((x) => x.name === u.name) ?? u), `Actions for ${u.name}`) },
    ],
    empty: () => h("p", {}, "No users"),
  });
  let first = true;
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Users"), h("p", { class: "muted" }, "What each person may do on this node")),
      h("div", { class: "tools" }, rulesButton(me), btn([icon("plus"), "New user…"], create, "primary"))), list.el],
    async update() { if (first) { first = false; await load(); } },
  };
}

// ---- My account ----

export function accountPage(S) {
  const change = btn("Change password…", () => password()), create = btn("New token…", () => newToken()), company = companyPanel(() => reload());
  const detail = h("p", { class: "muted" }), factor = h("section", { class: "panel" }), notes = h("ul", { class: "notes" });
  let tokens = [];
  const logins = signIns(), mine = myProjects(), keys = passkeysPanel(me, () => reload()), devices = devicesPanel(me, keys);
  const reload = async () => { await loadMe(); tokens = await api("/account/tokens"); await keys.update(); draw(); await Promise.all([company.update(), mine.update(), devices.update()]); };

  const password = () => openDialog("Change password", [
    secret("Current password", "password"), fresh("New password", "new"), fresh("Repeat it", "again"),
    h("p", { class: "muted" }, devices.count() ? "Your other sessions end, your API tokens are revoked and your devices lose the remote access: add them again afterwards." : "Your other sessions end and your API tokens are revoked."),
    keys.all().length > 0 && h("div", {}, h("span", { class: "muted" }, "Passkeys that stay. Leave out any that you do not know:"),
      h("div", { class: "choices" }, keys.all().map((k) => h("label", {}, h("input", { type: "checkbox", name: "keep", value: k.id, checked: true }), `${k.name}, added ${date(k.created)}`)))),
  ], "Change", async (f) => {
    if (f.get("new") !== f.get("again")) throw new Error("The new passwords do not match");
    await api("/account/password", { method: "PUT", body: { current: f.get("password"), new: f.get("new"), keep_passkeys: f.getAll("keep") } });
    await reload();
  });

  const showCodes = (codes, lost) => showOnce("Recovery codes", `Each one replaces ${lost} once if you lose it. Keep them somewhere safe: they are not shown again.`, codes.join("\n"));
  const turnOn = () => openDialog("Turn on the second factor", [
    h("p", {}, "It is asked for after your password each time you log in."),
    keys.here().length > 0 && select("With", "with", [["passkeys", "My passkeys"], ["app", "An authenticator app"]], "passkeys"), secret("Current password", "password"),
  ], "Continue", async (f) => {
    if (f.get("with") === "passkeys") {
      const codes = await keys.require(f);
      await reload();
      showCodes(codes, "the passkey");
      return;
    }
    const s = await api("/account/totp", { method: "POST", body: { password: f.get("password") } });
    openDialog("Add Oxhive to your authenticator", [
      h("p", {}, "In the app, add an account and point the camera here:"), qr(s.uri, "Key of the second factor as a QR code"),
      h("p", {}, "Without a camera, write this key in the app (time-based, 6 digits), or ", h("a", { href: s.uri }, "open it on this device"), "."),
      h("pre", { class: "secret" }, s.secret.match(/.{4}/g).join(" ")),
      field("Code it shows", "code", { inputmode: "numeric", autocomplete: "one-time-code", pattern: "\\s*\\d{6}\\s*", title: "Six digits" }),
    ], "Turn on", async (g) => {
      const { recovery } = await api("/account/totp", { method: "PUT", body: { code: g.get("code").trim() } });
      showCodes(recovery, "the app");
      await reload();
    });
  });
  const turnOff = () => openDialog("Turn off the second factor", [
    secret("Current password", "password"), keys.proof(), keys.all().length > 0 && h("p", { class: "muted" }, "Your passkeys still let you in without the password."),
  ], "Turn off", async (f) => {
    await api("/account/totp", { method: "DELETE", body: await keys.prove(f) });
    await reload();
  }, { danger: true });

  const newToken = () => openDialog("New API token", [
    field("Name", "name", { maxlength: 40, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore", autocomplete: "off" }),
    select("Expires", "days", [[30, "In 30 days"], [90, "In 90 days"], [365, "In a year"], ["", "Never"]], 90),
    ...accessFields(guests(S), { role: "viewer", vms: current.access.vms === null ? null : [] }, current.access),
    secret("Current password", "password"),
  ], "Create", async (f) => {
    const { token } = await api("/account/tokens", { method: "POST", body: { password: f.get("password"), name: f.get("name"), days: f.get("days") ? Number(f.get("days")) : null, access: readAccess(f) } });
    showOnce("API token", "Send it as \"Authorization: Bearer\". It is not shown again.", token);
    await reload();
  }, { wide: true });
  const revoke = (t) => ask(`Revoke ${t.name}`, "Whatever uses it stops working at once.", "Revoke", async () => { await api(`/account/tokens/${t.id}`, { method: "DELETE" }); await reload(); });

  const expired = (t) => t.expires !== null && t.expires * 1000 <= Date.now();
  const list = table({
    label: "API tokens", id: (t) => t.id, sort: "name",
    columns: [
      { id: "name", label: "Name", value: (t) => t.name },
      { id: "role", label: "At most", value: (t) => ROLES[t.access.role] },
      { id: "scope", label: "Applies to", hide: "narrow", value: (t) => scope(t.access) },
      { id: "created", label: "Created", hide: "medium", value: (t) => t.created, cell: (t) => date(t.created) },
      { id: "expires", label: "Expires", value: (t) => t.expires ?? Infinity, sig: (t) => `${t.expires} ${expired(t)}`, cell: (t) => (t.expires === null ? "Never" : expired(t) ? state("failed", "Expired") : date(t.expires)) },
      { id: "act", label: "", value: () => 0, cell: (t) => btn("Revoke…", () => revoke(t), "plain") },
    ],
    empty: () => h("p", {}, current.managed ? "Making one takes a password here, which users with an account of the company do not have." : "For scripts and other programs. They never have more access than you."),
  });

  function draw() {
    const on = current.second_factor;
    detail.textContent = rightsText(current.rights ?? [], guests(S)).join("; ") || "No access to anything yet";
    change.hidden = create.hidden = factor.hidden = keys.el.hidden = current.managed;
    redraw(factor, [h("header", {}, h("h2", {}, "Second factor"), btn(on ? "Turn off…" : "Turn on…", on ? turnOff : turnOn, "plain")),
      h("p", { class: "muted" }, on ? `On, with ${current.authenticator ? "an authenticator app" : "your passkeys"}${current.authenticator && keys.all().length ? " or a passkey" : ""}. ${plural(current.recovery_left, "recovery code")} left` : "Off. Your password alone is enough to log in")]);
    redraw(notes, on && current.recovery_left < 3 ? [h("li", {}, "You are running out of recovery codes: turn the second factor off and on again to get new ones.")] : []);
    list.set(tokens);
  }
  let first = true;
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, current.user), detail), h("div", { class: "tools" }, change)), notes, mine.el, company.el, factor, keys.el, devices.el,
      h("div", { class: "bar" }, h("h2", {}, "API tokens"), h("span", { class: "grow" }), create), list.el,
      h("div", { class: "bar" }, h("h2", {}, "Recent logins")), logins.el],
    async update() { if (first) { first = false; await reload(); await logins.load(); } },
  };
}
