// What people press to sign in with the accounts of their company, in a real browser: the page of Oxhive and that of the
// provider. company.py starts the servers and gives a file with where they are. Each person has a browser of their own.
// A password is never written in the output: what goes wrong is told with the words of the page.
import { execFileSync } from "node:child_process";
import { createHmac } from "node:crypto";
import { readFileSync } from "node:fs";
import { open, say } from "../../../../packaging/trial/page.mjs";

const plan = JSON.parse(readFileSync(process.argv[2], "utf8")), { company, directories } = plan;
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
/** One with nothing in it. Without pictures nor the text of the page: there could be a password in them. */
async function browser() {
  const b = await open();
  b.get = (what) => b.js(`return await (${what})`);
  /** By the name of the field, in the dialog if there is one. */
  b.write = async (name, value) => b.fill(`${(await b.get('Boolean(document.querySelector("dialog[open]"))')) ? "dialog[open] " : ""}[name="${name}"]`, value);
  return b;
}
let failed = 0;
const check = (what, good, detail = "") => { say(good ? "good  " : "FAILED", what, good ? "" : detail); if (!good) failed++; };
/** One that cannot be tried counts as failed, and the next ones go on. */
async function trying(what, f) { try { await f(); } catch (e) { check(what, false, e.message); } }
async function until(what, f, seconds = 30) {
  for (const end = Date.now() + seconds * 1000; Date.now() < end; await wait(250)) { const v = await f().catch(() => null); if (v) return v; }
  throw new Error(`never: ${what}`);
}

/** The code of an authenticator app. Each one works once, so the next is waited for. */
const used = new Map();
async function code(secret) {
  const key = secret.replace(/\s/g, "").toUpperCase();
  let step;
  while ((step = Math.floor(Date.now() / 30000)) <= (used.get(key) ?? 0)) await wait(500);
  used.set(key, step);
  const bits = [...key.replace(/=+$/, "")].map((c) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0")).join("");
  const at = Buffer.alloc(8);
  at.writeBigUInt64BE(BigInt(step));
  const sum = createHmac("sha1", Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)))).update(at).digest(), i = sum.at(-1) & 15;
  return String((sum.readUInt32BE(i) & 0x7fffffff) % 1e6).padStart(6, "0");
}

// ---- What a person does ----

const me = (b) => b.get("fetch('/api/me').then((r) => (r.ok ? r.json() : null)).then((m) => m && { user: m.user, role: m.access.role, managed: m.managed })");
/** It is inside when the page has its menu, and not only when there is a cookie. */
const inside = (b) => until("the page opens", async () => (await b.get("Boolean(document.querySelector('.shell'))")) && me(b));
async function isIn(b, what, user, role) {
  const m = await inside(b).catch(async (e) => ({ error: `${e.message}; the page says: ${await b.get("document.querySelector('.error')?.textContent ?? ''").catch(() => "")}` }));
  check(what, m.user === user && m.role === role, JSON.stringify(m));
}
const error = (b, what, text) => until(what, async () => (await b.get("document.querySelector('.error')?.textContent ?? ''")).includes(text)).then(() => check(what, true));
async function password(b, address, user, pw, place) {
  await b.go(address);
  if (place) await b.write("place", place);
  await b.write("user", user);
  await b.write("password", pw);
  await b.press("Log in");
}
async function leave(b, user) {
  await b.click(`button[aria-label="Account of ${user}"]`);
  await b.press("Log out");
  await b.see("Log in");
}
/** The page of Keycloak. */
async function identify(b, user, pw) {
  await b.fill("#username", user);
  await b.fill("#password", pw);
  await b.click("#kc-login");
}
async function withCompany(b, address = company.address) {
  await b.go(address);
  await b.press(`Sign in with ${company.settings.name}`);
}
const provider = async (method, path, body) => {
  const form = new URLSearchParams({ grant_type: "password", client_id: "admin-cli", username: "root", password: company.root });
  const { access_token } = await (await fetch(`${company.provider}/realms/master/protocol/openid-connect/token`, { method: "POST", body: form })).json();
  const r = await fetch(`${company.provider}/admin/realms/staff${path}`, { method, headers: { authorization: `Bearer ${access_token}`, "content-type": "application/json" }, body: body && JSON.stringify(body) });
  if (!r.ok) throw new Error(`Keycloak: ${method} ${path}: ${r.status}`);
  const t = await r.text();
  return t ? JSON.parse(t) : null;
};
const person = async (n) => (await provider("GET", `/users?exact=true&username=${n}`))[0].id;
const group = async (n) => (await provider("GET", "/groups")).find((g) => g.name === n).id;

