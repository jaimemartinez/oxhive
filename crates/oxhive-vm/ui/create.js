// A new machine: what only the person knows is asked, and the rest is chosen from the system and
// said before accepting. The disc can be uploaded on the way.

import { PROCESSORS, discFor, fitTo, guessed, isArm, ownOf, processorNotice, processorOf, processorsOf, readArch, trustNotice } from "./arm.js";
import { armSystems, newArm } from "./arm-fast.js";
import { api, attempt, btn, bytes, fail, field, h, openDialog, plural, select } from "./lib.js";
import { guess } from "./discs.js";
import { loadSystems, recommended, systemField, videoOf } from "./systems.js";
import { ANDROID, androidDisc, androidHints, armField, readAndroid, shapeField } from "./android.js";
import { seenFields } from "./guest-tools.js";
import { adopt, fleet, reached } from "./nodes.js";
import { networkNames } from "./networks.js";
import { readyStorage } from "./storage.js";
import { copy } from "./templates.js";
import { everywhere, limitTo, loadMe, projects } from "./users.js";
import { left, leftText, readProjects } from "./projects.js";
import { fileName, sendFile } from "./upload.js";
import { needMemory } from "./security.js";
import { processorFields, readProcessors } from "./processors.js";
import { NAME, autostartGroup, diskFields, group, networkGroup, post, putNics, readDisk, readSettings, sizeFields, startupFields, tagsField } from "./settings.js";

/** The nodes where a machine can be created now. */
export const makers = () => fleet.list().filter((N) => reached(N) && limitTo(N.limit, () => everywhere("administrator", "vm-create") || projects().length > 0));
const anywhere = (N) => limitTo(N.limit, () => everywhere("administrator", "vm-create"));
/** NAT goes wherever the node goes. */
const nat = (N) => limitTo(N.limit, () => everywhere("administrator", "network-use") || anywhere(N));

/** A name nobody has, from the system. */
function suggest(id, taken) {
  if (!id || recommended(id)?.words?.includes("generic")) return "";
  const base = id.replace(/^(ubuntu|fedora)-server$/, "$1");
  for (let i = 1; ; i++) { const name = i === 1 ? base : `${base}-${i}`; if (!taken.has(name)) return name; }
}

async function about(N) {
  const inside = !anywhere(N);
  const [isos, node, names, mine, , systems, kinds] = await Promise.all([api(`${N.base}/isos`), api(`${N.base}/node`), networkNames(N), inside ? readProjects() : [], readyStorage(N), loadSystems(N), readProcessors(N)]);
  return { isos, node, names, systems, kinds, mine: mine.filter((p) => p.create), inside };
}

