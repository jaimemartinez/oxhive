// Folders of the node that a machine sees from inside. What is lost with them is said where they are chosen.

import { api, btn, h, openDialog, redraw } from "./lib.js";
import { WHERE } from "./steps.js";
import { saveFolders } from "./together.js";
import { beyond, everywhere } from "./users.js";

const may = () => everywhere("administrator", "folder-share");
const wanted = (vm) => (vm.next ?? vm.settings).folders ?? [];
/** An earlier version on its node does not know them. */
const known = (vm) => vm.folder_trouble !== undefined;
const mount = (name) => h("code", {}, `mount -t virtiofs ${name} /mnt`);

function row(f, now, unknown) {
  const on = h("input", { type: "checkbox", name: "folder", value: f.name, checked: Boolean(now) });
  const write = h("input", { type: "checkbox", name: `write-${f.name}`, checked: Boolean(now?.write && f.write), disabled: !now });
  on.addEventListener("change", () => { write.disabled = !on.checked; });
  return h("div", { class: "folder" }, h("label", { class: "check" }, on, h("span", {}, f.name, h("small", {}, f.path ?? (unknown ? "It is not known now whether this node shares it" : "This node does not share it any more: take it away")))),
    !f.path ? null : f.write ? h("label", { class: "check" }, write, h("span", {}, "It can also write")) : h("small", {}, "Only to be read"));
}

async function edit(vm) {
  const seen = await api(`${vm.url}/folders`), now = new Map(seen.wanted.map((f) => [f.name, f]));
  const gone = seen.wanted.filter((f) => !seen.folders.some((x) => x.name === f.name)), rows = [...seen.folders, ...gone];
  const why = seen.why_not ?? (!seen.folders.length ? seen.missing ?? "The administrator of this node has not allowed any folder" : null);
  if (!rows.length || (seen.why_not && !now.size)) {
    openDialog(`Folders of the node for ${vm.settings.name}`, [h("p", {}, `${why.split(". To turn it on")[0]}.`), !seen.why_not && [h("p", { class: "muted" }, "Which ones can be shared is written in the node itself, in /etc/oxhive/folders.toml, and not here. After that:"),
      h("p", { class: "muted" }, WHERE), h("pre", {}, `${!seen.user ? "apt update && apt install virtiofsd && systemctl enable --now" : "systemctl restart"} oxhive-folders`)]], "Close", () => {}, { only: true });
    return;
  }
  openDialog(`Folders of the node for ${vm.settings.name}`, [
    (why ?? seen.missing) && h("p", { class: "error" }, `${why ?? seen.missing}.`),
    seen.not_accepted.length > 0 && h("p", {}, `This machine came with ${seen.not_accepted.join(" and ")}, from another machine or another node. It does not start until somebody saves here which ones it may see.`),
    h("div", { class: "choices whole" }, rows.map((f) => row(f, now.get(f.name), !seen.user))),
    h("p", { class: "muted" }, `Everybody who has the machine sees what is in them. What they can open is what the user ${seen.user || "oxhive-folders"} of the node can.`),
    h("h3", {}, "What is lost with them"),
    h("ul", { class: "notes" }, [
      "While it runs it cannot be moved to another node, nor protected by high availability.",
      "It does not get more memory without restarting.",
      "It cannot be suspended, and its snapshots do not have its memory.",
      "Its snapshots and backups do not include what is in the folders.",
    ].map((t) => h("li", {}, t))),
    vm.suspended ? h("p", {}, "It is suspended: this counts once it starts from zero, not when it goes on.") : vm.status !== "stopped" && h("p", {}, "It is running: this counts from its next start."),
  ], "Save", (f) => saveFolders(vm, f.getAll("folder").map((name) => ({ name, write: f.has(`write-${name}`) })), seen.wanted), { wide: true });
}

/** The panel of the page of a machine. */
export function folderPanel(find) {
  const el = h("section", { class: "panel" });
  let key = "";
  return { el, update(vm, reached) {
    const list = wanted(vm), on = vm.status !== "stopped" || Boolean(vm.suspended);
    el.hidden = !known(vm) || (!list.length && !vm.settings.folders && !may());
    const now = JSON.stringify([el.hidden, list, vm.settings.folders, on, vm.folder_trouble, reached, may()]);
    if (now === key) return;
    const focused = el.contains(document.activeElement);
    key = now;
    if (el.hidden) return;
    const windows = vm.settings.system === "windows", here = vm.settings.folders ?? [];
    redraw(el, [h("header", {}, h("h2", {}, "Folders of the node"), btn("Change…", () => edit(find() ?? vm), "plain", { why: !reached ? "Its node does not answer" : !may() && beyond("administrator", "folder-share") })),
      ...vm.folder_trouble.map((t) => h("p", { class: "error" }, `${t}.`)),
      list.length ? h("dl", {}, list.map((f) => h("div", {}, h("dt", {}, f.name), h("dd", {}, f.write ? "Reads and writes" : "Only reads", on && !here.some((x) => x.name === f.name && x.write === f.write) && h("small", {}, "From its next start")))))
        : h("p", { class: "muted" }, "It sees none."),
      ...(here.length && on ? [h("p", { class: "muted" }, windows ? "Windows needs WinFsp and the service of VirtIO-FS, from the disc of VirtIO drivers." : h("span", {}, "Inside, each one is mounted by its name: ", mount(here[0].name)))] : [])]);
    if (focused && !el.contains(document.activeElement)) el.querySelector("button")?.focus();
  } };
}
