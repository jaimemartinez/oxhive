// The second copy far away: another server or S3-compatible storage. And the other side: the
// servers that keep their backups in this one.

import { api, ask, attempt, btn, bytes, date, field, h, openDialog, plural, redraw, run, select } from "./lib.js";
import { keepFields, keepText, readKeep } from "./retain.js";

const CODE = "oxhive-copies:";
/** What somebody pasted from the other server, or null. */
function decode(text) {
  try {
    return JSON.parse(atob(text.trim().replace(/\s+/g, "").slice(CODE.length)));
  } catch { return null; }
}

const area = (label, name, props = {}) => h("label", {}, h("span", {}, label), h("textarea", { name, rows: 3, spellcheck: "false", autocomplete: "off", ...props }));

/** What was seen that the key can do there, and what that means. */
export const powers = (p) => (p.deletes
  ? "This key can delete what is there. Whoever took over this server could delete the copies too, unless the storage locks its objects"
  // In most storages the right to write is also that of writing over what there is.
  : p.replaces ? "This key cannot delete, but it can write over what is there. Whoever took over this server could spoil the copies, unless the storage keeps the versions of its objects"
  : "This key can only add. Whoever took over this server could not delete or change the copies that are already there");

/** The least that the server accepts, in MiB/s: 128 KiB/s. */
const LEAST = 0.125;

const kib = (f, name) => (f.get(name) ? Math.round(Number(f.get(name)) * 1024) : null);

/** Chooses or changes the place. `done` gets whether there is a repository there already. */
export function choosePlace(S, now, done) {
  const far = now?.far;
  const kind = select("Where", "kind", [["code", "Another Oxhive server"], ["s3", "S3-compatible storage"]], far ? "s3" : "code");
  const code = h("div", { class: "fields inner" },
    h("p", {}, "On the other server, open Backups, \"From other servers\", and add this one. It gives a code to paste here."),
    area("Code", "code", { rows: 5 }));
  const s3 = h("div", { class: "fields inner" },
    field("Address", "url", { type: "url", required: false, placeholder: "https://s3.example.com", value: far?.url ?? "" }),
    field("Bucket", "bucket", { required: false, value: far?.bucket ?? "", autocomplete: "off" }),
    field("Folder in the bucket", "folder", { required: false, value: far?.folder ?? S.name ?? "", autocomplete: "off" }),
    field("Region", "region", { required: false, value: far?.region ?? "us-east-1", autocomplete: "off" }),
    field("Key", "key", { required: false, autocomplete: "off", placeholder: far ? "The one it has" : "" }),
    field("Secret", "secret", { type: "password", required: false, autocomplete: "new-password", placeholder: far ? "The one it has" : "" }),
    h("p", { class: "muted" }, "Better a key that can read and add but not delete. What it can really do is tried before it is accepted."),
    h("details", {}, h("summary", {}, "Certificate of its own"), area("In PEM, if no known authority signed it", "ca")));
  const turn = () => { const v = kind.querySelector("select").value; code.hidden = v !== "code"; s3.hidden = v === "code"; };
  kind.addEventListener("change", turn);
  turn();
  const forever = select("Copies of what is deleted here", "stay", [["", "Stay there for ever"], ["rule", "Stay as this rule says"]], far?.keep ? "rule" : "");
  const rule = h("div", { class: "fields inner", hidden: !far?.keep }, keepFields(far?.keep ?? { last: 7, weekly: 8, monthly: 12 }),
    h("p", { class: "muted" }, "Only of the machines of this node, only automatic ones, and only with a key that can delete. Nothing goes while a machine looks attacked."));
  forever.addEventListener("change", (e) => { rule.hidden = !e.target.value; });
  const low = h("p", { class: "muted", role: "status", hidden: true }, `The least is ${LEAST} MiB/s, which is 128 KiB/s. A copy needs about 30 KiB/s to go on (a calculation, not a measure), and the rest is margin.`);
  const slow = (e) => { low.hidden = !e.target.value || Number(e.target.value) >= LEAST; };
  const speed = (label, name, now) => field(label, name, { type: "number", oninput: slow, min: LEAST, max: 100000, step: "any", required: false, placeholder: "No limit", value: now ? now / 1024 : "" }, "MiB/s");
  openDialog("Copy the backups far away", [kind, code, s3,
    speed("Send at most", "limit", far?.limit),
    h("p", { class: "muted" }, "Only of the copies that go there. What comes back, as when a machine is restored, goes as fast as it can."),
    h("details", { open: Boolean(far?.limit_back) }, h("summary", {}, "Slow down what comes back too"), speed("Read at most", "limit_back", far?.limit_back),
      h("p", { class: "muted" }, "For a line that others need more than you need the machine back soon.")), low,
    forever, rule,
    h("details", {}, h("summary", {}, "There are already copies of this server there"),
      field("Their passphrase or recovery key", "opens", { required: false, type: "password", autocomplete: "off" })),
    h("p", { class: "muted" }, "Everything is encrypted here before it leaves. If the network breaks, the copy goes on later from where it was."),
  ], "Try it and use it", async (f) => {
    let at;
    if (f.get("kind") === "code") {
      at = decode(f.get("code"));
      if (!at) throw new Error(f.get("code").trim() ? "That is not a whole code: copy it again" : "Paste the code first");
    } else at = Object.fromEntries(["url", "bucket", "folder", "region", "key", "secret", "ca"].map((k) => [k, f.get(k) || null]));
    const r = await api("/backups/copy/place", { method: "PUT", body: { ...at, folder: at.folder ?? "", limit: kib(f, "limit"), limit_back: kib(f, "limit_back"), opens: f.get("opens") || null, keep: f.get("stay") ? readKeep(f) : null } });
    setTimeout(() => done(r));
  }, { wide: true });
}

