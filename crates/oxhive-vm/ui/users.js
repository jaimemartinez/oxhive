// Who is using the console and what they may do; users and own account pages.
// Hiding things here is a courtesy: the server decides.

import { api, ask, attempt, btn, date, field, h, icon, openDialog, plural, select, state } from "./lib.js";
import { companyPanel } from "./oidc.js";
import { menuButton, table } from "./widgets.js";
import { signIns } from "./audit.js";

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
export async function loadMe() { current = await api("/me"); }
/** On the machines the user sees. */
export const can = (role) => [current.access.role, ceiling ?? role].every((r) => RANK.indexOf(r) >= RANK.indexOf(role));
/** On every machine and on the node itself. */
export const everywhere = (role = "viewer") => current.access.vms === null && can(role);

export const beyond = (role) => `Your role does not include this: it needs ${ROLES[role]}`;
const OPERATOR = ["start", "shutdown", "reboot", "trim", "pause", "reset", "stop", "backup"];
/** Says which actions on a machine are beyond the role; an unknown one needs an administrator. */
export function allow(actions) {
  for (const [key, a] of Object.entries(actions)) {
    const role = OPERATOR.includes(key) ? "operator" : "administrator";
    if (!can(role)) a.why = beyond(role);
  }
  return actions;
}

// ---- Shared by users and tokens ----

export const scope = (a) => (a.vms === null ? "Everything" : plural(a.vms.length, "machine"));

/** What access may be given to: containers are in the same list as machines. */
const guests = (S) => [...S.vms, ...(S.containers.data ?? [])];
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
  const load = async () => { users = await api("/users"); list.set(users); };
  const url = (u) => `/users/${encodeURIComponent(u.name)}`;
  const send = async (path, method, body) => { await api(path, { method, body }); await load(); };

  const create = () => openDialog("New user", [
    field("Name", "name", { maxlength: 32, pattern: "[a-z0-9][a-z0-9._\\-]*", title: "Lowercase letters, digits, dot, hyphen or underscore", autocomplete: "off" }),
    fresh("Password", "new"),
    ...accessFields(guests(S), { role: "viewer", vms: [] }, current.access),
  ], "Create", (f) => send("/users", "POST", { name: f.get("name"), password: f.get("new"), access: readAccess(f) }), { wide: true });
  const access = (u) => openDialog(`Access of ${u.name}`, accessFields(guests(S), u.access, current.access), "Save",
    (f) => send(url(u), "PUT", { access: readAccess(f), disabled: u.disabled }), { wide: true });
  const password = (u) => openDialog(`New password for ${u.name}`, [
    fresh("New password", "new"), h("p", { class: "muted" }, "Their sessions end and their API tokens are revoked."),
  ], "Change", (f) => send(url(u), "PUT", { access: u.access, disabled: u.disabled, password: f.get("new") }));
  const enable = (u, disabled) => send(url(u), "PUT", { access: u.access, disabled });
  const menu = (u) => {
    const mine = u.name === current.user;
    return [
      { label: "Access…", icon: "edit", enabled: !u.managed, run: () => access(u) },
      { label: "New password…", icon: "reset", enabled: !mine && !u.managed, run: () => password(u) },
      ...(u.company && !u.managed ? [{ label: "Unlink company account…", icon: "exit", run: () => ask(`Unlink the company account of ${u.name}`, `They will sign in only with their password, and their sessions end. The account is ${u.company}.`, "Unlink", () => send(`${url(u)}/company`, "DELETE")) }] : []),
      { label: "Turn off second factor…", icon: "stop", enabled: !mine && u.second_factor, run: () => ask(`Turn off the second factor of ${u.name}`, "Do it only if you are sure who is asking. The password alone will be enough until it is set up again.", "Turn off", () => send(`${url(u)}/totp`, "DELETE")) },
      null,
      u.disabled ? { label: "Enable", icon: "play", run: () => attempt(enable(u, false)) }
        : { label: "Disable…", icon: "pause", enabled: !mine, run: () => ask(`Disable ${u.name}`, "They cannot get in, not even with the company account. Their sessions end and their API tokens are revoked. You can enable the user again.", "Disable", () => enable(u, true)) },
      { label: "Delete…", icon: "trash", danger: true, enabled: !mine, run: () => ask(`Delete ${u.name}`, `The user, their sessions and their API tokens are deleted. Machines are not affected.${u.managed ? " If a rule still gives them access, they are created again when they sign in: to keep them out, disable them instead." : ""}`, "Delete", () => send(url(u), "DELETE")) },
    ];
  };
  const list = table({
    label: "Users", id: (u) => u.name, sort: "name", menu,
    columns: [
      { id: "name", label: "Name", value: (u) => u.name },
      { id: "state", label: "State", value: (u) => (u.disabled ? "Disabled" : "Enabled"), cell: (u) => (u.disabled ? state("stopped", "Disabled") : state("running", "Enabled")) },
      { id: "role", label: "Role", value: (u) => ROLES[u.access.role] },
      { id: "scope", label: "Applies to", hide: "narrow", value: (u) => scope(u.access) },
      { id: "from", label: "Access from", hide: "medium", value: (u) => (u.managed ? "Company groups" : "Here"), sig: (u) => `${u.managed} ${u.company}`, cell: (u) => [u.managed ? "Company groups" : "Here", u.company && h("small", {}, u.company)] },
      { id: "factor", label: "Second factor", hide: "medium", value: (u) => (u.managed ? "At the company" : u.second_factor ? "On" : "Off") },
      { id: "tokens", label: "API tokens", num: true, hide: "medium", value: (u) => u.tokens },
      { id: "more", label: "", value: () => 0, cell: (u) => menuButton(() => menu(users.find((x) => x.name === u.name) ?? u), `Actions for ${u.name}`) },
    ],
    empty: () => h("p", {}, "No users"),
  });
  let first = true;
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Users"), h("p", { class: "muted" }, "What each person may do on this node")),
      h("div", { class: "tools" }, btn([icon("plus"), "New user"], create, "primary"))), list.el],
    async update() { if (first) { first = false; await load(); } },
  };
}

