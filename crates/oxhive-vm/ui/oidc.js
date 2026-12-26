// Signing in with the company account: the button of the login page, the link in one's own
// account and the settings of the provider with its rules.

import { api, ask, attempt, btn, date, fail, field, h, icon, openDialog, select, state } from "./lib.js";
import { unlessChanged } from "./together.js";
import { ROLES, accessFields, guests, me, readAccess, scope } from "./users.js";
import { menuButton, table } from "./widgets.js";
import { passkeySecond, possible } from "./passkeys.js";

const muted = (text) => h("p", { class: "muted" }, text);

// ---- Coming back from the provider ----

const ENDS = {
  expired: "That attempt to sign in is no longer valid. Try again.",
  refused: "The provider did not let you in.",
  busy: "Too many attempts; wait a few minutes.",
  failed: "Signing in with the company account failed. An administrator can see why in Users, Company account.",
  noaccess: "Your company account has no access here. Ask an administrator.",
  taken: "That company account already belongs to another user of this server.",
};

/** How it ended, or null. It is said only once: reloading the page does not repeat it. */
function ending() {
  const word = /^#\/signin\/([a-z]+)$/.exec(location.hash)?.[1];
  if (!word) return null;
  history.replaceState(null, "", "#/");
  return word;
}

/** For whoever already had a session, when linking an account. */
export function sayEnding() {
  const word = ending();
  if (word && ENDS[word]) { location.hash = "#/account"; fail(new Error(ENDS[word])); }
}

const leave = async (path, body) => { location.assign((await api(path, { method: "POST", body })).url); };

/** Adds to the login form what the provider needs. `entered` opens the interface. */
export function companyLogin(form, error, entered) {
  const to = /^#\/signin\//.test(location.hash) ? "#/" : location.hash;
  const word = ending();
  if (word === "code") {
    const code = field("Code", "code", { autocomplete: "one-time-code", maxlength: 24, title: "From your authenticator, or a recovery code" });
    const send = async (body) => {
      const { to } = await api("/login/company/code", { method: "POST", body });
      history.replaceState(null, "", to);
      await entered();
    };
    const again = h("form", { onsubmit: async (e) => {
      e.preventDefault();
      try { await send({ code: new FormData(again).get("code") }); } catch (err) { wrong.textContent = err.message; }
    } }, h("h1", {}, icon("hive"), "Oxhive"), h("div", { class: "fields" }, h("p", {}, "The company account is right. Your user also has a second factor here."), code));
    const wrong = h("p", { class: "error", role: "alert" });
    // Without a code it says what there is to choose from.
    const ways = () => api("/login/company/code", { method: "POST", body: {} }).catch((e) => { if (e.data?.passkey) return e.data.passkey; throw e; });
    const second = passkeySecond(ways, (passkey) => send({ passkey }), wrong);
    second.hidden = true;
    if (possible()) ways().then(() => { second.hidden = false; }, () => { /* only a code */ });
    again.append(wrong, h("div", { class: "actions" }, btn("Cancel", () => again.replaceWith(form)), second, h("button", { class: "btn primary" }, "Continue")));
    form.replaceWith(again);
    code.querySelector("input").focus();
  } else if (word) error.textContent = ENDS[word] ?? "";

  api("/login/company").then((company) => {
    if (!company) return;
    const there = company.address === location.origin;
    const go = btn(`Sign in with ${company.name}`, async () => {
      go.disabled = true;
      error.textContent = "";
      try { await leave("/login/company", { to }); } catch (err) { error.textContent = err.message; go.disabled = false; }
    });
    form.append(h("div", { class: "company" }, there ? go
      : h("p", { class: "muted" }, `To sign in with ${company.name}, open Oxhive at `, h("a", { href: company.address }, company.address))));
  }).catch(() => { /* the password still works */ });
}

// ---- My account ----

export function companyPanel(reload) {
  const el = h("section", { class: "panel", hidden: true });
  const password = () => field("Current password", "password", { type: "password", autocomplete: "current-password" });
  const link = (name) => openDialog("Link a company account", [
    h("p", {}, `You will identify yourself at ${name}. Afterwards you can sign in with either of them, with the same access as now.`), password(),
  ], "Continue", (f) => leave("/account/company", { password: f.get("password") }));
  const unlink = () => openDialog("Unlink the company account", [
    h("p", {}, "You will sign in only with your password. Your other sessions end."), password(),
  ], "Unlink", async (f) => { await api("/account/company", { method: "DELETE", body: { password: f.get("password") } }); await reload(); }, { danger: true });
  return {
    el,
    async update() {
      const mine = me(), company = await api("/login/company");
      const there = company?.address === location.origin;
      el.hidden = !company && !mine.company;
      el.replaceChildren(h("header", {}, h("h2", {}, mine.directory ? "Directory" : "Company account"), !mine.managed && (mine.company ? btn("Unlink", unlink, "plain") : there && btn("Link", () => link(company.name), "plain"))),
        muted(mine.directory ? `${mine.company}. Your access comes from your groups there, and is looked at again every few minutes`
          : mine.managed ? `${mine.company}. Your access comes from your groups there, and is looked at each time you sign in`
          : mine.company ? `Linked to ${mine.company}. Changing your password unlinks it`
            : there ? "Not linked" : `Not linked. To link it, open Oxhive at ${company?.address}`));
    },
  };
}

