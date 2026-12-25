// Copies, templates, initial guest configuration and imported images.

import { api, ask, attempt, btn, bytes, fail, field, h, icon, openDialog, pct, run, select } from "./lib.js";
import { PROCESSORS, armNotice, fitTo, readArch } from "./arm.js";
import { copyNote } from "./security.js";
import { copiedField, locationField, readCopied, readLocation, readyStorage } from "./storage.js";
import { checkedAs, disks, downloads, unchecked } from "./downloads.js";
import { everywhere } from "./users.js";
import { originPanel } from "./origin.js";
import { sendFile } from "./upload.js";
import { meter, table } from "./widgets.js";

const NAME = { maxlength: 63, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore", autocomplete: "off" };
const group = (title, ...content) => h("fieldset", {}, h("legend", {}, title), content);
const post = (path, body) => run(path, { method: "POST", body });
const host = (name) => name.split(".").map((l) => l.replaceAll("_", "-").replace(/^-+|-+$/g, "")).filter(Boolean).join(".");

// ---- Initial guest configuration ----

/** Fields for cloud-init. `off` is the text of the choice that leaves the guest as it is. */
function guestFields(g, off, on = Boolean(g)) {
  const net = g?.network ?? { mode: "dhcp" };
  const keys = h("textarea", { name: "keys", rows: 3, spellcheck: "false", placeholder: "ssh-ed25519 AAAA… one per line" });
  keys.value = (g?.ssh_keys ?? []).join("\n");
  const use = select("Configuration", "guest", [["", off], ["set", "Set by Oxhive"]], on ? "set" : "");
  const password = select("Password", "secret", [...(g?.password_set ? [["keep", "Keep the current one"]] : []), ["", "None, only SSH keys"], ["set", "A new one"]], g?.password_set ? "keep" : "");
  const secret = field("New password", "password", { type: "password", maxlength: 256, autocomplete: "new-password" });
  const mode = select("Address", "address_mode", [["dhcp", "Automatic (DHCP)"], ["static", "Fixed"]], net.mode);
  const fixed = [
    field("IP address", "address", { placeholder: "192.0.2.10/24", value: net.address ?? "" }),
    field("Gateway", "gateway", { required: false, placeholder: "192.0.2.1", value: net.gateway ?? "" }),
    field("DNS servers", "dns", { required: false, placeholder: "192.0.2.53, 192.0.2.54", value: (net.dns ?? []).join(", ") }),
  ];
  const rest = [
    field("Host name", "hostname", { required: false, maxlength: 253, placeholder: "Same as the machine", value: g?.hostname ?? "", autocomplete: "off" }),
    field("User", "user", { maxlength: 32, pattern: "[a-z_][a-z0-9_\\-]*", title: "Lowercase letters, digits, hyphen or underscore", value: g?.user ?? "", autocomplete: "off" }),
    h("label", {}, h("span", {}, "SSH public keys"), keys), password, secret, mode, ...fixed,
    h("label", { class: "check" }, h("input", { type: "checkbox", name: "agent", checked: g?.agent ?? true }), h("span", {}, "Install the QEMU guest agent",
      h("small", {}, "Shows the addresses of the machine and lets it be backed up with its files at rest. It is downloaded on the first start."))),
    h("p", { class: "muted" }, "Read by cloud-init on the first start. It only works in systems that include it, such as the cloud images of most distributions."),
  ];
  // Hidden fields are disabled, so that they are neither required nor sent.
  const show = (el, on) => { el.hidden = !on; el.querySelectorAll("input, select, textarea").forEach((x) => { x.disabled = !on; }); };
  const value = (el) => el.querySelector("select").value;
  const sync = () => {
    const on = value(use) === "set";
    rest.forEach((el) => show(el, on));
    show(secret, on && value(password) === "set");
    fixed.forEach((el) => show(el, on && value(mode) === "static"));
  };
  [use, password, mode].forEach((el) => el.querySelector("select").addEventListener("change", sync));
  sync();
  return group("Initial configuration", use, rest);
}

/** What the fields say, or null if the guest is left as it is. */
function readGuest(f, name) {
  if (f.get("guest") !== "set") return null;
  const list = (k, by) => f.get(k).split(by).map((x) => x.trim()).filter(Boolean);
  const g = { hostname: f.get("hostname").trim() || host(name), user: f.get("user"), ssh_keys: list("keys", "\n"), network: { mode: f.get("address_mode") }, agent: f.has("agent") };
  if (g.network.mode === "static") Object.assign(g.network, { address: f.get("address").trim(), gateway: f.get("gateway").trim() || null, dns: list("dns", ",") });
  if (f.get("secret") !== "keep") g.password = f.get("secret") === "set" ? f.get("password") : "";
  return g;
}

const editGuest = (vm) => openDialog(`Initial configuration of ${vm.settings.name}`, [
  guestFields(vm.guest, "None", true),
  h("p", { class: "muted" }, "Saving makes the system configure itself again on the next start, as if it were new."),
], "Save", (f) => run(`${vm.url}/guest`, { method: "PUT", body: readGuest(f, vm.settings.name) }), { wide: true });

// ---- Copies and templates ----

export async function copy(vm, linked, name = "") {
  await readyStorage(vm.home);
  const fixed = vm.guest?.network.mode === "static";
  const inherit = vm.guest && !fixed;
  // A fixed address cannot be in two machines, so it starts empty.
  const guest = vm.guest && { ...vm.guest, hostname: "", network: fixed ? { ...vm.guest.network, address: "" } : vm.guest.network };
  return openDialog(vm.template ? `New machine from ${vm.settings.name}` : `Copy ${vm.settings.name}`, [
    group("Machine", field("Name", "name", { ...NAME, value: name }), field("Machine ID", "id", { type: "number", min: 100, max: 999999, required: false, placeholder: "Automatic" }),
      vm.template && select("Disks", "disks", [["linked", "Linked, stores only the differences"], ["full", "Full copy, independent"]], linked ? "linked" : "full"),
      copiedField(vm.home, "The same place as the original"),
      h("p", { class: "muted" }, vm.template ? "While there are machines linked to a template, it cannot be deleted or changed." : "It gets its own network address. Snapshots and published ports are not copied."),
      copyNote(vm)),
    guestFields(guest, inherit ? "Same as the original, with a new host name" : "None", fixed),
  ], "Create", (f) => {
    if (fixed && f.get("guest") !== "set") throw new Error("The original has a fixed address: set the configuration of the copy");
    const g = readGuest(f, f.get("name"));
    return post(`${vm.url}/clone`, { name: f.get("name"), id: f.get("id") ? Number(f.get("id")) : null, linked: f.get("disks") === "linked", locations: readCopied(f), ...(g && { guest: g }) });
  }, { wide: true });
}

const setTemplate = (vm, active) => run(`${vm.url}/template`, { method: "PUT", body: { active } });

/** Actions for the menu of a machine; the ones that do not apply are left out. */
export function templateActions(vm) {
  const busy = vm.status !== "stopped" ? "Shut it down first" : vm.backup ? "Wait for its backup" : vm.clone ? "Wait for its copy" : vm.disk_move && "Wait until its disk is moved";
  const node = !everywhere("administrator", "vm-clone") && "It makes another machine, and you cannot create any";
  return {
    clone: vm.clone ? { label: "Cancel copy", icon: "stop", run: () => attempt(api(`${vm.url}/clone/cancel`, { method: "POST" })) }
      : { label: vm.template ? "Full copy…" : "Copy…", icon: "vm", why: busy || node, run: () => attempt(copy(vm, false)) },
    ...(vm.template && { linked: { label: "New machine…", icon: "plus", why: busy || node, run: () => attempt(copy(vm, true)) } }),
    template: vm.template ? { label: "Turn back into machine", icon: "reset", why: busy, run: () => attempt(setTemplate(vm, false)) }
      : { label: "Turn into template…", icon: "module", why: busy || (!vm.disks.length && "It has no disks"), run: () => openDialog(`Turn ${vm.settings.name} into a template`,
        h("p", {}, "It cannot be started or changed while it is a template, and new machines can be made from it. It can be turned back as long as no machine is linked to it."),
        "Turn into template", () => setTemplate(vm, true)) },
    guest: { label: "Initial configuration…", icon: "edit", why: vm.template ? "Turn it back into a machine first" : busy, run: () => editGuest(vm) },
  };
}

/** Rows for the hardware panel. */
export function guestLines(vm, links, nameOf) {
  const link = (id) => h("a", { href: `${vm.home.link}/vm/${id}` }, nameOf(id) ?? String(id));
  const g = vm.guest;
  return [
    ...(links?.template != null ? [["Linked to", link(links.template)]] : []),
    ...(links?.machines.length ? [["Linked machines", links.machines.flatMap((id, i) => [i ? ", " : "", link(id)])]] : []),
    ...(g ? [["Host name", g.hostname], ["User", g.user], ["Guest address", g.network.mode === "static" ? g.network.address : "DHCP"]] : []),
  ];
}

// ---- Imported images ----

const BACKUPS = [".vma", ".vma.zst", ".vma.gz"];
const KINDS = [".qcow2", ".img", ".raw", ".vmdk", ".vdi", ".vhd", ".vhdx", ".ova", ...BACKUPS];
const isBackup = (name) => BACKUPS.some((k) => name.toLowerCase().endsWith(k));

/** A backup of Proxmox VE says by itself what the machine is. */
const backupDialog = async (image, S) => {
  await readyStorage(S);
  const b = image.backup;
  const name = b.name.replace(/[^A-Za-z0-9._-]+/g, "-").replace(/^[^A-Za-z0-9]+/, "").slice(0, 63);
  const list = (items) => h("ul", { class: "notes" }, items.map((t) => h("li", {}, `${t}.`)));
  openDialog(`Make a machine from ${image.name}`, [
    h("dl", { class: "facts" }, [["Processor and memory", `${b.cores} ${b.cores === 1 ? "core" : "cores"}, ${bytes(b.memory_mib * 1048576)}`], ["Firmware", b.uefi ? "UEFI" : "Legacy BIOS"], ["Disks", b.disks.map((d) => bytes(d)).join(", ")],
      ["Checked", b.checked ? "Its compression has a sum of the data, and it is right" : "Only its headers. This file has no sum of the data of the disks, so a damaged byte in them would not be noticed"]].map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v)))),
    b.left.length > 0 && [h("h3", {}, "What does not come"), list(b.left)],
    h("h3", {}, "What will be different"), list(b.changes),
    h("h3", {}, "The machine here"), field("Name", "name", { ...NAME, required: true, value: name }), locationField(S),
    h("p", { class: "muted" }, "It is not started. Do not let it run at once with the one that is there, on the same network. The backup in this node is deleted at the end; the file that you uploaded it from is not touched."),
  ], "Make", (f) => { attempt(post(`${S.base}/imports/${encodeURIComponent(image.name)}`, { name: f.get("name"), locations: [readLocation(f)] })); }, { wide: true });
};