/** `at` is where it is proposed; with several nodes another can be chosen there. */
export const newVm = (at) => attempt((async () => {
  const nodes = makers();
  let N = nodes.includes(at) ? at : nodes[0];
  if (!N) throw new Error("There is no node where you can create a machine now");
  let read = await about(N), sending = null, typed = false, turn = 0;
  // Where the processor is chosen, if the disc does not say it.
  let recheck = () => {};
  const body = h("div", { class: "fields inner" });

  const dialog = openDialog("New machine", body, "Create and start", async (f) => {
    const [kind, ...rest] = f.get("source").split(":"), id = rest.join(":");
    if (kind === "template") { setTimeout(() => attempt(copy(N.vms.find((v) => v.id === Number(id)), true, f.get("name")))); return; }
    if (kind === "arm") { setTimeout(() => newArm(N, f.get("name"))); return; }
    if (kind === "import") { location.hash = `${N.link}/imports`; return; }
    let iso = kind === "iso" ? id : null;
    if (kind === "upload") {
      if (!sending) throw new Error("Choose the file of the disc first");
      if (!await sending.done) throw new Error("The upload was cancelled");
      iso = sending.name;
      const disc = (await api(`${N.base}/isos`)).find((i) => i.name === iso), is = processorOf(disc, read.node);
      if (disc && !sending.seen && (is !== f.get("arch") || f.get("firmware") === "uefi" && disc.firmware && !disc.firmware.includes("uefi"))) { sending.seen = true; if (is === f.get("arch")) { recheck(disc); throw new Error("This disc does not start with UEFI: choose Legacy BIOS in More settings, and accept again."); } if (recheck(disc)) throw new Error(is ? `This disc is for ${PROCESSORS[is]}: the settings have changed. Look at them and accept again.` : "Say which processor this disc is for, and accept again."); }
    }
    const list = () => api(`${N.base}/vms`), before = new Set((await list()).map((v) => v.id)), settings = { ...readSettings(f), iso, ...readArch(f) };
    if (read.systems.older || kind === "android") delete settings.os;
    if (read.inside) settings.tags = [...new Set([f.get("project"), ...settings.tags])];
    await post(`${N.base}/vms`, { settings, disks: [readDisk(f)], ...(kind === "android" ? { android: readAndroid(f) } : {}) });
    const now = await list(), vm = now.find((v) => !before.has(v.id) && v.settings.name === settings.name);
    if (!vm) return;
    // What they may do on it came with it.
    if (read.inside) await loadMe();
    // Its page is opened now, without waiting for the next refresh to know it.
    N.vms = now;
    adopt(N);
    // It is already there: if it does not start, its own page is the place to see it.
    if (f.get("start")) await post(`${N.base}/vms/${vm.id}/power/start`).catch(fail);
    location.hash = `${N.link}/vm/${vm.id}`;
  }, { wide: true, onclose: () => sending?.cancel() });

  function nodeField() {
    const el = select("Node", "node", nodes.map((x, i) => [String(i), `${x.name}, ${bytes(Math.max(0, x.node.memory_total - x.node.memory_used))} of memory free`]), String(nodes.indexOf(N)));
    el.querySelector("select").addEventListener("change", async (e) => {
      const mine = ++turn, to = nodes[Number(e.target.value)];
      dialog.ok.disabled = true;
      try {
        const r = await about(to);
        if (mine !== turn) return;
        sending?.cancel();
        const name = dialog.form.elements.name.value;
        [N, read, sending] = [to, r, null];
        draw(name);
      } catch (err) { if (mine === turn) { dialog.error.textContent = err.message; e.target.value = String(nodes.indexOf(N)); } }
      if (mine === turn) dialog.ok.disabled = false;
    });
    return el;
  }

  function draw(old = "") {
    // A project does not include the images of the node.
    const images = limitTo(N.limit, () => everywhere("administrator", "images-manage"));
    const { isos, node, names, systems, kinds, mine, inside } = read, { form } = dialog, get = (k) => form.elements[k];
    const templates = inside ? [] : N.vms.filter((v) => v.template), taken = new Set(fleet.vms().map((v) => v.settings.name));
    const opt = (v, t) => h("option", { value: v }, t);
    const source = h("select", { name: "source" }, isos.length > 0 && h("optgroup", { label: "Installation discs" }, isos.map((i) => opt(`iso:${i.name}`, i.name))),
      node.android && h("optgroup", { label: "Ready to use" }, opt("android", "Android (LineageOS)")),
      templates.length > 0 && h("optgroup", { label: "Templates" }, templates.map((v) => opt(`template:${v.id}`, v.settings.name))),
      h("optgroup", { label: "Something else" }, !inside && armSystems(node).length > 0 && opt("arm", "Linux for ARM, made by Oxhive…"), images && opt("upload", "A disc on this computer…"), images && opt("import", "A disk or machine from another platform…"), opt("none", "Nothing for now")));
    const file = h("input", { type: "file", accept: ".iso", hidden: true, onchange: () => { if (file.files[0]) take(file.files[0]); file.value = ""; } });
    const progress = h("span", { class: "grow", role: "status" }, "An ISO file. It can also be dropped here"), pick = btn("Choose…", () => file.click());
    const upload = h("div", { class: "row", hidden: true }, h("span", {}, "File"), h("div", { class: "line" }, pick, progress, file));
    const system = systemField(systems.list, "linux"), back = h("div", { class: "hints", hidden: true }, h("div", {}, btn("Back to what is recommended", () => { propose(get("system").value); sync(); }, "plain")));
    system.must();
    const processor = select("Made for", "arch", processorsOf(node), ownOf(node));
    const warn = h("div", { class: "hints", role: "status" }), whole = h("p", { class: "muted", hidden: true }), summary = h("span", { class: "muted" });
    const more = h("details", { class: "more" }, h("summary", {}, "More settings ", summary), h("div", { class: "fields inner" },
      group("Disk", diskFields(N, 0, true)), group("Startup", startupFields(null, node)), group("Screen", seenFields(null)), networkGroup(nat(N) ? [{ mode: "user" }] : names.length ? [{ mode: "named" }] : [], [], node, names), autostartGroup(null), processorFields(kinds, null) ?? "", group("To find it", tagsField([]))));
    const start = h("label", { class: "check" }, h("input", { type: "checkbox", name: "start", value: "1", checked: true }), h("span", {}, "Start it when it is created"));
    const project = inside && select("Project", "project", mine.map((p) => [p.tag, p.tag]), mine[0]?.tag), chosenProject = () => mine.find((p) => p.tag === get("project")?.value), rest = h("p", { class: "muted" });
    const shape = shapeField(), translator = armField();
    const own = [project, project && rest, processor, system.el, shape, sizeFields(null, node, 32), translator, back, warn, more, start].flat().filter(Boolean);
    const name = field("Name", "name", { maxlength: 63, ...NAME, value: old, autocomplete: "off", oninput: (e) => { typed = Boolean(e.target.value); } });
    body.replaceChildren(...[nodes.length > 1 && nodeField(), h("label", {}, h("span", {}, "Install from"), h("span", { class: "control" }, source)), upload, whole, name, ...own].filter(Boolean));

    const discName = () => (source.value.startsWith("iso:") ? source.value.slice(4) : source.value === "upload" && sending?.name || "");
    /** The best values for a system, never more than the node can give. */
    function propose(id) {
      const s = id === "android" ? ANDROID : recommended(id), put = (k, v) => { const e = get(k); if (e && !e.disabled) e.value = v; };
      const p = chosenProject(), fit = (n, key, by = 1) => { const l = p ? left(p, key) : null; return l === null ? n : Math.max(1, Math.min(n, Math.floor(l / by))); };
      put("cores", fit(Math.min(s.cores, node.cores), "cores"));
      // Half of a small node is not enough for some: they get what they cannot do without.
      put("memory", fit(Math.min(s.memory_mib / 1024, Math.max(1, Math.floor(node.memory_total / 2 ** 31), (s.least?.[1] ?? 0) / 1024)), "memory_mib", 1024));
      put("size", fit(s.disk_gib, "disk_gib"));
      put("bus", s.bus);
      put("pointer", s.pointer);
      put("tools", s.tools ? "on" : "");
      put("sound", s.sound ? "on" : "");
      put("firmware", node.uefi_supported && !onlyBios() ? s.firmware : "bios");
      put("secure_boot", s.secure_boot ? "on" : "");
      put("tpm", s.tpm ? "on" : "");
      // An older node would not understand another one.
      putNics(form, systems.older ? "virtio" : s.card);
      put("card", videoOf(s, get("firmware").value));
      get("firmware").dispatchEvent(new Event("change"));
      seenAs = get("card").value;
      proposed = values();
    }
    /** With which firmwares the disc starts, if it is known. */
    let starts = null;
    const onlyBios = () => Boolean(starts?.includes("bios") && !starts.includes("uefi"));
    /** What a system decides, as it is now in the form. */
    const values = () => JSON.stringify(["cores", "memory", "size", "bus", "pointer", "tools", "sound", "firmware", "secure_boot", "tpm"].map((k) => get(k)?.value).concat(get("card").value === seenAs, [...form.querySelectorAll("[name=model]")].map((e) => e.value)));
    let proposed = "";
    /** The video card that was proposed: another one is of the person. */
    let seenAs = "";
    /** With BIOS the screen of a BSD is black or cut with the VirtIO one. */
    function screenFor() {
      const r = recommended(get("system").value);
      if (r?.video_bios && get("card").value === seenAs) seenAs = get("card").value = videoOf(r, get("firmware").value);
    }
    /** While the person has to choose, what the disc says. */
    let asked = null;
    /** With `arch` null, the person is asked. Returns whether there is something new to look at. */
    function runOn(arch, first = ownOf(node), disc = {}) {
      const was = get("arch").value, before = asked;
      asked = arch === null ? discFor(disc) : null;
      get("arch").value = arch ?? first;
      return was !== get("arch").value || asked !== null && before === null;
    }
    recheck = (disc) => {
      const look = runOn(processorOf(disc, node), get("arch").value, disc);
      starts = disc.firmware ?? null;
      sync();
      return look;
    };
    const rename = () => { if (!typed) get("name").value = suggest(get("system").value, taken); };
    /** What everything depends on is not supposed: a disc for Windows on a machine for Linux finds no disk to install on. */
    function insert(disc, firmware) {
      starts = firmware ?? null;
      const id = guess(disc, systems.list, starts);
      system.choose(id);
      if (id) propose(id);
      rename();
    }
    async function take(f) {
      if (!f.name.toLowerCase().endsWith(".iso")) { progress.replaceChildren(h("span", { class: "error" }, `${f.name} is not an ISO file`)); return; }
      sending?.cancel();
      sending = null;
      if (isos.some((i) => i.name === fileName(f))) { source.value = `iso:${fileName(f)}`; chosen(); return; }
      const mine = sending = sendFile(`${N.base}/isos`, f, (n, all) => { if (mine === sending) progress.textContent = `${mine.name}, ${Math.floor((n / all) * 100)}% of ${bytes(all)}`; });
      progress.textContent = mine.name;
      insert(mine.name);
      runOn(guessed(mine.name, node));
      sync();
      try { if (await mine.done && mine === sending) progress.textContent = `${mine.name}, uploaded`; } catch (e) { if (mine === sending) { sending = null; progress.replaceChildren(h("span", { class: "error" }, e.message)); } }
    }

    function sync() {
      const [kind] = source.value.split(":"), other = ["template", "import", "arm"].includes(kind), v = (k) => get(k)?.value;
      upload.hidden = kind !== "upload";
      whole.hidden = !other;
      whole.textContent = kind === "arm" ? "Debian or Ubuntu with programs for ARM and a kernel of the kind of this node: only the programs are translated, and the drives and the network go at full speed. Next, its size and who comes in can be set." : kind === "template" ? "It gets the size and the settings of the template. Next, its user and its address can be set." : "Disks and exported machines (OVA, VMDK, VHD, QCOW2) are uploaded in Images, and become machines there.";
      own.forEach((el) => { el.hidden = other; el.querySelectorAll("input, select, textarea").forEach((x) => { if (other) { x.dataset.was ??= String(x.disabled); x.disabled = true; } else if (x.dataset.was) { x.disabled = x.dataset.was === "true"; delete x.dataset.was; } }); });
      processor.hidden = other || asked === null;
      name.hidden = get("name").disabled = kind === "import";
      const empty = kind === "none", android = kind === "android";
      shape.hidden = translator.hidden = get("shape").disabled = get("translator").disabled = !android;
      if (android) system.el.hidden = true;
      more.querySelectorAll("fieldset").forEach((g) => { if (/^(Startup|Screen)/.test(g.querySelector("legend")?.textContent)) g.hidden = android; });
      if (!other) { start.hidden = get("start").disabled = empty; }
      dialog.ok.textContent = kind === "template" || kind === "arm" ? "Continue" : kind === "import" ? "Go to Import" : !empty && get("start").checked ? "Create and start" : "Create";
      if (other) return;
      const arm = isArm({ arch: v("arch") });
      fitTo(form, arm);
      const unused = node.memory_total - node.memory_used, free = N.storage.find((l) => (l.name ?? "") === (v("location") ?? ""))?.free, sec = node.security, uefi = v("firmware") === "uefi";
      const lacks = !arm && v("system") === "windows-11" ? [sec.secure_boot_missing && "Secure Boot", sec.tpm_missing && "a TPM"].filter(Boolean) : [];
      const p = chosenProject(), full = p && [["machines", 1], ["cores", Number(v("cores"))], ["memory_mib", v("memory") * 1024], ["disk_gib", Number(v("size"))]].some(([k, n]) => left(p, k) !== null && n > left(p, k));
      if (p) rest.textContent = `Left in this project: ${leftText(p)}`;
      const r = android ? null : recommended(v("system")), slow = ![undefined, "", "virtio"].includes(form.querySelector("[name=model]")?.value);
      back.hidden = !r || values() === proposed;
      const hints = [
        ...(android ? androidHints(node, get("translator").checked) : []),
        kind === "iso" && androidDisc(source.value.slice(4)),
        inside && !N.storage.length && "You have no place for its disk yet: ask an administrator for a storage location, or for the data folder.",
        full && "This does not fit in what is left of the project: make it smaller, or ask an administrator for more.",
        asked !== null && !empty && (asked ? `This disc is for ${asked}: choose the processor of the machine.` : "This disc does not say which processor it is for: choose it."),
        !android && !v("system") && `${empty ? "" : "The name of this disc does not say which system it has. "}Choose it in System: the disk, the firmware and the screen of the machine depend on it.`,
        processorNotice(node, v("arch"), nodes),
        trustNotice(node, v("arch")),
        arm && r?.system !== "windows" && armSystems(node).length > 0 && "If any Linux for ARM will do, choose “Linux for ARM, made by Oxhive” above: its drives and its network are not translated, and it can compile C and C++ almost as fast as this node.",
        arm && r?.system === "windows" && "Windows for ARM cannot be installed yet: its installer has no drivers for the disks and the screen of this machine.",
        lacks.length && `The Windows 11 installer will refuse this machine: this node cannot provide ${lacks.join(" or ")}. More settings says why.`,
        !arm && r?.system === "windows" && `When the screen asks to press a key to boot from the disc, press one.${slow ? "" : ` Windows has no driver for this network card: when it asks for a network, change the disc for the one with the VirtIO drivers${systems.older ? "" : ". Or choose another card, slower, in More settings"}.`}`,
        r?.note,
        !empty && !arm && starts?.length === 0 && "This disc starts only with a UEFI of 32 bits, and that of a machine is of 64: use another disc of the same system.",
        !empty && !arm && onlyBios() && (uefi ? "This disc does not start with UEFI: choose Legacy BIOS in More settings." : r?.firmware === "uefi" && "The machine has Legacy BIOS because this disc does not start with UEFI."),
        !arm && r?.id.endsWith("-32") && (uefi ? `${r.name} does not start with UEFI, which is of 64 bits here: choose Legacy BIOS in More settings.` : "The machine has Legacy BIOS because UEFI is of 64 bits here."),
        r?.most_mib && v("memory") * 1024 > r.most_mib && `${r.name} may not use more than ${r.most_mib / 1024} GiB of memory: the rest would be lost.`,
        r?.tried === "no" && !r.words?.includes("generic") && `We have not tried ${r.name} here: what is proposed comes from what is known of it.`,
        Number(v("cores")) > node.cores && `The node has ${plural(node.cores, "core")}, less than that.`,
        v("memory") * 2 ** 30 > node.memory_total ? `The node has ${bytes(node.memory_total)} of memory: with more than that it will not start.` : v("memory") * 2 ** 30 > unused && `Only ${bytes(unused)} of memory are free now.`,
        free != null && v("size") * 2 ** 30 > free && `Only ${bytes(free)} are free where the disk goes. It takes up space as it is written to, and the machine is paused if none is left.`,
        empty && "Without a disc there is nothing to start yet. It can be put in later, in its settings.",
      ].filter(Boolean);
      if (warn.dataset.key !== hints.join()) { warn.dataset.key = hints.join(); warn.replaceChildren(...hints.map((t) => h("p", {}, t))); }
      const nets = [...form.querySelectorAll("[name=net]")].map((e) => e.selectedOptions[0].textContent);
      summary.textContent = [uefi ? "UEFI" : "Legacy BIOS", uefi && v("secure_boot") === "on" && "Secure Boot", uefi && v("tpm") === "on" && "TPM", `${v("bus") === "sata" ? "SATA" : "VirtIO"} disk`,
        nets.length ? `network by ${[...new Set(nets)].join(" and ")}` : "no network", v("autostart") ? "starts with the node" : "started by hand"].filter(Boolean).join(", ");
    }
    let was = "";
    function chosen() {
      const disc = source.value.startsWith("iso:") && isos.find((i) => i.name === source.value.slice(4));
      starts = null;
      if (disc) insert(disc.name, disc.firmware);
      // It is asked when there is a file with a name.
      else if (source.value === "upload" && !get("system").value) { system.choose("linux"); propose("linux"); }
      if (source.value === "android") {
        // It is not asked, and what is not seen must not stop the form.
        if (!get("system").value) system.choose("linux");
        propose("android");
        if (!typed) get("name").value = suggest("android", taken);
      }
      else if (was === "android" && !disc) propose(get("system").value || "linux");
      was = source.value;
      runOn(disc ? processorOf(disc, node) : source.value === "none" && node.arm ? null : ownOf(node), disc ? guessed(disc.name, node) : undefined, disc || undefined);
      sync();
    }
    source.addEventListener("change", chosen);
    processor.querySelector("select").addEventListener("change", () => { propose(get("system").value); sync(); });
    get("system").addEventListener("change", (e) => { propose(e.target.value); if (source.value.startsWith("iso:")) rename(); sync(); });
    get("firmware").addEventListener("change", screenFor);
    body.oninput = body.onchange = body.onclick = () => sync();
    // A field that is wrong inside a closed part would stop everything without saying where.
    more.addEventListener("invalid", () => { more.open = true; }, true);
    body.ondragover = (e) => e.preventDefault();
    body.ondrop = (e) => { e.preventDefault(); const f = e.dataTransfer.files[0]; if (f && images) { source.value = "upload"; sync(); take(f); } };
    propose("linux");
    source.value = isos.length ? `iso:${isos[0].name}` : images ? "upload" : "none";
    chosen();
    (isos.length || !images ? get("name") : pick).focus();
    if (isos.length) get("name").select();
  }
  draw();
  needMemory(dialog.form);
})());
