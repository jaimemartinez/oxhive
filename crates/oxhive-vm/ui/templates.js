// Copies, templates, initial guest configuration and imported images.

import { api, ask, attempt, btn, bytes, fail, field, h, icon, openDialog, pct, run, select } from "./lib.js";
import { ofMachine } from "./together.js";
import { fitTo, isArm, ownOf, processorNotice, processorsOf, readArch } from "./arm.js";
import { copyRunning } from "./copies.js";
import { copyNote } from "./security.js";
import { comesProtected } from "./looks.js";
import { copiedField, locationField, readCopied, readLocation, readyStorage } from "./storage.js";
import { checkedAs, disks, downloads, unchecked } from "./downloads.js";
import { everywhere } from "./users.js";
import { originPanel } from "./origin.js";
import { lookAt, sendFile } from "./upload.js";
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
    h("p", { class: "muted" }, "For the first network card. The others get their address from their network, and one added later is set up on the next start. What is changed by hand in the network file of cloud-init is lost on each start: write it in another file."),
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

const editGuest = (vm, keep = ofMachine(vm)) => openDialog(`Initial configuration of ${vm.settings.name}`, [
  guestFields(vm.guest, "None", true),
  h("p", { class: "muted" }, "Saving makes the system configure itself again on the next start, as if it were new."),
], "Save", (f) => keep((q) => run(`${vm.url}/guest${q}`, { method: "PUT", body: readGuest(f, vm.settings.name) })), { wide: true });

// ---- Copies and templates ----

export async function copy(vm, linked, name = "") {
  await readyStorage(vm.home);
  const fixed = vm.guest?.network.mode === "static";
  const inherit = vm.guest && !fixed;
  // In NAT nobody else is given addresses.
  const alone = vm.settings.networks.every((n) => (n.mode ?? "user") === "user");
  // A fixed address cannot be in two machines, so it starts empty.
  const guest = vm.guest && { ...vm.guest, hostname: "", network: fixed ? { ...vm.guest.network, address: "" } : vm.guest.network };
  let made = 0;
  const opened = openDialog(vm.template ? `New machine from ${vm.settings.name}` : `Copy ${vm.settings.name}`, [
    group("Machine", field("Name", "name", { ...NAME, maxlength: 60, value: name }),
      field("How many", "count", { type: "number", min: 1, max: fixed ? 1 : 20, value: 1 }), h("p", { class: "muted", "data-names": "" }), field("Machine ID", "id", { type: "number", min: 100, max: 999999, required: false, placeholder: "Automatic" }),
      vm.template && select("Disks", "disks", [["linked", "Linked, stores only the differences"], ["full", "Full copy, independent"]], linked ? "linked" : "full"),
      copiedField(vm.home, "The same place as the original"),
      h("p", { class: "muted" }, vm.template ? "While there are machines linked to a template, it cannot be deleted or changed." : "It gets its own network address. Snapshots and published ports are not copied."),
      !alone && h("p", { class: "muted" }, vm.template
        ? "Without an initial configuration, the machines of a template whose disks were not prepared for it have the same identity, and may be given the same address."
        : `Its disks believe that they are ${vm.settings.name}. Without an initial configuration, its network cards are connected to nothing until its guest agent has given it another name and identity, which takes a second start. If it has no agent, or it is Windows, connect it on its page.`),
      vm.suspended && h("p", { class: "alert-text" }, "This machine is suspended, and the copy does not have its memory: it will start from the disks as after a power cut."),
      comesProtected(), copyNote(vm)),
    guestFields(guest, inherit ? "Same as the original, with a new host name" : "None", fixed),
  ], "Create", async (f) => {
    if (fixed && f.get("guest") !== "set") throw new Error("The original has a fixed address: set the configuration of the copy");
    const all = named(f.get("name"), Number(f.get("count")));
    if (all.length > 1 && readGuest(f, all[0])?.network.mode === "static") throw new Error("A fixed address can only be in one machine. Choose the automatic one, or make them one by one");
    // One after another: the original is read by one at a time. If one fails, pressing again goes on with it. Closing the window stops here.
    for (; made < all.length && opened.dlg.open; made++) {
      if (all.length > 1) opened.ok.textContent = `Making ${made + 1} of ${all.length}`;
      const g = readGuest(f, all[made]);
      if (g && all.length > 1) g.hostname = host(all[made]);
      try {
        await post(`${vm.url}/clone`, { name: all[made], id: f.get("id") && all.length === 1 ? Number(f.get("id")) : null, linked: f.get("disks") === "linked", locations: readCopied(f), ...(g && { guest: g }) });
      } catch (e) {
        if (all.length === 1) throw e;
        opened.ok.textContent = "Make the rest";
        throw new Error(`${made ? `${made} of ${all.length} are made.` : "None is made."} With ${all[made]}: ${e.message}`);
      }
    }
  }, { wide: true });
  const { name: called, count, id, hostname } = opened.form.elements;
  opened.form.addEventListener("input", (e) => {
    const n = Number(count.value), many = n > 1;
    if (e.target === called || !many) made = 0;
    opened.ok.textContent = many ? `Create ${n}` : "Create";
    opened.form.querySelector("[data-names]").textContent = many && called.value ? `They will be ${called.value}-1 ${n === 2 ? "and" : "to"} ${called.value}-${n}.` : "";
    // Each one has its own.
    id.closest("label").hidden = many;
    hostname.closest("label").hidden = many || hostname.disabled;
  });
  return opened;
}
const named = (name, n) => (n === 1 ? [name] : Array.from({ length: n }, (_, i) => `${name}-${i + 1}`));

