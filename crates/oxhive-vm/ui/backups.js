// Backups: the list, their encryption, the second copy and the test restores.

import { api, ask, attempt, btn, bytes, date, field, h, openDialog, pct, plural, run, select, state } from "./lib.js";
import { restoreNote } from "./security.js";
import { copiedField, readCopied, readyStorage } from "./storage.js";
import { can, everywhere } from "./users.js";
import { menuButton, meter, table } from "./widgets.js";
import { actions } from "./machines.js";
import { guide, onLinux, withOptions } from "./steps.js";

const post = (path, body) => run(path, { method: "POST", body });
export const backUp = (vm) => attempt(post(`${vm.url}/backups`));
export const progress = (b) => (b.total ? Math.min(99, (b.done / b.total) * 100) : 0);
/** A copy of a running machine whose guest could not be put at rest. */
const CUT = "Consistent as after a power cut";
const verdict = (b) => (!b.verified ? state("stopped", "Not verified") : b.verified.damaged ? state("failed", "Damaged") : state("running", "Verified"));
export const checked = (b) => [verdict(b), b.at_rest === false && h("small", {}, CUT)].filter(Boolean);
export function backupSigns(N) {
  const b = N.backups, copy = b.repositories?.copy, act = { label: "Open backups", href: `${N.link}/backups` };
  const one = (key, level, title, detail, more) => ({ key, level, path: "/backups", title, detail, act, ...more });
  if (b.error) return [one("backups", b.repositories?.first.state === "new" ? "warn" : "bad", b.repositories?.first.state === "new" ? "The backup repository has not been created yet" : "Backups are not available", b.error)];
  const bad = b.items.filter((x) => x.verified?.damaged), dead = b.items.filter((x) => x.trial?.outcome === "failed"), late = b.items.filter((x) => x.copy?.state === "failed");
  /** Another copy of the machines of these, if they are still here. */
  const again = (list) => { const vms = N.vms.filter((v) => list.some((x) => x.vm === v.id) && !actions(v).backup.why && !v.backup); return vms.length ? { act: { label: "Back up now", run: () => vms.forEach(backUp) }, also: act } : {}; };
  const of = (list) => [...new Set(list.map((x) => x.name))].join(", ");
  return [
    ...(bad.length ? [one("backups:damaged", "bad", `${plural(bad.length, "backup")} damaged, of ${of(bad)}`, "It cannot be trusted to restore a machine. Make another one, and check the drive.", again(bad))] : []),
    ...(b.unreadable.length ? [one("backups:unreadable", "warn", `The record of ${plural(b.unreadable.length, "backup")} cannot be read`, "Nothing old is cleaned up until it is deleted.")] : []),
    ...(dead.length ? [one("backups:trial", "bad", `A restored copy of ${of(dead)} did not start`, "It was tried without network. The original machine is not affected.")] : []),
    ...(copy && ["absent", "error"].includes(copy.state) ? [one("backups:copy", "warn", "The second copy of the backups is not available", copy.message)] : copy?.error || late.length ? [one("backups:copy", "warn", "The second copy of the backups is not complete", copy?.error ?? `Of ${of(late)}`)] : []),
    ...(b.location && b.policy.every_hours === null && N.vms.some((v) => v.disks.length && !v.template) ? [one("backups:off", "note", "Machines are not backed up by themselves", b.beside_machines ? "Automatic backups are off, and the ones made by hand are on the same drive as the machines." : "Automatic backups are off.",
      everywhere("administrator") ? { act: { label: "Turn on…", run: () => editPolicy(N) } } : {})] : [])];
}

const every = (n) => (n === 24 ? "every day" : n % 24 === 0 ? `every ${n / 24} days` : `every ${plural(n, "hour")}`);
export const editPolicy = (S) => {
  const { every_hours: now, keep } = S.backups.policy;
  openDialog("Automatic backups", [
    // Whoever opens this while they are off wants them on.
    select("Back up", "every", [["", "Never"], [6, "Every 6 hours"], [12, "Every 12 hours"], [24, "Every day"], [168, "Every week"]].concat([null, 6, 12, 24, 168].includes(now) ? [] : [[now, every(now)]]), now ?? 24),
    field("Keep", "keep", { type: "number", min: 1, max: 1000, value: keep }, "copies of each machine"),
    h("p", { class: "muted" }, "Applies to every machine. Only verified copies count, and the ones you make by hand are never deleted automatically."),
  ], "Save", (f) => run(`${S.base}/backups/policy`, { method: "PUT", body: { every_hours: f.get("every") ? Number(f.get("every")) : null, keep: Number(f.get("keep")) } }));
};

