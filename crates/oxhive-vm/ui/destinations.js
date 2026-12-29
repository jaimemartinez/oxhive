// Who is told of the alerts: added from here by an administrator who proves that it is them, or written in the file
// of the node, which is only shown.

import { api, ask, btn, changed, field, h, openDialog, run, select } from "./lib.js";
import { everywhere, me } from "./users.js";
import { RESTART, copyButton, guide, onLinux } from "./steps.js";
import { proving, usableHere } from "./passkeys.js";
import { SERVICES, chatForm } from "./chats.js";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const url = (S, d, more = "") => `${S.base}/alerts/destinations/${encodeURIComponent(d.name)}${more}`;
/** From the page only at the node itself, and only by whoever may decide about everybody. */
const mayAdd = (S) => !S.base && S.alerts.data?.from_page && me().rules;

/** It waits to see it arrive: that it is on its way is not that it works. */
export const tryIt = (S, d) => openDialog(`Try ${d.name}`, h("p", {}, `A test message is sent to ${d.target}. This waits until it arrives.`), "Try it", async () => {
  const seen = async () => { const a = await api(`${S.base}/alerts`); return a.data?.destinations.find((x) => x.name === d.name); };
  const before = await seen();
  await run(url(S, d, "/test"), { method: "POST" });
  try {
    for (let i = 0; i < 40; i++) {
      const now = await seen();
      if (!now) throw new Error("That destination is no longer there");
      if (now.error && now.error_at !== before?.error_at) throw new Error(`It did not arrive: ${now.error}. It is tried again by itself.`);
      if (now.last_sent !== before?.last_sent) return;
      await sleep(1000);
    }
    throw new Error("There is no answer yet. How it ends will be in the list.");
  } finally { changed(); }
});

export const removeDestination = (S, d) => ask(`Remove ${d.name}`, `No more alerts are sent to ${d.target}, not even those that were waiting. Its secret is deleted.`, "Remove", async () => {
  try { await api(url(S, d), { method: "DELETE" }); } finally { changed(); }
});
export const removable = (S, d) => d.page && mayAdd(S);

/** Where it was written, which decides where it is changed. */
export const origin = (d) => (d.page === undefined ? null : h("small", {}, d.page ? "Added from this page" : "Written in the file of the node"));

const newSecret = () => `whsec_${btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(24))))}`;

/** What stops them, in words, or nothing. */
const why = () => (me().managed ? "Your account is of the company, and this node cannot know whether it has a second factor. An administrator with a password and a second factor here has to do it."
  : !me().second_factor ? "Whoever adds a destination receives what goes wrong here, and makes this node connect to it. So it asks for a second factor, and you have none yet." : "");

