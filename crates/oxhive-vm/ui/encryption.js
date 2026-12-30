// Encrypted disks: how a node opens them, its recovery key, and encrypting a machine that exists.

import { api, ask, attempt, btn, date, field, h, openDialog, plural, run, select } from "./lib.js";
import { diskNumber } from "./change.js";
import { everywhere, limitTo, me } from "./users.js";

const LOSE = "Without what opens this node and without the recovery key, the disks are lost: nobody can recover them.";
const WAYS = { tpm: "The TPM of this node", passphrase: "A passphrase", file: "A file" };
const WHAT = {
  tpm: "Its machines start alone after a restart. It protects a drive that is taken out, not the whole server if somebody takes it.",
  passphrase: "After each restart, machines with encrypted disks wait until somebody writes it here. The others start. It protects the whole server while it is off.",
  file: "Its machines start alone if the file is there, for example on a USB drive. Whoever takes the file too can read the disks. It cannot be on the drive where the disks are.",
};

/** One of an older version, or somebody who may not see it, has none of this. Each refusal would be written in the audit log. */
export async function loadEncryption(N) {
  N.encryption = limitTo(N.limit, () => everywhere("administrator")) ? await api(`${N.base}/encryption`).catch(() => null) : null;
}
const ready = (N) => N.encryption?.state === "open";

/** Before a location is removed, what stays in it that anybody can read. */
export const openCopiesIn = (N, location) => {
  const there = (N.encryption?.open_copies ?? []).filter((c) => c.location === location);
  return there.length > 0 && h("div", {}, h("p", {}, h("b", {}, `${there.length === 1 ? "A disk without encryption stays" : `${plural(there.length, "disk")} without encryption stay`} in it.`),
    " It is what an encrypted machine was before, and could not be deleted yet. Whoever has the drive can read it, and once the location is removed Oxhive neither deletes it nor tells about it again. If the drive still works, connect it and wait until it is deleted; if not, destroy it."),
  h("ul", {}, there.map((c) => h("li", {}, `Machine ${c.machine}: ${c.file}`))));
};

export function encryptionSigns(N) {
  const e = N.encryption, sign = (key, level, title, detail) => ({ key: `encryption:${key}`, level, path: "/storage", title, detail, act: { label: "Open storage", href: `${N.link}/storage` } });
  if (!e || !["open", "closed", "lost"].includes(e.state)) return [];
  const n = e.machines.length;
  return [e.state !== "open" && n > 0 && sign("closed", "bad", "The encrypted disks are closed", `${plural(n, "machine")} cannot start until they are opened. ${e.why ?? ""}`),
    n > 0 && e.open_backups.length > 0 && sign("backups", "warn", "The backups of encrypted machines are not encrypted", "Whoever can read their folder can read those disks. It can be changed in Backups."),
    ...(e.open_copies ?? []).map((c) => sign(`copy:${c.file}`, "bad", `Machine ${c.machine} still has its copy without encryption`, `It is encrypted, but what it was before could not be deleted yet: ${c.file}. Oxhive tries again by itself. If its drive is never coming back, treat it as one with the disk open.`)),
    e.behind?.length > 0 && sign("behind", "warn", "Some locations still open with an earlier recovery key", `They get the new one the next time that they are connected: ${e.behind.map((l) => l ?? "Data folder").join(", ")}.`)].filter(Boolean);
}

// ---- The node ----

/** Shown once, and nothing changes until it is typed back. */
const withRecovery = (title, submit, then) => attempt((async () => {
  const { recovery } = await api("/encryption/recovery", { method: "POST" });
  openDialog(title, [
    h("p", {}, "Print it or write it down, and keep it away from this server. It is not shown again."),
    h("pre", { class: "secret" }, recovery),
    field("Type it from your copy", "typed", { autocomplete: "off", spellcheck: "false" }),
    h("p", { class: "muted" }, `${LOSE} It is not the recovery key of the backups. Nothing changes until it matches.`),
  ], submit, (f) => then(f.get("typed")), { wide: true });
})());