const restore = (b, url, N) => attempt(readyStorage(N).then(() => openDialog(`Restore ${b.name}`, [
  h("p", {}, `A new machine is created as it was on ${date(b.created)}. No existing machine is changed.`),
  field("Machine ID", "id", { type: "number", min: 100, max: 999999, required: false, placeholder: "Automatic" }),
  select("Network address", "address", [["", "The one it had"], ["new", "A new one"]], ""),
  h("p", { class: "muted" }, "Many systems lose their network with a new address. With the same one, the copy and the original cannot run at once on a bridge."),
  copiedField(N, "Where they were"),
  restoreNote(b),
  b.at_rest === false && h("p", { class: "muted" }, "It was copied while running, without the help of a guest agent: the system will start as after a power cut."),
], "Restore", (f) => post(`${url}/restore`, { id: f.get("id") ? Number(f.get("id")) : null, new_address: f.get("address") === "new", locations: readCopied(f) }))));

/** Only to be read. */
function show(title, ...content) {
  const dlg = h("dialog", { class: "wide", "aria-label": title, onclose: () => dlg.remove() }, h("h2", {}, title), h("div", { class: "fields" }, content),
    h("div", { class: "actions" }, btn("Close", () => dlg.close(), "primary")));
  document.body.append(dlg);
  dlg.showModal();
}

// ---- Test restores ----

const TRIAL = { started: ["running", "Started"], failed: ["failed", "Did not start"], unfinished: ["warn", "Not done"] };
const trialState = (t) => (!t ? "" : t.outcome === "running" ? h("span", { class: "use" }, `Testing, ${pct(progress(t))}`) : state(...TRIAL[t.outcome]));
const tryIt = (b) => openDialog(`Test the backup of ${b.name}`, [
  h("p", {}, "It is restored to a temporary machine that nobody sees, without network, and started for a while. The original is not touched, and the temporary one is always deleted."),
  h("p", { class: "muted" }, "It shows whether an operating system starts, not whether its services work. It needs free space for the data of the backup and up to 4 GiB of memory."),
], "Test", (f) => { attempt(post(`${b.url}/trial`)); });
const result = (b) => show(`Test restore of ${b.name}`, h("p", {}, state(...TRIAL[b.trial.outcome])), h("p", {}, `${b.trial.detail}.`),
  h("p", { class: "muted" }, `Tested on ${date(b.trial.at)} with the backup of ${date(b.created)}.`),
  b.trial.screen && can("operator") && [h("p", {}, "The last thing on its screen:"), h("img", { class: "shot", src: `/api${b.url}/trial/screen`, alt: "Screen of the temporary machine" })]);

export const backupMenu = (b) => [
  { label: "Restore…", icon: "reset", enabled: everywhere("operator"), run: () => restore(b, b.url, b.home) },
  { label: "Verify again", icon: "search", enabled: can("operator"), run: () => attempt(post(`${b.url}/verify`)) },
  b.trial?.outcome === "running" ? { label: "Cancel test", icon: "stop", enabled: everywhere("operator"), run: () => attempt(api(`${b.url}/trial/cancel`, { method: "POST" })) }
    : { label: "Test restore…", icon: "play", enabled: everywhere("operator"), run: () => tryIt(b) },
  ...(b.trial && b.trial.outcome !== "running" ? [{ label: "Result of the test…", icon: "log", run: () => result(b) }] : []),
  ...(b.copy?.reason ? [{ label: "Why it is not copied…", icon: "log", run: () => show(`Second copy of ${b.name}`, h("p", {}, `${b.copy.reason}.`)) }] : []),
  { label: "Delete…", icon: "trash", danger: true, enabled: can("administrator"), run: () => ask("Delete backup", `The copy of ${b.name} from ${date(b.created)} is deleted for good. Other backups are not affected${b.copy ? ", nor is its second copy" : ""}.`, "Delete", () => run(`${b.url}`, { method: "DELETE" })) },
];