const importDialog = async (image, S) => {
  const [node] = await Promise.all([api(`${S.base}/node`), readyStorage(S)]);
  const notice = h("p", { class: "muted", hidden: true }, armNotice(node));
  const ova = image.name.toLowerCase().endsWith(".ova");
  const absent = ova ? "From the image" : "";
  const stem = image.name.replace(/\.[^.]+$/, "").slice(0, 63);
  const { form } = openDialog(`Import ${image.name}`, [
    group("Machine",
      field("Name", "name", { ...NAME, required: !ova, placeholder: absent, value: ova ? "" : stem }),
      field("Processor", "cores", { type: "number", min: 1, max: 128, required: !ova, placeholder: absent, value: ova ? "" : 2 }, "cores"),
      field("Memory", "memory", { type: "number", min: 0.0625, max: 1024, required: !ova, placeholder: absent, value: ova ? "" : 2, step: "any" }, "GiB"),
      select("Made for", "arch", Object.entries(PROCESSORS), "x86_64"), notice,
      select("Firmware", "firmware", [...(ova ? [["", "From the image"]] : []), ["bios", "Legacy BIOS"], ...(node.uefi_supported ? [["uefi", "UEFI"]] : [])], ova ? "" : "bios"),
      select("Disk bus", "bus", [["sata", "SATA, most compatible"], ["virtio", "VirtIO, fastest"]], "sata"),
      locationField(S),
      h("p", { class: "muted" }, h("span", { "data-pc": "" }, "Choose the firmware the system was installed with. "), "The disks are converted and the uploaded file is deleted at the end.")),
    guestFields(null, "None"),
  ], "Import", (f) => {
    const number = (k) => (f.get(k) ? Number(f.get(k)) : null);
    // Without waiting for it: the progress is on the page.
    attempt(post(`${S.base}/imports/${encodeURIComponent(image.name)}`, {
      name: f.get("name") || null, cores: number("cores"), memory_mib: number("memory") && Math.round(number("memory") * 1024), ...readArch(f), firmware: f.get("firmware") || null, bus: f.get("bus"), locations: [readLocation(f)], guest: readGuest(f, f.get("name") || stem),
    }));
  }, { wide: true });
  form.elements.arch.addEventListener("change", (e) => { notice.hidden = e.target.value !== "aarch64"; fitTo(form, !notice.hidden); if (notice.hidden) form.elements.bus.value = "sata"; });
};