// ---- My account ----

export function accountPage(S) {
  const change = btn("Change password", () => password()), create = btn("New token", () => newToken()), company = companyPanel(() => reload());
  const detail = h("p", { class: "muted" }), factor = h("section", { class: "panel" }), notes = h("ul", { class: "notes" });
  let tokens = [];
  const logins = signIns();
  const reload = async () => { await loadMe(); tokens = await api("/account/tokens"); draw(); await company.update(); };

  const password = () => openDialog("Change password", [
    secret("Current password", "password"), fresh("New password", "new"), fresh("Repeat it", "again"),
    h("p", { class: "muted" }, "Your other sessions end and your API tokens are revoked."),
  ], "Change", async (f) => {
    if (f.get("new") !== f.get("again")) throw new Error("The new passwords do not match");
    await api("/account/password", { method: "PUT", body: { current: f.get("password"), new: f.get("new") } });
    await reload();
  });

  const turnOn = () => openDialog("Turn on the second factor", [
    h("p", {}, "You will need an authenticator app each time you log in."), secret("Current password", "password"),
  ], "Continue", async (f) => {
    const s = await api("/account/totp", { method: "POST", body: { password: f.get("password") } });
    openDialog("Add Oxhive to your authenticator", [
      h("p", {}, "Enter this key in the app (time-based, 6 digits), or ", h("a", { href: s.uri }, "open it on this device"), "."),
      h("pre", { class: "secret" }, s.secret.match(/.{4}/g).join(" ")),
      field("Code it shows", "code", { inputmode: "numeric", autocomplete: "one-time-code", pattern: "\\s*\\d{6}\\s*", title: "Six digits" }),
    ], "Turn on", async (g) => {
      const { recovery } = await api("/account/totp", { method: "PUT", body: { code: g.get("code").trim() } });
      showOnce("Recovery codes", "Each one replaces the app once if you lose it. Keep them somewhere safe: they are not shown again.", recovery.join("\n"));
      await reload();
    });
  });
  const turnOff = () => openDialog("Turn off the second factor", [
    secret("Current password", "password"), field("Code", "code", { autocomplete: "one-time-code", maxlength: 24, title: "From your authenticator, or a recovery code" }),
  ], "Turn off", async (f) => {
    await api("/account/totp", { method: "DELETE", body: { password: f.get("password"), code: f.get("code") } });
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
      { id: "act", label: "", value: () => 0, cell: (t) => btn("Revoke", () => revoke(t), "plain") },
    ],
    empty: () => h("p", {}, current.managed ? "Making one takes a password here, which users of the company account do not have." : "For scripts and other programs. They never have more access than you."),
  });

  function draw() {
    const on = current.second_factor;
    detail.textContent = `${ROLES[current.access.role]}, ${scope(current.access).toLowerCase()}`;
    change.hidden = create.hidden = factor.hidden = current.managed;
    factor.replaceChildren(h("header", {}, h("h2", {}, "Second factor"), btn(on ? "Turn off" : "Turn on", on ? turnOff : turnOn, "plain")),
      h("p", { class: "muted" }, on ? `On. ${plural(current.recovery_left, "recovery code")} left` : "Off. Your password alone is enough to log in"));
    notes.replaceChildren(...(on && current.recovery_left < 3 ? [h("li", {}, "You are running out of recovery codes: turn the second factor off and on again to get new ones.")] : []));
    list.set(tokens);
  }
  let first = true;
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, current.user), detail), h("div", { class: "tools" }, change)), notes, company.el, factor,
      h("div", { class: "bar" }, h("h2", {}, "API tokens"), h("span", { class: "grow" }), create), list.el,
      h("div", { class: "bar" }, h("h2", {}, "Recent logins")), logins.el],
    async update() { if (first) { first = false; await reload(); await logins.load(); } },
  };
}