// ---- Repositories with a key ----

const LOSE = "If you lose both the passphrase and the recovery key, the backups are lost: nobody can recover them.";

/** The recovery key is shown once, and nothing exists until it is typed back. */
const create = (place, repo, again) => openDialog(place === "copy" ? "Create the second repository" : "Create an encrypted repository", [
  h("p", {}, `It is created in ${repo.location}${repo.free === null ? "" : `, with ${bytes(repo.free)} free`}. Make sure that its drive is connected.`),
  h("p", {}, "It is encrypted with the passphrase in the file that the server was given. A recovery key is made as well, for the day that file is lost."),
  h("p", {}, h("b", {}, LOSE)),
  again && h("p", {}, "There was already a repository there. If its drive is only disconnected, cancel and connect it: the new one starts without any of its backups."),
], "Show the recovery key", async () => {
  const url = `/backups/key/${place}`;
  const { recovery } = await api(url, { method: "POST", body: { again } });
  openDialog("Recovery key", [
    h("p", {}, "Print it or write it down, and keep it away from this machine. It is not shown again."),
    h("pre", { class: "secret" }, recovery),
    field("Type it from your copy", "typed", { autocomplete: "off", spellcheck: "false" }),
    h("p", { class: "muted" }, `${LOSE} Nothing is created until the key matches.`),
  ], "Create", async (f) => {
    await run(url, { method: "PUT", body: { recovery: f.get("typed"), again } });
  }, { wide: true });
}, { danger: again });

/** The passphrase is written by the person on the node: it never passes through the browser. */
const passphrase = (N, file) => (onLinux(N) ? [`Write a long passphrase, in a single line, in a file that only the service can read. Run this, type it, and press Enter and Ctrl+D.`, `sudo install -o oxhive -g oxhive -m 400 /dev/stdin ${file}`] : [`Write a long passphrase, in a single line, in the file ${file}. Only the user of the server should be able to read it.`]);
const own = (N, folder) => onLinux(N) && ["Make the folder on that drive, which has to be mounted, and give it to the service.", `sudo install -d -o oxhive -g oxhive -m 700 ${folder}`];
const place = (N, name) => (onLinux(N) ? `/mnt/${name}` : `D:\\${name}`), keyFile = (N, name) => (onLinux(N) ? `/etc/oxhive/${name}.key` : `C:\\ProgramData\\oxhive\\${name}.key`);
const howToMove = (N) => guide("Keep the backups on another drive", ["Where they are now, a broken drive would take the machines and their backups at once. The ones already made stay in the old folder, and this page then offers to bring them."],
  [["New folder", "folder", place(N, "backups")]], ({ folder }) => [own(N, folder), ...withOptions(N, ["--backup-dir", folder], folder)]);
const howToEncrypt = (N) => guide("Encrypt the backups", ["An encrypted repository is a new one, in another folder. This page then offers to create it and to bring these backups to it.", `${LOSE} Keep a copy of both away from this machine.`],
  [["New folder", "folder", place(N, "backups")], ["Passphrase file", "key", keyFile(N, "backups")]], ({ folder, key }) => [own(N, folder), passphrase(N, key), ...withOptions(N, ["--backup-dir", folder, "--backup-key-file", key], folder)]);
const howToCopy = (N) => guide("Keep a second copy", ["Each backup is copied, encrypted, to another drive or to a network share that the system has mounted. If that drive is missing, the first backups go on as usual and this page says so.", SPACE],
  [["Folder", "folder", place(N, "second-copy")], ["Passphrase file", "key", keyFile(N, "second-copy")]], ({ folder, key }) => [own(N, folder), passphrase(N, key), ...withOptions(N, ["--backup-copy-dir", folder, "--backup-copy-key-file", key], folder)]);
const SPACE = "Nothing is ever deleted there automatically, not even what is deleted here, because the folder may be shared with other servers. When space runs short, delete old copies by hand.";

