// Signing in with the password of the company directory: the choice of the login page, and the
// settings of the servers with their rules.

import { api, ask, attempt, btn, date, field, h, openDialog, select, state } from "./lib.js";
import { unlessChanged } from "./together.js";
import { STATES, rulesPanel } from "./oidc.js";
import { ROLES, scope } from "./users.js";
import { menuButton } from "./widgets.js";

const muted = (text) => h("p", { class: "muted" }, text);

// ---- Logging in ----

const LAST = "oxhive-directory";

/** Where the password belongs. It is chosen, so that one of this server never travels to the directory. */
export function directoryChoice() {
  const el = h("div", { hidden: true });
  let list = null;
  api("/login/directory").then((d) => {
    if (!d) return;
    let last = null;
    try { last = localStorage.getItem(LAST); } catch { /* it only has to be chosen again */ }
    const label = select("Account of", "place", [["", "This server"], ["directory", d.name]], last ? "directory" : "");
    list = label.querySelector("select");
    // The first administrator is of here.
    const other = () => { const user = label.closest("form").elements.user; if (list.value && user.value === "admin") user.value = ""; };
    list.addEventListener("change", other);
    el.replaceWith(label);
    other();
  }).catch(() => { /* the passwords of here still work */ });
  return {
    el,
    chosen() {
      const yes = list?.value === "directory";
      try { if (yes) localStorage.setItem(LAST, "1"); else localStorage.removeItem(LAST); } catch { /* the same */ }
      return yes;
    },
  };
}

// ---- Settings ----

const KINDS = { active: "Active Directory", other: "Another LDAP server" };
const EMPTY = { enabled: true, name: "", kind: "active", servers: [], account: "", secret_set: false, base: "", groups_base: "", login: "sAMAccountName", id: "entryUUID", filter: "", rules: [], session_hours: 12, ca: "" };

