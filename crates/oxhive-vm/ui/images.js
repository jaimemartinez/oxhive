// Images: installation discs stored on a node. Disks from other platforms are in templates.js.

import { api, ask, attempt, btn, bytes, fail, h, head, icon, pct } from "./lib.js";
import { discFor } from "./arm.js";
import { checkedAs, discs, downloads, unchecked } from "./downloads.js";
import { sendFile } from "./upload.js";
import { meter, table } from "./widgets.js";
import { everywhere } from "./users.js";

/** Which machines have a disc. The server deletes none that somebody has, also if it waits for a start. */
export const usedBy = (name, vms) => vms.filter((v) => [v.settings, v.next].some((s) => s?.iso === name)).map((v) => (v.settings.iso === name ? v.settings.name : `${v.settings.name} from its next start`)).join(", ");

export function isosPage(S) {
  const input = h("input", { type: "file", accept: ".iso", hidden: true, onchange: () => { if (input.files[0]) upload(input.files[0]); input.value = ""; } });
  const progress = h("div", { class: "bulk", role: "status", hidden: true });
  const pick = btn([icon("plus"), "Upload ISO"], () => input.click(), "primary", { hidden: !everywhere("administrator", "images-manage") });
  let isos = [];
  const remove = (i) => ask(`Delete ${i.name}`, "The file is deleted from this node.", "Delete", async () => { await api(`${S.base}/isos/${encodeURIComponent(i.name)}`, { method: "DELETE" }); await load(); });
  const list = table({
    label: "Installation discs", id: (i) => i.name, sort: "name",
    columns: [
      { id: "name", label: "Name", value: (i) => i.name, sig: (i) => `${i.name} ${checkedAs(far.of(i.name))}`, cell: (i) => [h("span", { class: "name", title: i.name }, i.name), unchecked(far.of(i.name))] },
      { id: "arch", label: "For", hide: "narrow", value: discFor },
      { id: "used", label: "Used by", hide: "narrow", value: (i) => usedBy(i.name, S.vms) },
      { id: "checked", label: "Checked", hide: "narrow", value: (i) => checkedAs(far.of(i.name)) },
      { id: "size", label: "Size", num: true, value: (i) => i.size, cell: (i) => bytes(i.size) },
      { id: "act", label: "", value: () => 0, cell: (i) => everywhere("administrator", "images-manage") && btn("Delete", () => remove(i), "plain") },
    ],
    empty: () => h("p", {}, everywhere("administrator", "images-manage") ? "Download the ISO of the system you want to install from its address, or upload it. It can also be dropped here." : "There are no installation discs yet."),
  });
  const load = async () => { isos = await api(`${S.base}/isos`); list.set(isos); };
  const far = downloads(S, load, discs);

  async function upload(file) {
    const text = h("span", {}), bar = h("span");
    const mine = sendFile(`${S.base}/isos`, file, (n, all) => { text.textContent = `Uploading ${mine.name}, ${pct((n / all) * 100)} of ${bytes(all)}`; bar.replaceChildren(meter((n / all) * 100, true)); });
    text.textContent = `Uploading ${mine.name}`;
    pick.disabled = true;
    progress.hidden = false;
    progress.replaceChildren(text, bar, h("span", { class: "grow" }), btn("Cancel", mine.cancel, "plain"));
    await mine.done.catch(fail);
    pick.disabled = false;
    progress.hidden = true;
    attempt(load());
  }
  const zone = h("div", { class: "zone", ondragover: (e) => e.preventDefault(), ondrop: (e) => {
    e.preventDefault();
    const f = e.dataTransfer.files[0];
    if (f && !pick.disabled && !pick.hidden) f.name.toLowerCase().endsWith(".iso") ? upload(f) : fail(new Error(`${f.name} is not an ISO file`));
  } }, progress, far.el, list.el);
  let first = true;
  return {
    el: [head("Images", h("p", { class: "muted" }, "Installation discs (ISO) stored on this node"), input, far.pick, pick), zone],
    async update() { await far.update(); if (first) { first = false; await load(); } else list.set(isos); },
  };
}
