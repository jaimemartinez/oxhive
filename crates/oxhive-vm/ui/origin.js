// Machines brought from Proxmox VE, ESXi or vCenter: what there is there, what can come and what will be
// different is said before anything comes. The other platform is only read.

import { api, attempt, btn, bytes, field, h, mib, openDialog, pct, plural, redraw, run, select } from "./lib.js";
import { locationField, readLocation, readyStorage } from "./storage.js";
import { meter, table } from "./widgets.js";
import { everywhere } from "./users.js";

const KINDS = [["proxmox", "Proxmox VE"], ["vsphere", "VMware ESXi or vCenter"]];
const NEEDS = {
  proxmox: ["An account that only reads is enough: the role PVEAuditor over /. With an API token, write it as reader@pve!name, and its secret as the password.",
    "For one machine it is easier to close this and upload its backup to this page (.vma.zst), made there in Backup, Backup now: it needs no account and brings everything in one file.", "Proxmox VE does not give disks to an account that only reads. Export them there to files, upload the files to this page, and then each one is chosen for its disk."],
  vsphere: ["The Read-only role is enough to see what there is. For the disks to come by themselves, the account also needs the permission “vApp, Export”.",
    "Only the disks of a machine that is off can be read, and nobody switches it off from here."],
};

/** `images` gives the names of the images that are in the node. */
export function originPanel(S, images) {
  const el = h("section", { class: "panel", hidden: true }), rest = h("h2", { class: "gap", hidden: true }, "Disk images in this node");
  // Of this node only: from another one nobody makes it connect elsewhere.
  const pick = btn("From another platform…", () => connect(), "", { hidden: Boolean(S.base) || !everywhere("administrator") });
  let now = null, key = "";
  const url = (m) => `/origins/${now.id}/machines/${encodeURIComponent(m.key)}`;

  // `coming`: how many were asked for from this page and have not ended.
  let asked = 0, coming = 0;
  function connect() {
    let fingerprint = null;
    const kind = select("Platform", "kind", KINDS, "proxmox"), needs = h("ul", { class: "notes" }), found = h("div", { hidden: true });
    const address = field("Address", "address", { maxlength: 300, placeholder: "pve.example.com", autocomplete: "off", spellcheck: "false" });
    const { form, ok } = openDialog("Bring machines from another platform", [
      kind, address,
      field("User", "user", { maxlength: 200, autocomplete: "off", spellcheck: "false" }), field("Password", "password", { type: "password", maxlength: 1000, autocomplete: "new-password" }),
      needs, h("p", { class: "muted" }, "Nothing is changed there. The password is used to sign in and is not kept."), found,
    ], "Connect", async (f) => {
      // Once it has been compared, whatever else fails is not about the certificate.
      if (fingerprint) { found.hidden = true; ok.textContent = "Connect"; }
      const r = await api("/origins", { method: "POST", body: { kind: f.get("kind"), address: f.get("address"), user: f.get("user"), password: f.get("password"), fingerprint } });
      if (r.certificate) {
        fingerprint = r.certificate.sha256;
        found.hidden = false;
        ok.textContent = "It is the same: connect";
        found.replaceChildren(h("h3", {}, "Its certificate"), h("p", {}, `${r.why}. Nothing has been sent yet. Look there at the fingerprint of its certificate, and go on only if it is this one.`),
          h("dl", { class: "facts" }, [["SHA-256", r.certificate.sha256], ["SHA-1", r.certificate.sha1]].map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v.split(":").flatMap((x, i) => (i ? [":", h("wbr"), x] : [x])))))));
        // Nobody should accept what is out of sight.
        found.scrollIntoView({ block: "start" });
        throw new Error("Compare the fingerprint before going on");
      }
      if (now) attempt(close());
      show(r);
    }, { wide: true });
    const choice = kind.querySelector("select");
    const forget = () => { fingerprint = null; found.hidden = true; ok.textContent = "Connect"; };
    const sync = () => { needs.replaceChildren(...NEEDS[choice.value].map((t) => h("li", {}, t))); forget(); };
    choice.addEventListener("change", sync);
    // Another address has another certificate.
    form.elements.address.addEventListener("input", forget);
    sync();
  }

  const close = async () => { const { id } = now; show(null); await api(`/origins/${id}`, { method: "DELETE" }); };

  async function look(m) {
    const [d, names] = await Promise.all([api(url(m)), images(), readyStorage(S)]);
    const files = names.filter((i) => !i.backup && !i.name.toLowerCase().endsWith(".ova") && !i.progress).map((i) => i.name);
    const label = (x) => [x.name, x.size && bytes(x.size)].filter(Boolean).join(", ");
    const name = m.name.replace(/[^A-Za-z0-9._-]+/g, "-").replace(/^[^A-Za-z0-9]+/, "").slice(0, 63);
    const ready = !d.why_not && (d.fetch || files.length >= d.disks.length);
    const rows = [["There", [m.name, m.place && h("small", {}, `On ${m.place}`)]], ["Processor and memory", `${plural(d.cores, "core")}, ${mib(d.memory_mib)}`], ["Firmware", [d.uefi ? "UEFI" : "Legacy BIOS", d.secure_boot && h("small", {}, "With Secure Boot")]],
      ...d.disks.map((x) => [x.name, [x.size ? bytes(x.size) : "Its size is not known", x.there && h("small", {}, x.there)]]),
      ...d.cards.map((c) => ["Network card", [c.network ?? "Not connected", h("small", {}, [c.model, c.address].filter(Boolean).join(", "))]])];
    const text = d.why_not ? `${d.why_not}.` : d.fetch ? "Its disks come from there straight to this node."
      : ready ? "Choose the file of each disk. If it goes on running there after they were exported, what it wrote later is not in them." : "Export its disks to files there and upload them to this page: then the file of each one is chosen here.";
    openDialog(`Bring ${m.name}`, [
      h("p", { class: d.why_not ? "error" : "" }, text),
      h("dl", { class: "facts" }, rows.map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v)))),
      d.left.length > 0 && [h("h3", {}, "What does not come"), h("ul", { class: "notes" }, d.left.map((t) => h("li", {}, `${t}.`)))],
      h("h3", {}, "What will be different"), h("ul", { class: "notes" }, d.changes.map((t) => h("li", {}, `${t}.`))),
      ready && [h("h3", {}, "The machine here"), field("Name", "name", { maxlength: 63, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore", value: name, autocomplete: "off" }),
        !d.fetch && d.disks.map((x, i) => select(label(x), `image${i}`, [["", "Choose its file"], ...files.map((n) => [n, n])], "")), locationField(S)],
      h("p", { class: "muted" }, "The machine there stays as it is. When this one works, whoever takes care of that one decides what to do with it. Do not let both run at once on the same network."),
    ], ready ? "Bring" : "Close", (f) => {
      if (!ready) return;
      const chosen = d.fetch ? [] : d.disks.map((_, i) => f.get(`image${i}`));
      if (chosen.some((x) => !x)) throw new Error("Choose the file of each disk");
      if (new Set(chosen).size < chosen.length) throw new Error("Two disks have the same file");
      coming++;
      attempt(run(url(m), { method: "POST", body: { name: f.get("name"), images: chosen, locations: [readLocation(f)] } }).finally(() => { coming--; asked = 0; }));
    }, { wide: true, only: !ready });
  }

  const share = (p) => (p.total ? Math.min(100, (p.done / p.total) * 100) : 0);
  const list = table({
    label: "Machines there", id: (m) => m.key, sort: "name",
    columns: [
      { id: "name", label: "Name", value: (m) => m.name, cell: (m) => h("span", { class: "name", title: m.name }, m.name) },
      { id: "state", label: "There", value: (m) => (m.running ? "Not off" : "Off") },
      { id: "place", label: "Node", hide: "narrow", value: (m) => m.place ?? "" },
      { id: "memory", label: "Memory", num: true, hide: "narrow", value: (m) => m.memory_mib, cell: (m) => mib(m.memory_mib) },
      { id: "act", label: "", value: () => 0, sig: (m) => `${m.why_not} ${m.arriving ? Math.round(share(m.arriving)) : ""}`, cell: (m) => (m.arriving
        ? h("span", { class: "use" }, `Arriving, ${pct(share(m.arriving))}`, meter(share(m.arriving), true), btn("Cancel", () => attempt(api(`${url(m)}/cancel`, { method: "POST" })), "plain"))
        : m.why_not ? h("small", {}, m.why_not) : btn("Look…", () => attempt(look(m)), "plain")) },
    ],
    empty: () => h("p", {}, "That account sees no machine there. It may lack permission to see them."),
  });

  function show(o) {
    now = o;
    el.hidden = rest.hidden = !o;
    if (!o) { key = ""; return; }
    list.set(o.machines);
    const head = JSON.stringify([o.id, o.name, o.host, o.more]);
    if (head === key) return;
    key = head;
    redraw(el, [h("header", {}, h("h2", {}, `${o.name} on ${o.host}`), btn("Disconnect", () => attempt(close()), "plain")),
      ...(o.more.length ? [h("p", { class: "muted fetch" }, `This account can do more than read there (${o.more.slice(0, 4).join(", ")}${o.more.length > 4 ? "…" : ""}). Nothing of that is used, but one that only reads is safer.`)] : []), list.el]);
  }

  return { el, rest, pick, async update() {
    // It is another server: it is not asked all the time, unless something is arriving.
    if (!now || (Date.now() - asked < 15000 && !coming && !now.machines.some((m) => m.arriving))) return;
    asked = Date.now();
    const { id } = now;
    try { const o = await api(`/origins/${id}`); if (now?.id === id) show(o); } catch (e) { if (now?.id === id) { show(null); throw e; } }
  } };
}