const setTemplate = (vm, active) => run(`${vm.url}/template`, { method: "PUT", body: { active } });

/** Actions for the menu of a machine; the ones that do not apply are left out. */
export function templateActions(vm) {
  const live = vm.status !== "stopped", pending = vm.backup ? "Wait for its backup" : vm.clone ? "Wait for its copy" : vm.disk_move && "Wait until its disk is moved";
  const busy = live ? "Shut it down first" : pending;
  const node = !everywhere("administrator", "vm-clone") && "It makes another machine, and you cannot create any";
  return {
    clone: vm.clone ? { label: "Cancel copy", icon: "stop", run: () => attempt(api(`${vm.url}/clone/cancel`, { method: "POST" })) }
      : live ? { label: "Copy it as it is now…", icon: "vm", why: node || (vm.sharing ? "It shares its disks with another" : vm.arriving ? "Its own disks are not here yet" : vm.apart && !vm.apart.joined ? "It still has to be another machine" : vm.protected ? "Remove its protection by high availability first" : !vm.disks.length ? "It has no disks" : vm.disks.some((d) => d.encrypted) ? "Its disks are encrypted: shut it down to copy it" : pending), run: () => attempt(copyRunning(vm)) }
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
    ...(links?.copies?.length ? [["Copies on its disks", links.copies.flatMap((id, i) => [i ? ", " : "", link(id)])]] : []),
    ...(g ? [["Host name", g.hostname], ["User", g.user], ["Guest address", g.network.mode === "static" ? g.network.address : "DHCP"],
      ...(g.follows_cards === false && vm.settings.networks.length > 1 ? [["Other network cards", h("span", { class: "muted" }, "Not set up by Oxhive. Saving the initial configuration again does it, and the system configures itself as if it were new")]] : [])] : []),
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

/** What it has to be told to use one that is cut short. */
const RESCUE = "zeros for what is missing";
/** In the list, only what somebody has to know. */
const endOf = (i) => ({
  short: () => h("small", { class: "error", title: i.end.problem }, i.end.missing == null ? "Cut short" : `Cut short: ${bytes(i.end.missing)} missing`),
  unusable: () => h("small", { class: "error" }, i.end.problem),
  unknown: () => h("small", { class: "muted" }, "Raw: a cut cannot be ruled out"),
  beyond: () => h("small", { class: "muted", title: i.end.problem }, "Too large to be looked at whole: a cut cannot be ruled out"),
  whole: () => i.end.unmarked && h("small", { class: "muted", title: i.end.unmarked }, "Without the mark of its end"),
})[i.end?.state]?.();

const importDialog = async (image, S) => {
  const [node] = await Promise.all([api(`${S.base}/node`), readyStorage(S)]);
  const short = image.end?.state === "short";
  const notice = h("p", { class: "muted", hidden: true });
  const ova = image.name.toLowerCase().endsWith(".ova");
  const absent = ova ? "From the image" : "";
  const stem = image.name.replace(/\.[^.]+$/, "").slice(0, 63);
  const { form } = openDialog(`Import ${image.name}`, [
    short && h("p", { class: "error" }, `${image.end.problem[0].toUpperCase()}${image.end.problem.slice(1)}.`),
    short && h("p", {}, "To rescue what there is, a machine can be made with zeros in the place of what is missing. It may not start, and its files may be damaged without any warning."),
    short && field(`Write "${RESCUE}"`, "rescue", { autocomplete: "off", spellcheck: "false", pattern: RESCUE, title: RESCUE }),
    image.end?.state === "beyond" && h("p", { class: "muted" }, `This image was not looked at whole: ${image.end.problem}. Compare its size with the original: ${image.size.toLocaleString("en-US")} bytes.`),
    image.end?.unmarked && h("p", { class: "muted" }, `${image.end.unmarked}. Its size, to compare with the original: ${image.size.toLocaleString("en-US")} bytes.`),
    image.end?.state === "unknown" && h("p", { class: "muted" }, `A raw image does not say where it ends, so a cut cannot be ruled out. Compare its size with the original: ${image.size.toLocaleString("en-US")} bytes.`),
    group("Machine",
      field("Name", "name", { ...NAME, required: !ova, placeholder: absent, value: ova ? "" : stem }),
      field("Processor", "cores", { type: "number", min: 1, max: 128, required: !ova, placeholder: absent, value: ova ? "" : 2 }, "cores"),
      field("Memory", "memory", { type: "number", min: 0.0625, max: 1024, required: !ova, placeholder: absent, value: ova ? "" : 2, step: "any" }, "GiB"),
      select("Made for", "arch", processorsOf(node), ownOf(node)), notice,
      select("Firmware", "firmware", [...(ova ? [["", "From the image"]] : []), ["bios", "Legacy BIOS"], ...(node.uefi_supported ? [["uefi", "UEFI"]] : [])], ova ? "" : "bios"),
      select("Disk bus", "bus", [...(ova ? [["", "From the image"]] : []), ["sata", "SATA, most compatible"], ["virtio", "VirtIO, fastest"], ["pvscsi", "PVSCSI, as in VMware"]], ova ? "" : "sata"),
      locationField(S),
      h("p", { class: "muted" }, h("span", { "data-pc": "" }, "Choose the firmware the system was installed with. "), "The disks are converted and the uploaded file is deleted at the end.")),
    guestFields(null, "None"),
  ].filter(Boolean), short ? "Import what there is" : "Import", (f) => {
    const number = (k) => (f.get(k) ? Number(f.get(k)) : null);
    // Without waiting for it: the progress is on the page.
    attempt(post(`${S.base}/imports/${encodeURIComponent(image.name)}`, {
      name: f.get("name") || null, cores: number("cores"), memory_mib: number("memory") && Math.round(number("memory") * 1024), ...readArch(f), firmware: f.get("firmware") || null, bus: f.get("bus") || null, locations: [readLocation(f)], guest: readGuest(f, f.get("name") || stem), ...(short && f.get("rescue") === RESCUE && { missing_as_zeros: true }),
    }));
  }, { wide: true, danger: short });
  form.elements.arch.addEventListener("change", () => {
    const arch = form.elements.arch.value, arm = isArm({ arch });
    notice.textContent = processorNotice(node, arch);
    notice.hidden = !notice.textContent;
    fitTo(form, arm);
    if (!arm) form.elements.bus.value = ova ? "" : "sata";
  });
  if (ownOf(node) === "aarch64") form.elements.arch.dispatchEvent(new Event("change"));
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
      { id: "name", label: "Name", value: (i) => i.name, sig: (i) => `${i.name} ${checkedAs(far.of(i.name))} ${JSON.stringify(i.end ?? null)} ${i.size}`, cell: (i) => [h("span", { class: "name", title: i.name }, i.name), unchecked(far.of(i.name)), endOf(i), h("small", { class: "only-narrow" }, bytes(i.size))] },
      { id: "checked", label: "Checked", hide: "narrow", value: (i) => checkedAs(far.of(i.name)) },
      { id: "size", label: "Size", num: true, hide: "narrow", value: (i) => i.size, cell: (i) => bytes(i.size) },
      { id: "act", label: "", value: () => 0, sig: (i) => (i.progress ? `${i.progress.comparing ?? ""} ${Math.round(share(i.progress))}` : ""), cell: (i) => (i.progress
        ? h("span", { class: "use" }, `${i.progress.comparing ? "Comparing with the image" : "Importing"}, ${pct(share(i.progress))}`, meter(share(i.progress), true), btn("Cancel", () => attempt(api(`${url(i)}/cancel`, { method: "POST" })), "plain"))
        : [btn("Create machine…", () => attempt((i.backup ? backupDialog : importDialog)(i, S)), "plain"), btn("Delete…", () => remove(i), "plain")]) },
    ],
    empty: () => h("p", {}, `Upload a disk, an exported machine or a backup of Proxmox VE (${KINDS.join(", ")}), download one from its address, or drop it here.`),
  });
  const load = async () => list.set(await api(`${S.base}/imports`));
  const far = downloads(S, async () => {}, disks);
  const other = originPanel(S, () => api(`${S.base}/imports`));

  /** It is opened while it arrives, so how much its disks will take is not known before. */
  async function upload(file) {
    if (!isBackup(file.name)) return send(file);
    const look = await lookAt(`${S.base}/imports/look`, file, 2 ** 21), most = look.disks.reduce((a, d) => a + d, 0);
    openDialog(`Upload ${file.name}`, [
      h("p", {}, "It is opened while it arrives, so it is not kept twice: it takes what its disks have written, which is known only at the end."),
      h("dl", { class: "facts" }, [["Machine", look.name], ["The file", bytes(file.size)], ["Its disks", `Up to ${bytes(most)}${look.disks.length > 1 ? `, in ${look.disks.length} disks` : ""}`], ["Can be used here", bytes(look.free)]].map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v)))),
      most > look.free && h("p", { class: "error" }, "If its disks are full they do not fit here."),
      h("p", { class: "muted" }, "1 GiB is always left free besides. If there is no more room it stops, says so and leaves nothing. To put a disk in another location it is copied there afterwards."),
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