function waysField(e) {
  const choice = select("What opens the disks after a restart", "by", Object.entries(WAYS), e.no_tpm ? "passphrase" : "tpm"), about = h("p", { class: "muted" });
  const text = (label, name, props) => field(label, name, { autocomplete: "new-password", maxlength: 1000, ...props });
  const words = h("div", { class: "fields inner" }, text("Passphrase", "passphrase", { type: "password", minlength: 12 }), text("Again", "again", { type: "password" }));
  const file = h("div", { class: "fields inner" }, text("File", "path", { placeholder: "/mnt/usb/oxhive.key", spellcheck: "false" }), h("p", { class: "muted" }, "It is created there, and must not exist yet."));
  const by = choice.querySelector("select");
  const show = () => {
    for (const [el, on] of [[words, by.value === "passphrase"], [file, by.value === "file"]]) { el.hidden = !on; for (const i of el.querySelectorAll("input")) i.disabled = !on; }
    about.textContent = by.value === "tpm" && e.no_tpm ? `This node cannot use it: ${e.no_tpm}` : WHAT[by.value];
    about.className = by.value === "tpm" && e.no_tpm ? "error" : "muted";
  };
  by.addEventListener("change", show);
  show();
  return { els: [choice, about, words, file], read(f) {
    if (f.get("by") === "tpm" && e.no_tpm) throw new Error("Choose another way");
    if (f.get("by") === "passphrase" && f.get("passphrase") !== f.get("again")) throw new Error("The two passphrases are not the same");
    return { by: f.get("by"), ...(f.has("passphrase") ? { passphrase: f.get("passphrase") } : {}), ...(f.has("path") ? { path: f.get("path").trim() } : {}) };
  } };
}
const protects = () => h("ul", { class: "plan" },
  h("li", {}, h("span", {}, "It protects from somebody who takes a drive out or finds one that was thrown away, and from who reads the network drive where the disks are.")),
  h("li", {}, h("span", {}, "It does not protect from who controls this node, nor from somebody inside the machine or on its network.")),
  h("li", {}, h("span", {}, "The names and settings of the machines are not encrypted, nor their TPM, their UEFI variables or the memory that the node writes to its swap.")));
const setUp = (S) => {
  const ways = waysField(S.encryption);
  openDialog("Encrypted disks", [h("p", {}, "This prepares the node. Nothing is encrypted yet: that is chosen in each machine."), protects(), ways.els, h("p", {}, h("b", {}, LOSE))], "Show the recovery key", async (f) => {
    const opens = ways.read(f);
    withRecovery("Recovery key of the disks", "Prepare", async (recovery) => { await api("/encryption", { method: "POST", body: { recovery, opens } }); await loadEncryption(S); });
  }, { wide: true });
};
const secret = (label) => field(label, "secret", { type: "password", autocomplete: "off", maxlength: 1000 });
const openThem = (S) => openDialog("Open the encrypted disks", [h("p", {}, S.encryption.why), secret(S.encryption.by === "passphrase" ? "Passphrase or recovery key" : "Recovery key"),
  h("p", { class: "muted" }, "Machines that start with the node and were waiting for this start then.")], "Open",
async (f) => { await api("/encryption/open", { method: "POST", body: { secret: f.get("secret").trim() } }); await loadEncryption(S); });
const changeWay = (S) => {
  const ways = waysField(S.encryption);
  openDialog("What opens the disks", [h("p", {}, "Machines go on running, and their disks are not touched. The recovery key stays the same."), ways.els], "Change",
    async (f) => { await api("/encryption/opening", { method: "PUT", body: ways.read(f) }); await loadEncryption(S); });
};
const tryKey = (S) => openDialog("Check the recovery key", [h("p", {}, "It is better to find out today that the copy on paper is wrong."), secret("Recovery key")], "Check",
  async (f) => { await api("/encryption/recovery/try", { method: "POST", body: { recovery: f.get("secret").trim() } }); await loadEncryption(S); });
const renew = (S) => ask("Another recovery key", "The one that you have stops opening this node, and each of its locations as soon as it is connected. Copies of a drive that somebody made before still open with it.", "Show the new one",
  () => withRecovery("New recovery key of the disks", "Change", async (recovery) => { await api("/encryption/recovery", { method: "PUT", body: { recovery } }); await loadEncryption(S); }));
const learn = (S) => openDialog("Read a drive of another node", [
  h("p", {}, "For a drive with encrypted disks whose node is lost. Add it as a location first. Nothing is written in it; its disks can then be imported in Images."),
  select("Location", "location", S.storage.filter((l) => l.name && l.ready).map((l) => [l.name, l.name])), secret("Recovery key of that node")], "Read its keys",
async (f) => { await api("/encryption/learn", { method: "POST", body: { location: f.get("location"), recovery: f.get("secret").trim() } }); await loadEncryption(S); });