// ---- Settings ----

export const STATES = { ok: ["running", "Good"], warning: ["warn", "Not sure"], failed: ["failed", "Wrong"] };

const EMPTY = { enabled: true, name: "", issuer: "", client_id: "", secret_set: false, address: "", scopes: "profile email", claim: "groups", rules: [], session_hours: 12, ca: "" };

/** The rules that say what each group gives, in order: their table, with its button. */
export function rulesPanel(S, { get, save, group, from, empty }) {
  const rule = (r, known = "") => openDialog(r ? `Rule for ${r.group}` : "New rule", [
    field("Group", "group", { value: r?.group ?? known, maxlength: 1000, autocomplete: "off", title: group }),
    ...accessFields(guests(S), r?.access ?? { role: "viewer", vms: [] }, me().access),
  ], r ? "Save" : "Create", (f) => {
    const next = { group: f.get("group").trim(), access: readAccess(f) };
    return save(r ? get().map((x) => (x.group === r.group ? next : x)) : [...get(), next]);
  }, { wide: true });
  const move = (r, by) => {
    const rules = [...get()], at = rules.findIndex((x) => x.group === r.group);
    [rules[at], rules[at + by]] = [rules[at + by], rules[at]];
    return attempt(save(rules));
  };
  const menu = (r) => {
    const at = get().findIndex((x) => x.group === r.group);
    return [
      { label: "Edit…", icon: "edit", run: () => rule(r) },
      { label: "Move up", icon: "up", why: at <= 0 && "It is the first one", run: () => move(r, -1) },
      { label: "Move down", icon: "down", why: at >= get().length - 1 && "It is the last one", run: () => move(r, 1) },
      null,
      { label: "Delete…", icon: "trash", danger: true, run: () => ask(`Delete the rule for ${r.group}`, `Whoever only had access through it loses it. Sessions opened with ${from} end, except yours.`, "Delete", () => save(get().filter((x) => x.group !== r.group))) },
    ];
  };
  const list = table({
    label: "Rules", id: (r) => r.group, menu,
    columns: [
      { id: "order", label: "", num: true, value: (r) => get().findIndex((x) => x.group === r.group) + 1 },
      { id: "group", label: "Group", value: (r) => r.group, cell: (r) => h("div", { class: "alert-text" }, r.group) },
      { id: "role", label: "Role", value: (r) => ROLES[r.access.role] },
      { id: "scope", label: "Applies to", hide: "narrow", value: (r) => scope(r.access) },
      { id: "more", label: "", value: () => 0, cell: (r) => menuButton(() => menu(get().find((x) => x.group === r.group) ?? r), `Actions for ${r.group}`) },
    ],
    empty: () => h("p", {}, empty),
  });
  return { el: [h("div", { class: "bar" }, h("h2", {}, "Rules"), h("span", { class: "grow" }), btn("New rule", () => rule())),
    muted("The first rule that matches a group of the person decides their access."), list.el], set: list.set, add: (group) => rule(undefined, group) };
}

