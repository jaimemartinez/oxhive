// Clean room: since when the backups of a machine look encrypted by an attack, and starting one
// of them without network.

import { api, ask, attempt, btn, bytes, date, field, h, openDialog, plural, redraw, run, state } from "./lib.js";
import { copiedField, readCopied, readyStorage } from "./storage.js";
import { can, everywhere } from "./users.js";

const SIGNS = { strong: ["failed", "Looks like an attack"], some: ["busy", "Something unusual"], none: ["", "No signs in what was looked at"] };

/** For whoever cannot take the protections off: what a new machine or container loses. */
export const comesProtected = () => !everywhere("administrator", "vm-configure") && h("p", { class: "muted" }, "Its network cards come protected and without fixed addresses, and it cannot run other virtual machines inside it. Somebody who may configure the whole node can change that.");

const post = (path, body) => run(path, { method: "POST", body });

export const isolate = (b, N) => attempt(readyStorage(N).then(() => openDialog(`Start ${b.name ?? "it"} without network`, [
  h("p", {}, `A new machine runs from the backup of ${date(b.created)}, with no network card. Look at it from its console. No existing machine is changed.`),
  field("Machine ID", "id", { type: "number", min: 100, max: 999999, required: false, placeholder: "Automatic" }),
  copiedField(N, "Where they were"),
  comesProtected(),
  h("p", { class: "muted" }, "When you are sure of it, shut it down and choose “Connect to its networks” on its page. Nothing connects it before that."),
], "Start", (f) => post(`${N.base}/backups/${encodeURIComponent(b.id)}/run`, { id: f.get("id") ? Number(f.get("id")) : null, isolated: true, locations: readCopied(f) }))));

/** What the page of an isolated machine says. */
export const isolatedNotes = (vm) => (!vm.isolated ? [] : [h("li", {}, h("p", {}, `This machine is isolated: ${vm.isolated.length ? `its ${plural(vm.isolated.length, "network card")} ${vm.isolated.length === 1 ? "was" : "were"} taken away` : "it had no network"} when it was started from a backup.`),
  can("administrator", "vm-configure", vm.id) && h("div", { class: "tools" }, btn("Connect to its networks…", () => ask(`Connect ${vm.settings.name}`, "It gets its network cards back the next time it starts. If what is inside is still infected, it can reach other machines.", "Connect", () => post(`${vm.url}/connect`)),
    "", { why: vm.status === "stopped" ? null : "Shut the machine down first" })))]);

/** Machines whose rule deletes nothing until somebody looks. */
export const heldNotes = (S, nameOf) => Object.entries(S.backups.held ?? {}).map(([id, x]) => h("li", { "data-key": id }, h("div", { class: "line" },
  h("span", { class: "grow" }, x.backup ? `The backup of ${nameOf(Number(id)) ?? `machine ${id}`} of ${date(x.created)} looks like an attack. None of its backups is deleted by its rule until somebody decides.` : `${x.reasons.join(". ")}.`),
  Number(id) > 0 && Number(id) <= 1_000_000 && h("a", { class: "btn", href: `${S.link}/backups/signs/${id}` }, "Look"))));

export function looksPage(S, id) {
  const title = h("h1", {}, "Signs of an attack"), detail = h("p", { class: "muted" }), notes = h("ul", { class: "notes" }), out = h("ol", { class: "looks" });
  const vm = () => S.vms.find((v) => v.id === id), name = () => vm()?.settings.name ?? `machine ${id}`;
  const url = `${S.base}/vms/${id}/looks`;
  const look = btn("Look at all its backups", () => attempt(post(url)), "primary", { hidden: !can("operator", "vm-backup", id) });
  let seen = "", last = null;
  const numbers = (c) => (c ? `${bytes(c.changed)} of ${bytes(c.data)} changed; of that, ${bytes(c.random)} looks random and ${bytes(c.turned)} was readable before.` : null);
  const one = (i, v) => {
    const l = i.look, b = { ...i, name: name() };
    return h("li", { class: l?.signs === "strong" ? "strong" : "", "data-key": i.id }, h("div", { class: "line" }, h("b", { class: "grow" }, date(i.created)), l ? state(...SIGNS[l.signs]) : h("span", { class: "muted" }, "Not looked at yet"),
      everywhere("operator", "vm-restore") && everywhere("operator", "vm-power") && btn("Start without network…", () => isolate(b, S), "plain"), can("operator", "vm-files", id) && h("a", { class: "btn plain", href: `${S.link}/backups/${i.id}/files` }, "Browse files")),
    v.since?.id === i.id && h("p", {}, h("b", {}, "The signs begin here.")),
    v.before?.id === i.id && h("p", {}, h("b", {}, "The last one before the signs. "), "That does not mean that nobody had entered yet."),
    l?.reasons.length > 0 && h("ul", {}, l.reasons.map((r) => h("li", {}, `${r}.`))),
    l && h("details", {}, h("summary", {}, "What was looked at, and what was not"),
      numbers(l.changes) && h("p", {}, `Compared with the one of ${date(l.before[1])}: ${numbers(l.changes)}`),
      l.files.filter((f) => f.found).map((f) => h("p", {}, `${f.place} (${f.kind}): ${plural(f.found.files, "file")}; ${f.found.read} were opened to see whether they are what their names say, and ${f.found.wrong} are not.`)),
      h("ul", {}, l.unseen.map((u) => h("li", {}, `${u}.`)))));
  };
  async function load() {
    const v = last = await api(url);
    const key = JSON.stringify(v);
    if (key === seen) return;
    seen = key;
    redraw(notes, v.held ? [h("li", {}, h("p", {}, `${v.held.backup ? `Since the backup of ${date(v.held.created)}, no` : "No"} backup of this machine is deleted by its rule: ${v.held.reasons.join(". ")}.`),
      can("administrator", "vm-delete-backups", id) && h("div", { class: "tools" }, btn("It is not an attack…", () => ask("It is not an attack", "The rule deletes old backups of this machine again after the next automatic one. If you are not sure, leave it as it is: it only takes space.", "Delete by the rule again", () => post(`${url}/accept`)))))] : []);
    redraw(out, v.items.length ? v.items.map((i) => one(i, v)) : [h("li", {}, "This machine has no verified backup.")]);
  }
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, title, detail), h("div", { class: "tools" }, look, h("a", { class: "btn", href: `${S.link}/backups` }, "Back"))),
      notes, h("p", {}, "Each backup is compared with the one before, and the names and beginnings of its files are looked at. Signs can be wrong, and an attacker who has not encrypted anything leaves none: before trusting one, start it without network and look."), out],
    async update() {
      title.textContent = `Signs of an attack in ${name()}`;
      const busy = S.tasks.some((t) => t.vm === id && t.state === "running" && t.action.startsWith("look for signs"));
      look.disabled = busy;
      detail.textContent = busy ? "Looking. It takes from seconds to minutes for each backup" : last ? `${plural(last.items.filter((i) => i.look).length, "backup")} looked at, of ${last.items.length}` : "";
      await load();
    },
  };
}
