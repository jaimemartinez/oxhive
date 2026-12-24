// Images: installation discs stored on a node. Disks from other platforms are in templates.js.

import { api, ask, attempt, btn, bytes, fail, h, head, icon, pct } from "./lib.js";
import { meter, table } from "./widgets.js";
import { everywhere } from "./users.js";

export function isosPage(S) {
  const input = h("input", { type: "file", accept: ".iso", hidden: true, onchange: () => { if (input.files[0]) upload(input.files[0]); input.value = ""; } });
  const progress = h("div", { class: "bulk", role: "status", hidden: true });
  const pick = btn([icon("plus"), "Upload ISO"], () => input.click(), "primary", { hidden: !everywhere("administrator") });
  let isos = [];
  const used = (name) => S.vms.filter((v) => v.settings.iso === name).map((v) => v.settings.name).join(", ");
  const remove = (i) => ask(`Delete ${i.name}`, "The file is deleted from this node.", "Delete", async () => { await api(`${S.base}/isos/${encodeURIComponent(i.name)}`, { method: "DELETE" }); await load(); });
  const list = table({
    label: "ISO images", id: (i) => i.name, sort: "name",
    columns: [
      { id: "name", label: "Name", value: (i) => i.name, cell: (i) => h("span", { class: "name", title: i.name }, i.name) },
      { id: "used", label: "Used by", hide: "narrow", value: (i) => used(i.name) },
      { id: "size", label: "Size", num: true, value: (i) => i.size, cell: (i) => bytes(i.size) },
      { id: "act", label: "", value: () => 0, cell: (i) => everywhere("administrator") && btn("Delete", () => remove(i), "plain") },
    ],
    empty: () => h("p", {}, everywhere("administrator") ? "Upload the ISO of the system you want to install, or drop it here." : "There are no ISO images yet."),
  });
  const load = async () => { isos = await api(`${S.base}/isos`); list.set(isos); };

  // XMLHttpRequest because fetch does not report upload progress.
  function upload(file) {
    const name = file.name.replace(/[^A-Za-z0-9._-]+/g, "_").replace(/^[^A-Za-z0-9]+/, "");
    const x = new XMLHttpRequest();
    const text = h("span", {}, `Uploading ${name}`), cancel = btn("Cancel", () => x.abort(), "plain");
    const bar = h("span");
    x.open("PUT", `/api${S.base}/isos/${encodeURIComponent(name)}`);
    x.setRequestHeader("x-oxhive", "1");
    x.upload.onprogress = (e) => { const p = (e.loaded / e.total) * 100; text.textContent = `Uploading ${name}, ${pct(p)} of ${bytes(e.total)}`; bar.replaceChildren(meter(p)); };
    x.onloadend = () => {
      pick.disabled = false;
      progress.hidden = true;
      if (x.status !== 201 && x.status !== 0) {
        let m = "the upload was interrupted";
        try { m = JSON.parse(x.responseText).error; } catch { /* no response */ }
        fail(new Error(`${name}: ${m}`));
      }
      attempt(load());
    };
    x.onerror = () => fail(new Error(`${name}: the upload was interrupted`));
    pick.disabled = true;
    progress.hidden = false;
    progress.replaceChildren(text, bar, h("span", { class: "grow" }), cancel);
    x.send(file);
  }
  const zone = h("div", { class: "zone", ondragover: (e) => e.preventDefault(), ondrop: (e) => {
    e.preventDefault();
    const f = e.dataTransfer.files[0];
    if (f && !pick.disabled && !pick.hidden) f.name.toLowerCase().endsWith(".iso") ? upload(f) : fail(new Error(`${f.name} is not an ISO image`));
  } }, progress, list.el);
  let first = true;
  return {
    el: [head("Images", h("p", { class: "muted" }, "Installation discs (ISO) stored on this node"), input, pick), zone],
    async update() { if (first) { first = false; await load(); } else list.set(isos); },
  };
}