async function rule(b, name, role) {
  await b.write("group", name);
  await b.write("role", role);
  await b.write("where", "all");
  await b.press("Create");
  await b.closed();
}

// ---- The provider ----

async function byProvider() {
  say("---- Keycloak ----");
  const { address, admin, people, settings } = company, boss = await browser(), ana = await browser();
  await password(boss, address, "admin", admin);
  await inside(boss);
  await boss.go(`${address}/#/users/company`);
  await boss.press("Set up");
  // Without the authority first, as somebody who forgets it.
  for (const [k, v] of Object.entries(settings)) if (k !== "ca") await boss.write(k, v);
  await boss.press("Save");
  await boss.closed();
  const steps = async () => { await boss.press("Check"); return until("the check answers", async () => { const s = await boss.get("[...document.querySelectorAll('.rules > div')].map((d) => d.innerText.replace(/\\s+/g, ' '))"); return s.length && s; }); };
  const first = await steps();
  check("without its authority the check says that the certificate is not good", first.some((s) => /authority/i.test(s)), first.join(" | "));
  say("       ", first.join("\n        "));
  await boss.press("Settings");
  await boss.write("ca", settings.ca);
  await boss.write("client_secret", settings.client_secret);
  await boss.press("Save");
  await boss.closed();
  const all = await steps();
  check("the check is good with the settings of the page", !all.some((s) => /Wrong/.test(s)), all.join(" | "));
  say("       ", all.join("\n        "));
  for (const [g, r] of [["ops", "operator"], ["staff", "viewer"]]) { await boss.press("New rule"); await rule(boss, g, r); }

  await withCompany(ana);
  await identify(ana, "ana", people.eve);
  await ana.see("Invalid username or password");
  check("a wrong password stays at the provider", !(await ana.get("location.href")).startsWith(address));
  await identify(ana, "ana", people.ana);
  await isIn(ana, "by the group of the ID token", "ana", "operator");
  await ana.go(`${address}/#/account`);
  await ana.see("Your access comes from your groups there");
  check("whoever comes from the company is offered no password, second factor nor passkey", await ana.get("![...document.querySelectorAll('section, .bar')].some((e) => /^(Second factor|Passkeys)/.test(e.innerText) && e.offsetParent)"));
  await leave(ana, "ana");

  await trying("another group", async () => {
    const id = await person("ana");
    await provider("DELETE", `/users/${id}/groups/${await group("ops")}`);
    await provider("PUT", `/users/${id}/groups/${await group("staff")}`);
    await withCompany(ana);
    await isIn(ana, "another group there, and another role the next time", "ana", "viewer");
  });
  await trying("without a rule", async () => {
    const bo = await browser();
    await withCompany(bo);
    await identify(bo, "bo", people.bo);
    await error(bo, "without a rule there is no access", "no access here");
    await bo.close();
  });
  await trying("disabled there", async () => {
    await provider("PUT", `/users/${await person("eve")}`, { enabled: false });
    const eve = await browser();
    await withCompany(eve);
    await identify(eve, "eve", people.eve);
    await eve.see("Account is disabled");
    check("disabled there, does not come back", (await eve.get("location.href")).startsWith(company.provider));
    await eve.close();
  });
  await trying("the second factor of the provider", async () => {
    const cho = await browser();
    await withCompany(cho);
    await identify(cho, "cho", people.cho);
    await cho.click("#mode-manual");
    const secret = await until("the key of the provider", () => cho.get("document.querySelector('#kc-totp-secret-key')?.textContent.trim()"));
    await cho.fill("#totp", await code(secret));
    await cho.fill("#userLabel", "app");
    await cho.click("#saveTOTPBtn");
    await isIn(cho, "setting up the second factor of the provider on the way", "cho", "viewer");
    await cho.close();
    // Without its cookies it is asked for again.
    const again = await browser();
    await withCompany(again);
    await identify(again, "cho", people.cho);
    await again.fill("#otp", await code(secret));
    await again.click("#kc-login");
    await isIn(again, "and with its code the next time", "cho", "viewer");
    await again.close();
  });
  await trying("other keys", async () => {
    const realm = await provider("GET", "");
    await provider("POST", "/components", { name: "newer", providerId: "rsa-generated", providerType: "org.keycloak.keys.KeyProvider", parentId: realm.id,
      config: { priority: ["200"], enabled: ["true"], active: ["true"], algorithm: ["RS256"], keySize: ["2048"] } });
    await leave(ana, "ana");
    await withCompany(ana);
    await isIn(ana, "the provider signs with a new key", "ana", "viewer");
  });

  // The administrator has a password here, and links the account of the company to it.
  let secret;
  await trying("the second factor of here", async () => {
    await boss.passkeys();
    await boss.go(`${address}/#/account`);
    await boss.press("Link");
    await boss.write("password", admin);
    await boss.press("Continue");
    await identify(boss, "boss", people.boss);
    await boss.see("Linked to");
    check("linking the company account to a user of here", true);
    await boss.press("Add passkey");
    await boss.write("name", "laptop");
    await boss.write("password", admin);
    await boss.press("Continue");
    await boss.closed();
    await boss.see("laptop");
    await boss.press("Turn on");
    await boss.write("with", "app");
    await boss.write("password", admin);
    await boss.press("Continue");
    secret = await until("the key", () => boss.get("document.querySelector('dialog pre.secret')?.textContent"));
    await boss.write("code", await code(secret));
    await boss.press("Turn on");
    await boss.press("I have saved it");
    await boss.closed();
    await leave(boss, "admin");
    await withCompany(boss);
    await boss.see("Your user also has a second factor here");
    check("the second factor of here is asked for after the company account", !(await me(boss)));
    await boss.write("code", "000000");
    await boss.press("Continue");
    await until("a wrong code is told", async () => await boss.get("document.querySelector('.error')?.textContent"));
    check("a wrong code does not let in", !(await me(boss)));
    await boss.write("code", await code(secret));
    await boss.press("Continue");
    await isIn(boss, "the company account and a code", "admin", "administrator");
    await leave(boss, "admin");
    await withCompany(boss);
    await boss.press("Use your passkey");
    await isIn(boss, "the company account and a passkey", "admin", "administrator");
    await leave(boss, "admin");
    await boss.press("Log in with a passkey");
    await isIn(boss, "a passkey alone", "admin", "administrator");
  });
  await trying("the provider stops", async () => {
    execFileSync("docker", ["stop", company.container], { stdio: "ignore" });
    const other = await browser();
    // Oxhive looks whether it is there if it has not answered in the last 10 seconds.
    await wait(11000);
    await withCompany(other);
    await error(other, "with the provider stopped it is said", "not available now");
    check("whoever was in goes on", (await me(ana))?.user === "ana");
    // A computer that has none of their passkeys. Without this the browser waits for somebody who presses in a window of its own.
    await other.passkeys();
    await password(other, address, "admin", admin);
    if (secret) {
      await other.see("Code");
      await until("the browser says that it has no passkey", () => other.get("[...document.querySelectorAll('button')].some((e) => e.textContent.trim() === 'Use your passkey' && !e.disabled)"));
      await other.write("code", await code(secret));
      await other.press("Log in");
    }
    await isIn(other, "and the administrator comes in with the password", "admin", "administrator");
    await other.close();
    execFileSync("docker", ["start", company.container], { stdio: "ignore" });
    await until("the provider is back", async () => (await fetch(`${settings.issuer}/.well-known/openid-configuration`)).ok, 180);
    await leave(ana, "ana");
    // It answers from a moment after a failure on.
    await until("signing in again", async () => { await withCompany(ana); await wait(1500); return (await me(ana)) || (await ana.get("location.href")).startsWith(company.provider); }, 60);
    if (!(await me(ana))) await identify(ana, "ana", people.ana);
    await isIn(ana, "it comes back, and so do they", "ana", "viewer");
  });
  await Promise.all([boss, ana].map((b) => b.close()));
}