/** Under the locations. Secrets are only typed at the node that uses them. */
export function encryptionRow(S) {
  const e = S.encryption;
  if (!e) return null;
  const mine = !S.base && me().rules, n = e.machines.length;
  const text = { never: "Not prepared. Whoever has a drive can read the disks in it", closed: "Closed. Machines with encrypted disks cannot start", lost: "Its keys cannot be read",
    open: n ? `Open. ${plural(n, "machine")} with encrypted disks` : "Ready. No machine has encrypted disks yet" }[e.state] ?? "Not known";
  const more = [e.why, e.state === "open" && `${WAYS[e.by] ?? "Something else"} opens them after a restart${e.file ? `: ${e.file}` : ""}.`, e.state === "open" && `The recovery key was last checked on ${date(e.tried)}.`].filter(Boolean).join(" ");
  const tools = !mine ? [] : e.state === "never" ? [btn("Set up…", () => setUp(S), "plain")] : e.state === "closed" ? [btn("Open…", () => openThem(S), "primary")]
    : e.state === "open" ? [btn("How they are opened…", () => changeWay(S), "plain"), btn("Check the recovery key…", () => tryKey(S), "plain"), btn("Another recovery key…", () => renew(S), "plain"),
      S.storage.some((l) => l.name && l.ready) && btn("A drive of another node…", () => learn(S), "plain")].filter(Boolean) : [];
  return h("div", {}, h("h2", {}, "Encrypted disks"), h("span", { class: "grow" }, text, more && h("small", {}, more)), tools.length > 0 && h("span", { class: "line" }, tools));
}

// ---- The machines ----

const NOT_YET = "It will not be able to move to another node, nor be protected by high availability, nor be copied to another site, until a later version.";
const SLOWER = "The processor encrypts everything that is read and written: it makes a very fast drive slower.";
const openBackups = (N) => N.encryption.open_backups.length > 0 && h("label", { class: "check" }, h("input", { type: "checkbox", name: "open", required: true }),
  h("span", {}, "I know that its backups are not encrypted, and that whoever reads their folder can read the disks. It can be changed in Backups"));

/** For the disk of a new machine. Only where the node can already open them. */
export const encryptField = (N) => {
  if (!ready(N)) return null;
  const notes = h("div", { class: "fields inner", hidden: true }, h("p", { class: "muted" }, `${NOT_YET} ${SLOWER}`), openBackups(N)), agreed = notes.querySelector("input");
  if (agreed) agreed.disabled = true;
  const box = h("input", { type: "checkbox", name: "encrypted", onchange: () => { notes.hidden = !box.checked; if (agreed) agreed.disabled = !box.checked; } });
  return h("div", { class: "fields inner" }, h("label", { class: "check" }, box, h("span", {}, "Encrypt the disk")), notes);
};

/** Why it cannot be done now, or nothing. */
const objection = (vm) => {
  const e = vm.home.encryption;
  return !e ? "Its node cannot do it, or you may not see how it opens them" : e.state === "never" ? "Prepare it first in Storage, under Encrypted disks" : !ready(vm.home) ? "Its keys are closed: open them in Storage"
    : vm.template ? "A template cannot be encrypted" : vm.detached?.length ? "Attach or delete its detached disks first" : null;
};
export function encryptButton(vm, busy) {
  const left = vm.disks.filter((d) => !d.encrypted).length;
  if (!left || !vm.home.encryption) return null;
  return btn(left < vm.disks.length ? "Finish encrypting…" : "Encrypt…", () => encryptMachine(vm), "plain", { why: busy || objection(vm) });
}
function encryptMachine(vm) {
  const disks = vm.disks.map((d, i) => [d, i]).filter(([d]) => !d.encrypted).map(([, i]) => diskNumber(vm, i));
  openDialog(`Encrypt ${vm.settings.name}`, [
    h("p", {}, `${disks.length === 1 ? `Disk ${disks[0]} is` : `Disks ${disks.join(", ")} are`} copied to ${disks.length === 1 ? "an encrypted one" : "encrypted ones, one after another"}, in the same location. ${vm.status === "stopped" ? "The machine cannot start meanwhile." : "The machine goes on running."}`),
    h("p", {}, h("b", {}, NOT_YET)),
    h("p", {}, SLOWER),
    h("p", {}, "What there is now is deleted, but not erased: until it is written over, parts of it may still be recovered from the drive, and in an SSD nobody can be sure when that is. If that matters, encrypt it, then move its disks to a drive that never had them open, and erase the old drive completely or destroy it."),
    h("p", {}, "The backups and copies that were already made stay as they are."),
    h("p", { class: "muted" }, "There is no button to go back. If it is cancelled or the power goes, each disk is either as it was or encrypted, and the machine works."),
    openBackups(vm.home),
  ], "Encrypt", () => { attempt(run(`${vm.url}/encrypt`, { method: "POST" })); }, { wide: true });
}
