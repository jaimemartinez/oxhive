// Passkeys: the key of a device that signs for one name of this server and no other. Here is what
// goes to and comes from the browser, the button of the login page and the ones of one's own account.

import { api, btn, date, field, h, openDialog } from "./lib.js";
import { table } from "./widgets.js";

const WHERE = "Passkeys work only over HTTPS and at a name, not at an address like 192.0.2.1.";
/** Browsers give them only to a name, and over HTTPS or on this same computer. */
export const possible = () => window.isSecureContext && "PublicKeyCredential" in window && !/^[\d.]+$|:/.test(location.hostname);

const text = (buffer) => btoa(String.fromCharCode(...new Uint8Array(buffer))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const bytes = (t) => Uint8Array.from(atob(t.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
const known = (ids) => ids.map((id) => ({ type: "public-key", id: bytes(id) }));
const TIME = 120000;

/** The browser does not say whether it was cancelled or there was none. */
const said = (e, doing) => new Error(e.name === "InvalidStateError" ? "That device already has a passkey of yours for this server"
  : e.name === "NotAllowedError" ? `The passkey was not ${doing}: it was cancelled${doing === "used" ? ", the time ran out, or this device has none for this server" : " or the time ran out"}`
    : e.name === "SecurityError" ? `The browser does not allow passkeys here. ${WHERE}` : `The passkey was not ${doing}: ${e.message}`);

/** Asks for a passkey with what the server gave. Without `ids` the person chooses one, and the device checks who is there. */
export async function usePasskey(o) {
  let c;
  try {
    c = await navigator.credentials.get({ publicKey: { challenge: bytes(o.challenge), rpId: o.at, allowCredentials: known(o.ids), userVerification: o.ids.length ? "preferred" : "required", timeout: TIME } });
  } catch (e) { throw said(e, "used"); }
  const r = c.response;
  return { id: text(c.rawId), client_data: text(r.clientDataJSON), authenticator_data: text(r.authenticatorData), signature: text(r.signature), user_handle: r.userHandle?.byteLength ? text(r.userHandle) : null };
}

export async function newPasskey(o, name) {
  let c;
  try {
    c = await navigator.credentials.create({ publicKey: {
      challenge: bytes(o.challenge), rp: { id: o.at, name: "Oxhive" }, user: { id: bytes(o.user.id), name: o.user.name, displayName: o.user.name },
      pubKeyCredParams: [-7, -8, -257].map((alg) => ({ type: "public-key", alg })), excludeCredentials: known(o.ids),
      authenticatorSelection: { residentKey: "preferred", userVerification: "preferred" }, attestation: "none", timeout: TIME } });
  } catch (e) { throw said(e, "added"); }
  const r = c.response, key = r.getPublicKey?.();
  if (!key) throw new Error("This browser cannot add passkeys that this server accepts: use a newer one");
  return { name, client_data: text(r.clientDataJSON), authenticator_data: text(r.getAuthenticatorData()), public_key: text(key) };
}

/** The button of the login page. It is there for everybody: the server does not say who has one. Returns it. */
export function passkeyLogin(form, error, entered) {
  if (!possible()) return null;
  const go = btn("Log in with a passkey", async () => {
    go.disabled = true;
    error.textContent = "";
    try {
      await api("/login/passkey", { method: "PUT", body: await usePasskey(await api("/login/passkey", { method: "POST" })) });
      await entered();
    } catch (e) { error.textContent = e.message; }
    go.disabled = false;
  });
  const alone = h("div", { class: "company" }, go);
  form.append(alone);
  return alone;
}

/** After the password: a button that asks for a passkey and hands it to `send`. */
export function passkeySecond(options, send, error) {
  const go = btn("Use your passkey", async () => {
    go.disabled = true;
    error.textContent = "";
    try { await send(await usePasskey(await options())); } catch (e) { error.textContent = e.message; }
    go.disabled = false;
  });
  return go;
}

/** What a dialog asks of whoever has a second factor, before something that a session left open is not enough for. */
export const secondStep = (who) => ({
  fields: who.second_factor ? [field("Code", "code", { required: !possible(), autocomplete: "one-time-code", maxlength: 24, title: "From your authenticator, or a recovery code" }), possible() && h("p", { class: "muted" }, "Leave the code empty to use one of your passkeys.")] : [],
  async prove(f) {
    const code = (f.get("code") ?? "").trim();
    if (!who.second_factor || code) return { code };
    const options = await api("/account/second-factor", { method: "POST" });
    if (!options) throw new Error("You have no passkey for this address: write a code");
    return { passkey: await usePasskey(options) };
  },
});

// ---- My account ----

const password = () => field("Current password", "password", { type: "password", autocomplete: "current-password" });

/** Of those that `/account/passkeys` gives. */
export const usableHere = (mine) => (possible() && mine.possible ? mine.items.filter((k) => k.here) : []);

/** What a dialog asks besides the password when there is a second factor, and what is sent. */
export const proving = (me, here) => ({
  proof() {
    if (!me().second_factor) return [];
    const any = here().length > 0;
    return [field("Code", "code", { required: !any, autocomplete: "one-time-code", maxlength: 24, title: "From your authenticator, or a recovery code" }),
      any && h("p", { class: "muted" }, "Leave the code empty to use one of your passkeys.")];
  },
  async prove(f) {
    const out = { password: f.get("password"), code: f.get("code") ?? "" };
    return me().second_factor && !out.code.trim() && here().length ? { ...out, passkey: await usePasskey(await api("/account/second-factor", { method: "POST" })) } : out;
  },
});

export function passkeysPanel(me, reload) {
  let mine = { possible: false, items: [] };
  const here = () => usableHere(mine), { proof, prove } = proving(me, here);
  /** Makes them the second factor. One has to be used now, so that nobody is left out by one that does not work. */
  const require = async (f) => (await api("/account/second-factor", { method: "PUT", body: { password: f.get("password"), passkey: await usePasskey(await api("/account/second-factor", { method: "POST" })) } })).recovery;

  const add = () => openDialog("Add a passkey", [
    h("p", {}, "This device, a phone or a security key will let you in at ", h("strong", {}, location.hostname), ", without your password if it checks that it is you."),
    field("Name", "name", { maxlength: 40, placeholder: "Work laptop", autocomplete: "off" }), password(), proof(),
  ], "Continue", async (f) => {
    const name = f.get("name").trim();
    // Once the device has made it, there is no way to take it back.
    if (!name) throw new Error("Give the passkey a name");
    const options = await api("/account/passkeys", { method: "POST", body: await prove(f) });
    await api("/account/passkeys", { method: "PUT", body: await newPasskey(options, name) });
    await reload();
  });
  const remove = (k) => openDialog(`Remove ${k.name}`, [
    h("p", {}, "It no longer lets you in. Delete it on the device too, where it would still be offered."), password(),
  ], "Remove", async (f) => { await api(`/account/passkeys/${k.id}`, { method: "DELETE", body: { password: f.get("password") } }); await reload(); }, { danger: true });

  const list = table({
    label: "Passkeys", id: (k) => k.id, sort: "name",
    columns: [
      { id: "name", label: "Name", value: (k) => k.name, sig: (k) => `${k.name} ${k.at} ${k.here}`, cell: (k) => [k.name, !k.here && h("small", {}, `Only at ${k.at}`)] },
      { id: "created", label: "Added", hide: "narrow", value: (k) => k.created, cell: (k) => date(k.created) },
      { id: "used", label: "Last used", value: (k) => k.used ?? 0, cell: (k) => (k.used ? date(k.used) : "Never") },
      { id: "act", label: "", value: () => 0, cell: (k) => btn("Remove…", () => remove(k), "plain") },
    ],
    empty: () => h("p", {}, possible() && mine.possible ? "Log in with your fingerprint, your face or a security key. A page that copies this one gets nothing from it." : WHERE),
  });
  const plus = btn("Add passkey…", add);
  return {
    el: h("section", {}, h("div", { class: "bar" }, h("h2", {}, "Passkeys"), h("span", { class: "grow" }), plus), list.el),
    here, proof, prove, require,
    all: () => mine.items,
    async update() {
      mine = await api("/account/passkeys");
      plus.hidden = !(possible() && mine.possible);
      list.set(mine.items);
    },
  };
}