// ---- Pages ----

export function backupsPage(S, nameOf) {
  const detail = h("p", { class: "muted" }), notes = h("ul", { class: "notes" }), rules = h("div", { class: "rules" });
  const admin = everywhere("administrator");
  // The recovery key is only shown at the node that will use it.
  const there = (state) => (S.base && ["new", "absent"].includes(state) ? `. It is created from the web interface of ${S.name}` : "");
  const edit = () => editPolicy(S);
  const editTrials = () => {
    const now = S.backups.trials.every_days;
    const choices = [["", "Never"], [1, "Every day"], [7, "Every week"], [30, "Every 30 days"]];
    openDialog("Automatic test restores", [
      select("Test each machine", "every", choices.concat([null, 1, 7, 30].includes(now) ? [] : [[now, `Every ${now} days`]]), now ?? ""),
      h("p", {}, "The last verified backup is restored to a temporary machine without network, started and deleted, one machine at a time."),
      h("p", { class: "muted" }, "It is not done without enough free space and memory. It tells whether an operating system starts, not whether its services work."),
    ], "Save", (f) => run(`${S.base}/backups/trials`, { method: "PUT", body: { every_days: f.get("every") ? Number(f.get("every")) : null } }));
  };

  const list = table({
    label: "Backups", id: (b) => b.id, menu: backupMenu,
    columns: [
      { id: "name", label: "Machine", value: (b) => b.name, sig: (b) => `${nameOf(b.vm)}`, cell: (b) => (nameOf(b.vm) ? h("a", { href: `${S.link}/vm/${b.vm}` }, b.name) : `${b.name} (deleted)`) },
      { id: "created", label: "Made", value: (b) => b.created, cell: (b) => date(b.created) },
      { id: "state", label: "State", value: (b) => (!b.verified ? 1 : b.verified.damaged ? 2 : 0), cell: checked },
      { id: "copy", label: "Second copy", hide: "medium", value: (b) => b.copy?.state ?? "", cell: (b) => (b.copy ? state(...{ copied: ["running", "Copied"], pending: ["stopped", "Pending"], failed: ["failed", "Failed"] }[b.copy.state]) : "–") },
      { id: "trial", label: "Test restore", hide: "narrow", value: (b) => b.trial?.outcome ?? "", sig: (b) => (b.trial ? `${b.trial.outcome} ${Math.round(progress(b.trial))}` : ""), cell: (b) => trialState(b.trial) || "–" },
      { id: "kind", label: "Kind", hide: "medium", value: (b) => (b.unlimited ? "Automatic, stays" : b.automatic ? "Automatic" : "Manual") },
      { id: "size", label: "Disks", num: true, hide: "wide", value: (b) => b.size, cell: (b) => bytes(b.size) },
      { id: "read", label: "Data", num: true, hide: "medium", value: (b) => b.read, cell: (b) => bytes(b.read) },
      { id: "added", label: "Space added", num: true, hide: "wide", value: (b) => b.added, cell: (b) => (b.added === null ? "" : bytes(b.added)) },
      { id: "more", label: "", value: () => 0, cell: (b) => menuButton(() => backupMenu(S.backups.items.find((x) => x.id === b.id) ?? b), `Actions for ${b.id}`) },
    ],
    empty: () => h("p", {}, S.backups.error ? "The backups cannot be listed now." : ["There are no backups yet.", everyone().length > 0 && [" ", btn(`Back up ${plural(everyone().length, "machine")} now`, () => everyone().forEach(backUp), "plain")]]),
  });

  const everyone = () => S.vms.filter((v) => !v.template && !v.backup && !actions(v).backup.why);
  const row = (title, text, ...tools) => h("div", {}, h("h2", {}, title), h("span", { class: "grow" }, text), tools);
  const running = (p) => h("span", { class: "use" }, `${p.backup || "Preparing"}, ${bytes(p.done)} of ${bytes(p.total)}`, meter(progress(p), true));
  const cancel = () => btn("Cancel", () => attempt(api(`${S.base}/backups/copy/cancel`, { method: "POST" })), "plain");

  function encryption(first) {
    const again = first.state === "absent";
    const text = { plain: "Off. Anyone who can read the folder can read the disks", ready: "On. Keep the passphrase and the recovery key away from this machine: without both, the backups are lost",
      new: "Ready to start: the encrypted repository has not been created yet", absent: "The repository is not there", error: "The repository cannot be opened" }[first.state];
    return row("Encryption", `${text}${there(first.state)}`, admin && first.state === "plain" && btn("Set up…", () => howToEncrypt(S), "plain"),
      admin && !S.base && ["new", "absent"].includes(first.state) && first.encrypted && btn(again ? "Create another…" : "Create…", () => create("first", { ...first, location: S.backups.location }, again), "plain"));
  }
  function second(copy, items) {
    if (!copy) return row("Second copy", "None. Whatever destroys this folder takes every backup", admin && btn("Set up…", () => howToCopy(S), "plain"));
    if (copy.running) return row("Second copy", running(copy.running), everywhere("operator") && cancel());
    const done = items.filter((b) => b.copy?.state === "copied").length;
    const text = { ready: `${S.backups.error ? "Connected, in" : `${done} of ${items.length} copied to`} ${copy.location}${copy.free === null ? "" : `, ${bytes(copy.free)} free`}${copy.last ? `, up to date on ${date(copy.last)}` : ""}`,
      new: "Ready to start: its repository has not been created yet", absent: S.backups.error ? "Not connected" : `Not connected. ${done} of ${items.length} were copied`, error: "It cannot be opened", checking: "Checking" }[copy.state];
    return row("Second copy", `${text}${there(copy.state)}`,
      copy.state === "ready" && [everywhere("operator") && btn("Copy now", () => attempt(post(`${S.base}/backups/copy`)), "plain"), h("a", { class: "btn plain", href: `${S.link}/backups/copy` }, "Open")],
      admin && !S.base && ["new", "absent"].includes(copy.state) && btn(copy.state === "new" ? "Create…" : "Create another…", () => create("copy", copy, copy.state === "absent"), "plain"));
  }
  function previous(first) {
    if (first.bringing) return row("Previous backups", running(first.bringing), admin && cancel());
    if (!first.previous || first.state !== "ready") return null;
    return row("Previous backups", `There are backups in ${first.previous}`, admin && [
      btn("Bring them here", () => openDialog("Bring the previous backups", [
        h("p", {}, `Those in ${first.previous} are copied to this repository and read back. It can be cancelled and continued.`),
        h("p", { class: "muted" }, "The old folder is left as it is: once you have checked the result, delete it yourself, above all if it was not encrypted."),
      ], "Bring them", () => { attempt(post(`${S.base}/backups/previous`)); }), "plain"),
      btn("Leave them", () => ask("Leave the previous backups", "They stay in their folder and this page stops offering them.", "Leave them", () => run(`${S.base}/backups/previous`, { method: "DELETE" })), "plain")]);
  }

  let key = "";
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Backups"), detail)), notes, rules, list.el],
    update() {
      const b = S.backups, r = b.repositories, copy = r?.copy;
      detail.textContent = b.location ? `Stored in ${b.location}` : b.error ? "Not available" : "Of the machines you can use";
      const stay = b.items.filter((x) => x.unlimited).length;
      const warnings = [
        ...(b.error && r?.first.state !== "new" ? [b.error] : []),
        ...(b.error && copy?.state === "ready" ? ["The second copy is connected: machines can be restored from it."] : []),
        ...(b.beside_machines ? [["The backups are on the same drive as the machines: if it broke, both would be lost.", admin && btn("Use another drive…", () => howToMove(S), "plain")]] : []),
        ...(copy && ["absent", "error"].includes(copy.state) ? [`Second copy: ${copy.message}`] : copy?.error ? [`Second copy: ${copy.error}`] : []),
        ...(copy?.same_drive ? ["The second copy is on the same drive as the first, or its drive is not mounted: a broken drive would take both."] : []),
        ...b.unreadable.map((id) => `The record of backup ${id} cannot be read. Nothing is cleaned up until it is deleted.`),
        ...(stay ? [`${plural(stay, "automatic backup")} will stay until somebody deletes ${stay === 1 ? "it" : "them"} by hand ("Automatic, stays" in the list). This server does not know that a machine of its own made ${stay === 1 ? "it" : "them"}: it may have been before an update, or a machine that was deleted or is in another server. Once there are newer ones, delete the ones that are not needed.`] : [])];
      const now = JSON.stringify([warnings, r, b.policy, b.trials, b.items.map((x) => x.copy?.state)]);
      if (now !== key) {
        const at = [...rules.querySelectorAll(".btn")].indexOf(document.activeElement);
        key = now;
        notes.replaceChildren(...warnings.map((w) => h("li", {}, h("div", { class: "line" }, w))));
        rules.replaceChildren(...[
          row("Automatic", b.policy.every_hours ? `Every machine, ${every(b.policy.every_hours)}, keeping ${b.policy.keep}` : "Off", admin && btn("Change", edit, "plain")),
          r && encryption(r.first), r && previous(r.first), r && second(copy, b.items),
          b.trials && row("Test restores", b.trials.every_days ? `Each machine, ${every(b.trials.every_days * 24)}` : "Only by hand", admin && btn("Change", editTrials, "plain")),
        ].filter(Boolean));
        if (at >= 0) rules.querySelectorAll(".btn")[at]?.focus();
      }
      list.set(b.items);
    },
  };
}