export function companyPage(S) {
  const title = h("p", { class: "muted" }), notes = h("ul", { class: "notes" }), out = h("div"), tools = h("div", { class: "tools" });
  let config = null, checked = null, revision;

  const load = async () => {
    const v = await api("/oidc");
    ({ config, revision } = v);
    draw(v);
  };
  /** Without the secret: the server keeps the one it has. */
  const body = (change) => {
    const { secret_set, redirect, ...rest } = { ...(config ?? EMPTY), ...change };
    return { client_secret: null, ...rest };
  };
  const save = async (change) => { await unlessChanged(revision, load)((q) => api(`/oidc${q}`, { method: "PUT", body: body(change) })); checked = null; await load(); };

  const settings = () => {
    const c = config ?? { ...EMPTY, address: location.origin };
    const redirect = h("pre", { class: "secret" });
    const address = field("Address of Oxhive", "address", { value: c.address, title: "How browsers reach this server" });
    const show = () => { redirect.textContent = `${address.querySelector("input").value.trim().replace(/\/+$/, "")}/api/login/company/callback`; };
    address.addEventListener("input", show);
    show();
    const ca = h("textarea", { name: "ca", rows: 3, spellcheck: "false", placeholder: "-----BEGIN CERTIFICATE-----" });
    ca.value = c.ca;
    openDialog("Company account", [
      field("Name", "name", { value: c.name, maxlength: 40, autocomplete: "off", placeholder: "Example Ltd", title: "On the button to sign in" }),
      field("Provider address", "issuer", { value: c.issuer, type: "url", autocomplete: "off", placeholder: "https://login.example.com/realms/staff", title: "What the provider calls issuer" }),
      field("Client ID", "client_id", { value: c.client_id, autocomplete: "off" }),
      field("Client secret", "client_secret", { type: "password", autocomplete: "new-password", required: false, placeholder: c.secret_set ? "Unchanged" : "" }),
      address, muted("Add this redirect address to the client at the provider, exactly as it is:"), redirect,
      field("Claim with groups", "claim", { value: c.claim, autocomplete: "off" }),
      field("Scopes", "scopes", { value: c.scopes, autocomplete: "off", required: false }),
      field("Sessions last", "session_hours", { value: c.session_hours, type: "number", min: 1, max: 12 }, "hours"),
      select("Signing in", "enabled", [["on", "On"], ["", "Off"]], c.enabled ? "on" : ""),
      h("label", {}, h("span", {}, "Own authority"), ca), muted("Only if the certificate of the provider comes from an authority of the company."),
      muted("Sessions opened with a company account end when this is saved, except yours."),
    ], "Save", async (f) => {
      const text = (n) => f.get(n).trim();
      await save({ name: text("name"), issuer: text("issuer"), client_id: text("client_id"), client_secret: f.get("client_secret") || (config?.secret_set ? null : ""),
        address: text("address"), claim: text("claim"), scopes: text("scopes"), session_hours: Number(f.get("session_hours")), enabled: f.get("enabled") === "on", ca: text("ca") });
    }, { wide: true });
  };

  const remove = () => ask("Remove the company account", "Nobody can sign in with it. The users it created stay without a way in; the linked ones keep their password.", "Remove", async () => { await api("/oidc", { method: "DELETE" }); checked = null; await load(); });

  const check = btn("Check", () => {
    check.disabled = true;
    attempt(api("/oidc/check", { method: "POST", body: body({}) }).then((steps) => { checked = steps; return load(); })).finally(() => { check.disabled = false; });
  });

  const rules = rulesPanel(S, { get: () => config.rules, save: (rules) => save({ rules }), group: "Exactly as the provider sends it", from: "a company account", empty: "Without rules nobody gets in, except the users that linked their account." });
  const line = (k, v) => h("div", {}, h("dt", {}, k), h("dd", {}, v));

  function draw({ damaged, problem }) {
    const c = config;
    title.textContent = c ? `${c.name}, ${c.enabled ? "on" : "off"}` : "People sign in with the account they already have at the company";
    tools.replaceChildren(...(c ? [check, btn("Settings", settings), menuButton(() => [{ label: "Remove…", icon: "trash", danger: true, run: remove }])] : [btn("Set up", settings, "primary")]));
    const warnings = [
      ...(damaged ? ["The file with the settings cannot be read, so nobody can sign in with the company account. Set it up again."] : []),
      ...(c && c.address !== location.origin ? [`You are using another address: the company account only works at ${c.address}.`] : []),
      ...(problem ? [`Last failed sign-in, ${date(problem.at)}: ${problem.text}.`] : []),
    ];
    notes.replaceChildren(...warnings.map((w) => h("li", {}, w)));
    if (!c) {
      out.replaceChildren(h("div", { class: "missing" }, h("h2", {}, "Not set up"),
        h("p", {}, "It works with any OpenID Connect provider. Register a web application there: it gives you the client ID and the secret, and asks for the redirect address that Settings shows."),
        h("p", {}, "Passwords go on working, and at least one administrator always keeps one, so that a failure of the provider locks nobody out.")));
      return;
    }
    out.replaceChildren(
      ...(checked ? [h("div", { class: "bar" }, h("h2", {}, "Check")), h("div", { class: "rules", role: "status" }, checked.map((s) => h("div", {}, h("h2", {}, s.name), state(...STATES[s.state]), h("span", { class: "grow" }, s.text))))] : []),
      h("section", { class: "panel" }, h("dl", {}, line("Provider address", c.issuer), line("Client ID", c.client_id), line("Client secret", c.secret_set ? "Set" : "None"),
        line("Redirect address", c.redirect), line("Claim with groups", c.claim), line("Sessions last", `${c.session_hours} h`))),
      ...rules.el,
      h("div", { class: "bar" }, h("h2", {}, "Second factor")),
      muted("The provider asks for its own. If somebody turned on the second factor here, it is asked for too, also after the company account."));
    rules.set(c.rules);
  }
  let first = true;
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Company account"), title), tools), notes, out],
    async update() { if (first) { first = false; await load(); } },
  };
}