export async function tell(S) {
  if (!mayAdd(S)) return byFile(S);
  const file = btn("Write it in the file of the node instead…", () => { d.dlg.close(); byFile(S); }, "plain");
  let d;
  if (why()) {
    d = openDialog("Send the alerts to somebody", [h("p", {}, why()), !me().managed && h("p", {}, h("a", { href: "#/account", onclick: () => d.dlg.close() }, "Turn it on in your account")), h("div", {}, file)], "Close", () => {}, { only: true });
    return d;
  }
  const mine = await api("/account/passkeys"), keys = proving(me, () => usableHere(mine)), secret = newSecret();
  const kind = select("By", "kind", [["email", "Mail"], ...SERVICES, ["webhook", "A program of yours (webhook)"]], "email"), chat = chatForm();
  const mail = h("fieldset", {},
    h("p", { class: "muted" }, "It goes through a mail server of yours, always encrypted."),
    field("Sent to", "to", { placeholder: "admins@example.com", autocomplete: "off", title: "One or more, with commas between them" }),
    field("Sent from", "from", { placeholder: "oxhive@example.com", autocomplete: "off" }),
    field("Mail server", "server", { placeholder: "smtp.example.com", autocomplete: "off", spellcheck: "false" }),
    select("Encryption", "tls", [["implicit", "From the start, port 465"], ["starttls", "STARTTLS, port 587"]], "implicit"),
    field("Another port", "port", { type: "number", min: 1, max: 65535, required: false, placeholder: "Only if it is not the usual one" }),
    field("User of the server", "user", { required: false, autocomplete: "off", spellcheck: "false" }),
    field("Password of the server", "mail_password", { type: "password", required: false, autocomplete: "new-password" }));
  const hook = h("fieldset", {},
    h("p", { class: "muted" }, "The address of a program of yours that receives each alert."),
    field("Address", "url", { type: "url", placeholder: "https://hooks.example.com/oxhive", autocomplete: "off", spellcheck: "false" }),
    field("Secret", "secret", { value: secret, minlength: 16, maxlength: 200, autocomplete: "off", spellcheck: "false" }),
    h("p", { class: "muted" }, "The messages are signed with it, so that your program knows that they come from here. Copy it now: it is not shown again. ", copyButton(() => hook.querySelector('[name="secret"]').value)));
  const show = () => {
    const by = kind.querySelector("select").value;
    // A field that is off is neither asked for nor sent.
    for (const [part, on] of [[mail, by === "email"], [hook, by === "webhook"]]) { part.hidden = !on; part.disabled = !on; }
    chat.show(by);
  };
  kind.addEventListener("change", show);
  show();
  d = openDialog("Send the alerts to somebody", [
    field("Name", "name", { pattern: "[a-z0-9\\-]{1,32}", maxlength: 32, placeholder: "admins", autocomplete: "off", title: "Lowercase letters, digits and '-'" }), kind, mail, chat.box, hook,
    h("label", { class: "check" }, h("input", { type: "checkbox", name: "inside" }), h("span", {}, "It is this node or a server inside my network")),
    h("p", { class: "muted" }, "Without this, an address of the node or of a private network is refused: it could be used to reach what is not open to others."),
    h("fieldset", {}, field("Your current password", "password", { type: "password", autocomplete: "current-password" }), keys.proof()),
    h("div", {}, file),
  ], "Add", async (f) => {
    const text = (n) => f.get(n)?.trim() ?? "", inside = f.has("inside"), common = { name: text("name"), inside };
    let destination;
    if (f.get("kind") === "email") {
      const user = text("user"), password = f.get("mail_password");
      if (Boolean(user) !== Boolean(password)) throw new Error("The user and the password of the mail server go together");
      destination = { kind: "email", ...common, server: text("server"), port: text("port") ? Number(text("port")) : null, tls: f.get("tls"), from: text("from"), to: text("to").split(",").map((t) => t.trim()).filter(Boolean), user: user || null, password: password || null };
    } else if (f.get("kind") !== "webhook") {
      destination = { kind: "chat", ...common, ...chat.read(f, inside) };
    } else {
      // Before a code is spent on it.
      if (!inside && !/^https:/i.test(text("url"))) throw new Error("Use https://, or accept that the address is inside your network");
      destination = { kind: "webhook", ...common, url: text("url"), secret: text("secret") };
    }
    const proof = await keys.prove(f);
    try { await api("/alerts/destinations", { method: "POST", body: { destination, proof } }); } catch (e) {
      const code = d.form.querySelector('[name="code"]');
      if (code) code.value = "";
      throw e;
    } finally { changed(); }
  });
  return d;
}

/** For another node, for a version that does not take them from here, and for whoever prefers it. */
export const byFile = (S) => guide("Send the alerts to somebody", ["Mail goes through a server of yours. A webhook is the address of a program of yours that receives each alert, signed.", S.base && me().rules ? "On the page of that node itself, an administrator can add it without touching any file." : null].filter(Boolean),
  [["By", "kind", "email", [["email", "Mail"], ["webhook", "Webhook"]]], ["Name", "name", "admins"], ["Sent to", "to", "admins@example.com", { placeholder: "admins@example.com or https://…" }], ["Mail server", "server", "smtp.example.com", { placeholder: "Only for mail" }]],
  ({ kind, name, to, server }) => {
    const linux = onLinux(S), file = S.alerts.data?.config_file ?? (linux ? "/etc/oxhive/watch.toml" : "watch.toml"), q = (t) => JSON.stringify(t), secret = `${name.replace(/[^A-Za-z0-9._-]/g, "-")}.secret`, folder = file.replace(/[^\\/]*$/, "");
    const text = kind === "email" ? `[[email]]\nname = ${q(name)}\nserver = ${q(server)}\ntls = "implicit"   # port 465; "starttls" uses 587\nfrom = ${q(`Oxhive <${to.split(",")[0].trim()}>`)}\nto = [${to.split(",").map((t) => q(t.trim())).join(", ")}]\nuser = ${q(to.split(",")[0].trim())}\npassword_file = ${q(secret)}`
      : `[[webhooks]]\nname = ${q(name)}\nurl = ${q(/^https?:/.test(to) ? to : "https://hooks.example.com/oxhive")}\nsecret_file = ${q(secret)}`;
    const what = kind === "email" ? "the password of that account" : "a secret of at least 16 characters, with which the messages are signed";
    return [["Add these lines to the file of the alerts.", linux ? `sudoedit ${file}` : `notepad ${q(file)}`, text], [`Write ${what} in the file ${secret}, next to it.${linux ? "" : " Only your user should be able to read it."}`, linux ? `sudoedit ${folder}${secret}` : null],
      linux && ["Only the service may read both.", `sudo chown root:oxhive ${file} ${folder}${secret} && sudo chmod 640 ${file} ${folder}${secret}`],
      linux ? RESTART : ["Start the alerts again."], ["Come back here: it will be in the list, with a button to try it."]];
  });