/** Two choices, because a drive needs options of the server and a place far away does not. */
export const chooseKind = (S, drive, done) => openDialog("Keep a second copy", [
  h("p", {}, "The first copy is in this node. A second one is what remains after a fire, a theft or an attacker with all the permissions here."),
  h("p", { class: "muted" }, "Far away: in another Oxhive server or in S3-compatible storage, encrypted before it leaves. On another drive: faster, and lost with this building."),
  btn("On another drive…", (e) => { e.target.closest("dialog").close(); drive(); }, "plain"),
], "Far away…", () => { setTimeout(() => choosePlace(S, null, done)); });

export const leavePlace = (copy) => ask("Stop copying there", `No more backups are copied to ${copy.location}. Nothing is deleted there, and this node keeps the passphrase in case you go back.`, "Stop copying",
  () => run("/backups/copy/place", { method: "DELETE" }));

/** One line about a place far away. */
export const placeText = (far) => [powers(far), far.limit ? `Sending at most ${bytes(far.limit * 1024)}/s` : "", far.limit_back ? `Reading back at most ${bytes(far.limit_back * 1024)}/s` : "", far.keep ? `Keeping ${keepText(far.keep)} of what is deleted here` : ""].filter(Boolean).join(". ");

// ---- The other side ----

/** A row of the page of backups, and what it opens. It asks on its own, because only administrators may. */
export function received(S, row) {
  const at = h("div", {});
  let last = "", again = 0;
  const load = async () => {
    const v = await api("/backups/received").catch(() => null);
    // Its program starts when the first key is made, and that takes a moment.
    clearTimeout(again);
    if (at.isConnected && v?.items.length && !v.answers) again = setTimeout(load, 3000);
    const now = JSON.stringify(v);
    if (!v || now === last) return;
    last = now;
    const n = v.items.length;
    const line = row("From other servers", !n ? "None. This node can keep the encrypted copies of others" : v.answers ? `${plural(n, "server")} can send copies here`
      : v.starting ? h("span", { class: "state busy" }, "The program that receives the copies is starting")
      : h("span", { class: "state failed" }, `${plural(n, "server")} cannot send copies: the program that receives them (oxhive-far) is not running`),
    n > 0 && btn("Keys…", () => senders(v, load), "plain"), n > 0 && h("a", { class: "btn plain", href: "#/backups/sites" }, "Machines"), btn("Add…", () => addSender(v, load), "plain"));
    redraw(at, [...line.childNodes]);
  };
  load();
  return { el: at, load };
}

export function addSender(v, changed) {
  openDialog("Keep the copies of another server", [
    field("Name of that server", "name", { pattern: "[a-z0-9][a-z0-9-]{2,62}", placeholder: "office", title: "From 3 to 63 lowercase letters without accents, digits and hyphens", autocomplete: "off" }),
    field("Name or address by which it finds this node", "address", { value: v.address?.name ?? location.hostname, autocomplete: "off" }),
    field("Port", "port", { type: "number", min: 1, max: 65535, value: v.address?.port ?? 8190 }),
    field("It can take at most", "most", { type: "number", min: 1, required: false, placeholder: "No limit" }, "GiB"),
    h("label", { class: "check" }, h("input", { type: "checkbox", name: "deletes" }), h("span", {}, "It can delete old copies")),
    h("p", { class: "muted" }, "Without that, whoever takes over that server cannot destroy what is already here, and old copies are deleted from this side. What arrives is encrypted: this node cannot read it."),
  ], "Make the code", async (f) => {
    const { code } = await api("/backups/received", { method: "POST", body: { name: f.get("name"), address: f.get("address"), port: Number(f.get("port")), most_gib: f.get("most") ? Number(f.get("most")) : null, deletes: f.has("deletes") } });
    changed();
    setTimeout(() => openDialog("Paste this in the other server", [
      h("p", {}, "There, open Backups and set up its second copy in another Oxhive server. The code is not shown again. Whoever has it can add backups here."),
      h("pre", { class: "secret code" }, code),
      navigator.clipboard && btn("Copy", (e) => navigator.clipboard.writeText(code).then(() => { e.target.textContent = "Copied"; }), "plain"),
      h("p", { class: "muted" }, `The other server has to be able to reach port ${f.get("port")} of this node.`),
    ], "Done", () => {}, { wide: true, only: true }));
  });
}

function senders(v, changed) {
  const { dlg } = openDialog("From other servers", h("ul", { class: "rows" }, v.items.map((k) => h("li", { class: "line" },
    h("div", { class: "grow" }, h("b", {}, k.name), h("p", { class: "muted" }, `${plural(k.backups, "backup")}${k.last ? `, the last one on ${date(k.last)}` : ""}. ${k.deletes ? "It can delete" : "It can only add"}${k.most_gib ? `, up to ${k.most_gib} GiB` : ""}`)),
    btn("Stop accepting…", () => { dlg.close(); ask(`Stop accepting copies of ${k.name}`, "Its key stops working now. The copies that are already here stay.", "Stop accepting", () => attempt(run(`/backups/received/${k.key}`, { method: "DELETE" }).then(changed))); }, "plain")))), "Close", () => {}, { only: true });
}