// ---- The directories ----

async function byDirectory({ address, admin, people, settings }) {
  say(`---- ${settings.name} ----`);
  const boss = await browser(), ana = await browser();
  await password(boss, address, "admin", admin);
  await inside(boss);
  await boss.go(`${address}/#/users/directory`);
  await boss.press("Set up");
  await boss.write("kind", settings.kind);
  for (const [k, v] of Object.entries(settings)) if (k !== "kind") await boss.write(k, v);
  await boss.press("Save");
  await boss.closed();
  await boss.press("Check…");
  await boss.write("person", "ana");
  await boss.press("Check");
  await boss.closed();
  await boss.see("They would get");
  // The group that the check found, with its own button.
  const at = "[...document.querySelectorAll('.found')].findIndex((e) => /^cn=ops,/i.test(e.innerText))";
  await boss.get(`document.querySelectorAll('.found')[${at}].querySelector('button').id = 'of-ops'`);
  await boss.click("#of-ops");
  await boss.write("role", "operator");
  await boss.write("where", "all");
  await boss.press("Create");
  await boss.closed();
  check(`${settings.name}: set up, checked and given a rule from the page`, true);

  await password(ana, address, "ana", people.eve, "directory");
  await until("a wrong password is told", () => ana.get("document.querySelector('.error')?.textContent"));
  check(`${settings.name}: a wrong password does not let in`, !(await me(ana)));
  await password(ana, address, "ana", people.ana, "directory");
  await isIn(ana, `${settings.name}: with the password of the directory`, "ana", "operator");
  await ana.go(`${address}/#/account`);
  await ana.see("Your access comes from your groups there");
  check(`${settings.name}: no second factor nor passkey is offered to somebody of the directory`, await ana.get("![...document.querySelectorAll('section, .bar')].some((e) => /^(Second factor|Passkeys)/.test(e.innerText) && e.offsetParent)"));
  const asks = (path, body) => ana.get(`fetch(${JSON.stringify(`/api${path}`)}, { method: "POST", headers: { "content-type": "application/json", "x-oxhive": "1" }, body: ${JSON.stringify(JSON.stringify(body))} }).then((r) => r.status)`);
  const said = [await asks("/account/totp", { password: people.ana }), await asks("/account/passkeys", { password: people.ana, code: "" })];
  check(`${settings.name}: nor does the server take one`, said.every((s) => s >= 400 && s < 500), said.join());
  // The administrator of here has both, and the directory changes nothing of it.
  await boss.passkeys();
  await boss.go(`${address}/#/account`);
  await boss.press("Add passkey");
  await boss.write("name", "laptop");
  await boss.write("password", admin);
  await boss.press("Continue");
  await boss.closed();
  await boss.press("Turn on");
  await boss.write("with", "passkeys");
  await boss.write("password", admin);
  await boss.press("Continue");
  await boss.press("I have saved it");
  await leave(boss, "admin");
  await password(boss, address, "admin", admin, "");
  await isIn(boss, `${settings.name}: beside it, the password of here and a passkey`, "admin", "administrator");
  await Promise.all([boss, ana].map((b) => b.close()));
}

await trying("Keycloak, to the end", byProvider);
for (const d of directories) await trying(`${d.settings.name}, to the end`, () => byDirectory(d));
say(failed ? `${failed} failed in the page` : "Everything good in the page");
process.exit(failed ? 1 : 0);