export function directoryPage(S) {
  const title = h("p", { class: "muted" }), notes = h("ul", { class: "notes" }), out = h("div"), tools = h("div", { class: "tools" });
  let config = null, checked = null, revision;

  const load = async () => {
    const v = await api("/directory");
    ({ config, revision } = v);
    draw(v);
  };
  /** Without the password of the account: the server keeps the one it has. */
  const body = (change) => {
    const { secret_set, ...rest } = { ...(config ?? EMPTY), ...change };
    return { secret: null, ...rest };
  };
  const save = async (change) => { await unlessChanged(revision, load)((q) => api(`/directory${q}`, { method: "PUT", body: body(change) })); checked = null; await load(); };

  const settings = () => {
    const c = config ?? EMPTY;
    const area = (name, value, rows, placeholder) => { const el = h("textarea", { name, rows, spellcheck: "false", placeholder }); el.value = value; return el; };
    const kind = select("Kind", "kind", Object.entries(KINDS), c.kind), login = field("Name to log in", "login", { value: c.login, maxlength: 60, autocomplete: "off", title: "The attribute with the name that people type" });
    const id = field("Unique number", "id", { value: c.id || EMPTY.id, maxlength: 60, autocomplete: "off", title: "The attribute that never changes nor is given to somebody else" });
    const list = kind.querySelector("select"), name = login.querySelector("input"), usual = { active: "sAMAccountName", other: "uid" };
    const sync = () => {
      id.hidden = list.value === "active";
      if (Object.values(usual).includes(name.value)) name.value = usual[list.value];
    };
    list.addEventListener("change", sync);
    sync();
    openDialog("Directory", [
      field("Name", "name", { value: c.name, maxlength: 40, autocomplete: "off", placeholder: "Example Ltd", title: "On the page to log in" }), kind,
      h("label", {}, h("span", {}, "Servers"), area("servers", c.servers.join("\n"), 2, "ldaps://dc1.example.com")),
      muted("One on each line. The next one is only used if one does not answer. With ldap:// the encryption begins with StartTLS; without encryption there is no connection."),
      field("Account", "account", { value: c.account, maxlength: 500, autocomplete: "off", placeholder: "cn=oxhive,ou=services,dc=example,dc=com" }),
      field("Its password", "secret", { type: "password", autocomplete: "new-password", required: !c.secret_set, placeholder: c.secret_set ? "Unchanged" : "" }),
      muted("It looks for people and their groups, and only needs to read."),
      field("People are in", "base", { value: c.base, maxlength: 500, autocomplete: "off", placeholder: "ou=staff,dc=example,dc=com" }),
      field("Groups are in", "groups_base", { value: c.groups_base, maxlength: 500, autocomplete: "off", required: false, placeholder: "The same place" }),
      login, id,
      field("Only who matches", "filter", { value: c.filter, maxlength: 1000, autocomplete: "off", required: false, placeholder: "(employeeType=staff)", title: "An LDAP filter" }),
      field("Sessions last", "session_hours", { value: c.session_hours, type: "number", min: 1, max: 12 }, "hours"),
      select("Logging in", "enabled", [["on", "On"], ["", "Off"]], c.enabled ? "on" : ""),
      h("label", {}, h("span", {}, "Own authority"), area("ca", c.ca, 3, "-----BEGIN CERTIFICATE-----")), muted("Only if the certificate of the servers comes from an authority of the company."),
      ...(config ? [muted("Sessions opened with the directory end when this is saved, except yours.")] : []),
    ], "Save", async (f) => {
      const text = (n) => f.get(n).trim();
      await save({ name: text("name"), kind: f.get("kind"), servers: text("servers").split(/\s+/).filter(Boolean), account: text("account"), secret: f.get("secret") || null, base: text("base"), groups_base: text("groups_base"),
        login: text("login"), id: text("id"), filter: text("filter"), session_hours: Number(f.get("session_hours")), enabled: f.get("enabled") === "on", ca: text("ca") });
    }, { wide: true });
  };

  const remove = () => ask("Remove the directory", "Nobody can log in with it. The users it created stay without a way in; the ones with a password here are not affected.", "Remove", async () => { await api("/directory", { method: "DELETE" }); checked = null; await load(); });

  const check = btn("Check…", () => openDialog("Check the directory", [
    field("Somebody", "person", { maxlength: 256, autocomplete: "off", required: false, placeholder: "The name they log in with" }),
    muted("Without their password. It says which groups they are in, to make rules from them, and what they would get. Leave it empty to check only the servers."),
  ], "Check", async (f) => { checked = await api("/directory/check", { method: "POST", body: { settings: body({}), person: f.get("person").trim() } }); await load(); }));

  const rules = rulesPanel(S, { get: () => config.rules, save: (list) => save({ rules: list }), group: "Its distinguished name, like cn=admins,ou=groups,dc=example,dc=com", from: "the directory", empty: "Without rules nobody gets in." });
  const line = (k, v) => h("div", {}, h("dt", {}, k), h("dd", {}, v));

  /** What the check found. */
  const result = ({ steps, groups, access }) => [
    h("div", { class: "bar" }, h("h2", {}, "Check")),
    h("div", { class: "rules", role: "status" }, steps.map((s) => h("div", {}, h("h2", {}, s.name), state(...(s.state === "warning" ? ["warn", "Warning"] : STATES[s.state])), h("span", { class: "grow" }, s.text)))),
    ...(groups ? [h("section", { class: "panel" }, h("dl", {}, line("They would get", access ? `${ROLES[access.role]}, ${scope(access)}` : "Nothing"),
      line("Groups", groups.length ? groups.map((g) => h("div", { class: "found" }, h("span", {}, g), config.rules.some((r) => r.group.toLowerCase() === g.toLowerCase()) ? h("span", { class: "muted" }, "Has a rule") : btn("New rule", () => rules.add(g)))) : "None that the account can see")))] : []),
  ];

  function draw({ damaged, problem }) {
    const c = config;
    title.textContent = c ? `${c.name}, ${c.enabled ? "on" : "off"}` : "People log in with the password they already have in LDAP or Active Directory";
    tools.replaceChildren(...(c ? [check, btn("Settings", settings), menuButton(() => [{ label: "Remove…", icon: "trash", danger: true, run: remove }])] : [btn("Set up", settings, "primary")]));
    const warnings = [
      ...(damaged ? ["The file with the settings cannot be read, so nobody can log in with the directory. Set it up again."] : []),
      ...(problem ? [`Last problem, ${date(problem.at)}: ${problem.text}.`] : []),
    ];
    notes.replaceChildren(...warnings.map((w) => h("li", {}, w)));
    if (!c) {
      out.replaceChildren(h("div", { class: "missing" }, h("h2", {}, "Not set up"),
        h("p", {}, "It needs the address of a server with TLS and an account that can read people and groups."),
        h("p", {}, "The directory only asks for the password. If your company has a provider of OpenID Connect in front of it, use Company account instead: it can ask for a second factor."),
        h("p", {}, "At least one administrator always keeps a password here, so that a failure of the directory locks nobody out.")));
      return;
    }
    out.replaceChildren(
      ...(checked ? result(checked) : []),
      h("section", { class: "panel" }, h("dl", {}, line("Kind", KINDS[c.kind]), line("Servers", c.servers.map((s) => h("div", {}, s))), line("Account", c.account), line("People are in", c.base),
        line("Groups are in", c.groups_base || "The same place"), ...(c.filter ? [line("Only who matches", c.filter)] : []), line("Sessions last", `${c.session_hours} h`))),
      ...rules.el,
      h("div", { class: "bar" }, h("h2", {}, "Who leaves")),
      muted("Oxhive asks the directory again every 5 minutes. Whoever is gone, disabled or without a rule loses the open sessions. If the directory does not answer for 15 minutes, everybody who came in with it has to log in again."));
    rules.set(c.rules);
  }
  let first = true;
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Directory"), title), tools), notes, out],
    async update() { if (first) { first = false; await load(); } },
  };
}