export function importsPage(S) {
  const input = h("input", { type: "file", accept: KINDS.join(), hidden: true, onchange: () => { if (input.files[0]) attempt(upload(input.files[0])); input.value = ""; } });
  const status = h("div", { class: "bulk", role: "status", hidden: true });
  const pick = btn([icon("plus"), "Upload image"], () => input.click(), "primary");
  const url = (i) => `${S.base}/imports/${encodeURIComponent(i.name)}`;
  const remove = (i) => ask(`Delete ${i.name}`, "The uploaded file is deleted from this node.", "Delete", async () => { await api(url(i), { method: "DELETE" }); await load(); });
  const share = (p) => (p.total ? (p.done / p.total) * 100 : 0);
  const list = table({
    label: "Images", id: (i) => i.name, sort: "name",
    columns: [
      { id: "name", label: "Name", value: (i) => i.name, sig: (i) => `${i.name} ${checkedAs(far.of(i.name))}`, cell: (i) => [h("span", { class: "name", title: i.name }, i.name), unchecked(far.of(i.name))] },
      { id: "checked", label: "Checked", hide: "narrow", value: (i) => checkedAs(far.of(i.name)) },
      { id: "size", label: "Size", num: true, value: (i) => i.size, cell: (i) => bytes(i.size) },
      { id: "act", label: "", value: () => 0, sig: (i) => (i.progress ? Math.round(share(i.progress)) : ""), cell: (i) => (i.progress
        ? h("span", { class: "use" }, `Importing, ${pct(share(i.progress))}`, meter(share(i.progress), true), btn("Cancel", () => attempt(api(`${url(i)}/cancel`, { method: "POST" })), "plain"))
        : [btn("Create machine…", () => attempt((i.backup ? backupDialog : importDialog)(i, S)), "plain"), btn("Delete", () => remove(i), "plain")]) },
    ],
    empty: () => h("p", {}, `Upload a disk, an exported machine or a backup of Proxmox VE (${KINDS.join(", ")}), download one from its address, or drop it here.`),
  });
  const load = async () => list.set(await api(`${S.base}/imports`));
  const far = downloads(S, async () => {}, disks);
  const other = originPanel(S, () => api(`${S.base}/imports`));

  /** It is opened while it arrives, so how much its disks will take is not known before. */
  async function upload(file) {
    if (!isBackup(file.name)) return send(file);
    await readyStorage(S);
    const store = S.storage.find((l) => !l.name && l.free != null);
    openDialog(`Upload ${file.name}`, [
      h("p", {}, "It is opened while it arrives, so it is not kept twice: it takes what its disks have written, which is more than the file if it is compressed."),
      h("dl", { class: "facts" }, [["The file", bytes(file.size)], ...(store ? [["Free on this node", bytes(store.free)]] : [])].map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v)))),
      store && file.size > store.free && h("p", { class: "error" }, "The file alone is larger than what is free here."),
      h("p", { class: "muted" }, "1 GiB is always left free. If there is no more room it stops, says so and leaves nothing. To put a disk in another location it is copied there afterwards."),
    ], "Upload", () => { attempt(send(file)); });
  }

  async function send(file) {
    const text = h("span", {}), bar = h("span");
    const mine = sendFile(`${S.base}/imports`, file, (n, all) => { text.textContent = `Uploading ${mine.name}, ${pct((n / all) * 100)} of ${bytes(all)}`; bar.replaceChildren(meter((n / all) * 100, true)); });
    text.textContent = `Uploading ${mine.name}`;
    pick.disabled = true;
    status.hidden = false;
    status.replaceChildren(text, bar, h("span", { class: "grow" }), btn("Cancel", mine.cancel, "plain"));
    await mine.done.catch(fail);
    pick.disabled = false;
    status.hidden = true;
    attempt(load());
  }
  const zone = h("div", { class: "zone", ondragover: (e) => e.preventDefault(), ondrop: (e) => {
    e.preventDefault();
    const f = e.dataTransfer.files[0];
    if (f && !pick.disabled) KINDS.some((k) => f.name.toLowerCase().endsWith(k)) ? attempt(upload(f)) : fail(new Error(`${f.name} is not a known disk image`));
  } }, status, far.el, list.el);
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Import"), h("p", { class: "muted" }, "Machines and disks made on other platforms")), h("div", { class: "tools" }, input, other.pick, far.pick, pick)), other.el, other.rest, zone],
    async update() { await far.update(); await load(); await other.update(); },
  };
}