/** What is in the second repository, which may be all that is left. */
export function copiesPage(S) {
  const detail = h("p", { class: "muted" }), notes = h("ul", { class: "notes" });
  const url = (b) => `${S.base}/backups/copy/${b.id}`;
  const then = async (work) => { await work; await load(); };
  const menu = (b) => [
    { label: "Restore…", icon: "reset", enabled: everywhere("operator"), run: () => restore(b, url(b), S) },
    { label: "Verify", icon: "search", enabled: everywhere("operator"), run: () => attempt(then(post(`${url(b)}/verify`))) },
    { label: "Delete…", icon: "trash", danger: true, enabled: everywhere("administrator"), run: () => ask("Delete second copy",
      `The copy of ${b.name} from ${date(b.created)} is deleted for good from ${place}. If the first repository still has that backup, it is copied again the next time. If other servers use this folder, make sure that it is not one of theirs.`,
      "Delete", () => then(run(url(b), { method: "DELETE" }))) },
  ];
  let place = "";
  const list = table({
    label: "Second copies", id: (b) => b.id, menu,
    columns: [
      { id: "name", label: "Machine", value: (b) => b.name },
      { id: "vm", label: "ID", num: true, value: (b) => b.vm ?? "" },
      { id: "created", label: "Made", value: (b) => b.created, cell: (b) => date(b.created) },
      { id: "state", label: "State", value: (b) => (!b.verified ? 1 : b.verified.damaged ? 2 : 0), cell: checked },
      { id: "size", label: "Disks", num: true, hide: "medium", value: (b) => b.size, cell: (b) => bytes(b.size) },
      { id: "read", label: "Data", num: true, hide: "narrow", value: (b) => b.read, cell: (b) => bytes(b.read) },
      { id: "added", label: "Space added", num: true, hide: "narrow", value: (b) => b.added, cell: (b) => bytes(b.added) },
      { id: "more", label: "", value: () => 0, cell: (b) => menuButton(() => menu(b), `Actions for ${b.id}`) },
    ],
    empty: () => h("p", {}, "Nothing has been copied yet."),
  });
  async function load() {
    const c = await api(`${S.base}/backups/copy`);
    place = c.location;
    detail.textContent = `Stored in ${c.location}`;
    notes.replaceChildren(...c.unreadable.map((id) => h("li", {}, `The record of ${id} cannot be read. The next copy repairs it if the first repository still has it.`)));
    list.set(c.items);
  }
  let first = true;
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Second copy of the backups"), detail), h("div", { class: "tools" }, h("a", { class: "btn", href: `${S.link}/backups` }, "Back"))),
      notes, h("p", { class: "muted" }, `${SPACE} A copy is only read back when you verify it.`), list.el],
    async update() { if (first) { first = false; await load(); } },
  };
}
