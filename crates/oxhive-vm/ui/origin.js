// Machines brought from Proxmox VE, ESXi or vCenter: what there is there, what can come and what will be
// different is said before anything comes. The other platform is only read.

import { api, attempt, btn, bytes, field, h, mib, openDialog, pct, plural, redraw, run, select } from "./lib.js";
import { networkNames } from "./networks.js";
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

/** What a person has to compare before trusting it. */
function shownCertificate(r) {
  return [h("h3", {}, "Its certificate"), h("p", {}, `${r.why}. Nothing has been sent yet. Look there at the fingerprint of its certificate, and go on only if it is this one.`),
    h("dl", { class: "facts" }, [["SHA-256", r.certificate.sha256], ["SHA-1", r.certificate.sha1]].map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v.split(":").flatMap((x, i) => (i ? [":", h("wbr"), x] : [x]))))))];
}

const share = (p) => (p.total ? Math.min(100, (p.done / p.total) * 100) : 0);

/** Where each of its network cards goes here. A network with the same name is proposed. */
function cardChoices(d, names, bridges) {
  const all = d.cards.slice(0, 8).map((c, i) => {
    const same = c.network && names.find((n) => n.toLowerCase() === c.network.toLowerCase());
    const where = select(`Card ${i + 1}`, `net${i}`, [["user", "NAT"], ...names.map((n) => [`n:${n}`, `Network ${n}`]), ...(bridges ? [["bridge", "Bridge"]] : []), ["", "It does not come"]], same ? `n:${same}` : "user");
    where.append(h("small", { class: "help" }, [c.network ? `There it is on ${c.network}` : "There it is not connected", c.model].filter(Boolean).join(", ")));
    const bridge = field("Bridge name", `bridge${i}`, { required: false, maxlength: 15, autocomplete: "off", spellcheck: "false" });
    const keep = c.address && h("label", { class: "check" }, h("input", { type: "checkbox", name: `keep${i}` }), h("span", {}, `Keep its hardware address, ${c.address}`));
    const choice = where.querySelector("select"), sync = () => { bridge.hidden = choice.value !== "bridge"; if (keep) keep.hidden = !choice.value; };
    choice.addEventListener("change", sync);
    sync();
    return { el: [where, bridge, keep], choice, sync, keep: keep && keep.querySelector("input"), bridge: bridge.querySelector("input") };
  });
  return {
    el: all.length > 0 && h("fieldset", {}, h("legend", {}, "Network"), all.flatMap((c) => c.el)),
    set: (to, keep) => all.forEach((c) => { if (to !== null) { c.choice.value = to; c.sync(); } if (keep !== null && c.keep) c.keep.checked = keep; }),
    read: () => all.flatMap((c, card) => {
      const to = c.choice.value;
      if (!to) return [];
      if (to === "bridge" && !c.bridge.value.trim()) throw new Error("Write the name of the bridge");
      return [{ card, keep_address: Boolean(c.keep?.checked), ...(to === "bridge" ? { mode: "bridge", bridge: c.bridge.value.trim() } : to === "user" ? { mode: "user" } : { mode: "named", network: to.slice(2) }) }];
    }),
  };
}

const ADDRESS = "Keep a hardware address only if the machine there will not run again on the same network: two with the same one disturb each other.";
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
        found.replaceChildren(...shownCertificate(r));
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

  /** What there is of a machine there, and what is chosen for it here. `files`: the images that are in this node. */
  function part(m, d, files, names, bridges) {
    const label = (x) => [x.name, x.size && bytes(x.size)].filter(Boolean).join(", ");
    const ready = !d.why_not && (d.fetch || files.length >= d.disks.length), cards = cardChoices(d, names, bridges);
    const rows = [["There", [m.name, m.place && h("small", {}, `On ${m.place}`)]], ["Processor and memory", `${plural(d.cores, "core")}, ${mib(d.memory_mib)}`], ["Firmware", [d.uefi ? "UEFI" : "Legacy BIOS", d.secure_boot && h("small", {}, "With Secure Boot")]],
      ...d.disks.map((x) => [x.name, [x.size ? bytes(x.size) : "Its size is not known", x.there && h("small", {}, x.there)]]),
      ...d.cards.map((c) => ["Network card", [c.network ?? "Not connected", h("small", {}, [c.model, c.address].filter(Boolean).join(", "))]])];
    const text = d.why_not ? `${d.why_not}.` : d.fetch ? "Its disks come from there straight to this node."
      : ready ? "Choose the file of each disk. If it goes on running there after they were exported, what it wrote later is not in them." : "Export its disks to files there and upload them to this page: then the file of each one is chosen here.";
    const images = !d.fetch && ready ? d.disks.map((x, i) => select(label(x), `image${i}`, [["", "Choose its file"], ...files.map((n) => [n, n])], "")) : [];
    return {
      m, d, ready, cards, images,
      about: [h("p", { class: d.why_not ? "error" : "" }, text), h("dl", { class: "facts" }, rows.map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v)))),
        d.left.length > 0 && [h("h3", {}, "What does not come"), h("ul", { class: "notes" }, d.left.map((t) => h("li", {}, `${t}.`)))],
        h("h3", {}, "What will be different"), h("ul", { class: "notes" }, d.changes.map((t) => h("li", {}, `${t}.`)))],
      read() {
        const chosen = images.map((e) => e.querySelector("select").value);
        if (chosen.some((x) => !x)) throw new Error(`Choose the file of each disk of ${m.name}`);
        return { images: chosen, networks: cards.read() };
      },
    };
  }

  /** All of them, or none if there is no room for all. Each one goes on by itself from there. */
  async function bring(all) {
    const files = all.flatMap((x) => x.body.images);
    if (new Set(files).size < files.length) throw new Error("Two disks have the same file");
    const room = await api(`/origins/${now.id}/room`, { method: "POST", body: { machines: all.map(({ m, body: { images: i, locations } }) => ({ machine: m.key, images: i, locations })) } });
    const short = room.places.find((p) => !p.fits);
    if (short) throw new Error(`There is not enough space in ${short.place}: ${all.length === 1 ? "it needs" : "they need"} ${bytes(short.needs)}, and it has ${bytes(short.free)} free. 1 GiB is always left free`);
    for (const { m, body } of all) {
      coming++;
      attempt(run(url(m), { method: "POST", body }).finally(() => { coming--; asked = 0; }));
    }
    asked = 0;
  }

  async function about() {
    const [found, names, node] = await Promise.all([images(), networkNames(S), api(`${S.base}/node`), readyStorage(S)]);
    return [found.filter((i) => !i.backup && !i.name.toLowerCase().endsWith(".ova") && !i.progress).map((i) => i.name), names, node.bridge_supported];
  }

  async function look(m) {
    const [d, rest] = await Promise.all([api(url(m)), about()]);
    const p = part(m, d, ...rest), { ready } = p;
    const name = m.name.replace(/[^A-Za-z0-9._-]+/g, "-").replace(/^[^A-Za-z0-9]+/, "").slice(0, 63);
    openDialog(`Bring ${m.name}`, [
      p.about,
      ready && [h("h3", {}, "The machine here"), field("Name", "name", { maxlength: 63, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore", value: name, autocomplete: "off" }),
        p.images, locationField(S), p.cards.el, p.cards.el && h("p", { class: "muted" }, ADDRESS)],
      h("p", { class: "muted" }, "The machine there stays as it is. When this one works, whoever takes care of that one decides what to do with it. Do not let both run at once on the same network."),
    ], ready ? "Bring" : "Close", (f) => (ready ? bring([{ m, body: { name: f.get("name"), ...p.read(), locations: [readLocation(f)] } }]) : undefined), { wide: true, only: !ready });
  }

  /** Several in one window: what is common once, and what is of each one below. */
  async function lookAll(list) {
    const rest = await about(), all = [], [, names, bridges] = rest;
    // One after another: some platforms attend few requests at once.
    for (const m of list) all.push(await api(url(m)).then((d) => part(m, d, ...rest), (e) => ({ m, why: e.message })));
    const good = all.filter((p) => p.ready), size = (p) => p.d.disks.reduce((n, x) => n + (x.size ?? 0), 0);
    const common = select("Network of all", "common", [["*", "As it is chosen for each one"], ["user", "NAT"], ...names.map((n) => [`n:${n}`, `Network ${n}`])], "*"), to = common.querySelector("select");
    to.addEventListener("change", () => { if (to.value !== "*") good.forEach((p) => p.cards.set(to.value, null)); });
    const keep = h("input", { type: "checkbox", onchange: () => good.forEach((p) => p.cards.set(null, keep.checked)) });
    openDialog(`Bring ${plural(list.length, "machine")}`, [
      h("p", {}, good.length ? `${plural(good.length, "machine")} can come, with ${bytes(good.reduce((n, p) => n + size(p), 0))} in disks. Two come at a time and the others wait. If one fails, the others go on.` : "None of them can come now."),
      good.length > 0 && [h("h3", {}, "For all of them"), locationField(S), common, h("label", { class: "check" }, keep, h("span", {}, "Keep the hardware address of every card", h("small", {}, ADDRESS)))],
      h("h3", {}, "Each one"),
      all.map((p) => h("details", { class: "more" }, h("summary", {}, p.m.name, " ", h("span", { class: "muted" }, p.ready ? bytes(size(p)) : "It does not come")),
        h("div", { class: "fields inner" }, p.why ? h("p", { class: "error" }, p.why) : [p.about, p.ready && [p.images, p.cards.el]]))),
      h("p", { class: "muted" }, "The machines there stay as they are. Do not let one run there and here at once on the same network."),
    ], good.length ? `Bring ${plural(good.length, "machine")}` : "Close", async (f) => {
      if (!good.length) return;
      await bring(good.map((p) => ({ m: p.m, body: { ...p.read(), locations: [readLocation(f)] } })));
      selected.clear();
      picked();
      there.set(now.machines);
    }, { wide: true, only: !good.length });
  }

  function cell(m) {
    const cancel = () => btn("Cancel", () => attempt(api(`${url(m)}/cancel`, { method: "POST" })), "plain");
    if (m.arriving?.waiting) return h("span", { class: "use" }, "Waiting for its turn", cancel());
    if (m.arriving) return h("span", { class: "use" }, `Arriving, ${pct(share(m.arriving))}`, meter(share(m.arriving), true), cancel());
    if (m.why_not) return h("small", {}, m.why_not);
    const here = m.here && h("a", { href: `${S.link}/vm/${m.here.id}` }, `Machine ${m.here.id}`);
    return h("span", { class: "use" }, here, m.failed && h("small", { class: "error" }, m.failed), btn("Look…", () => attempt(look(m)), "plain"));
  }

  const selected = new Set(), several = btn("Bring the selected ones…", () => attempt(lookAll(now.machines.filter((m) => selected.has(m.key) && !m.why_not && !m.arriving))), "", { hidden: true });
  const picked = () => { const n = now ? now.machines.filter((m) => selected.has(m.key) && !m.why_not && !m.arriving).length : 0; several.hidden = !n; several.textContent = n === 1 ? "Bring the selected one…" : `Bring the ${n} selected…`; };
  const there = table({
    label: "Machines there", id: (m) => m.key, sort: "name", name: (m) => m.name, selected, onselect: () => picked(),
    columns: [
      { id: "name", label: "Name", value: (m) => m.name, cell: (m) => h("span", { class: "name", title: m.name }, m.name) },
      { id: "state", label: "There", value: (m) => (m.running ? "Not off" : "Off") },
      { id: "place", label: "Node", hide: "narrow", value: (m) => m.place ?? "" },
      { id: "memory", label: "Memory", num: true, hide: "narrow", value: (m) => m.memory_mib, cell: (m) => mib(m.memory_mib) },
      { id: "act", label: "", value: () => 0, sig: (m) => JSON.stringify([m.why_not, m.failed, m.here?.id, m.arriving?.waiting, m.arriving && Math.round(share(m.arriving))]), cell },
    ],
    empty: () => h("p", {}, "That account sees no machine there. It may lack permission to see them."),
  });

  function show(o) {
    now = o;
    el.hidden = rest.hidden = !o;
    if (!o) { key = ""; selected.clear(); picked(); return; }
    there.set(o.machines);
    picked();
    const head = JSON.stringify([o.id, o.name, o.host, o.more]);
    if (head === key) return;
    key = head;
    redraw(el, [h("header", {}, h("h2", {}, `${o.name} on ${o.host}`), several, btn("Disconnect", () => attempt(close()), "plain")),
      ...(o.more.length ? [h("p", { class: "muted fetch" }, `This account can do more than read there (${o.more.slice(0, 4).join(", ")}${o.more.length > 4 ? "…" : ""}). Nothing of that is used, but one that only reads is safer.`)] : []), there.el]);
  }

  return { el, rest, pick, async update() {
    // It is another server: it is not asked all the time, unless something is arriving.
    if (!now || (Date.now() - asked < 15000 && !coming && !now.machines.some((m) => m.arriving || m.here?.arriving))) return;
    asked = Date.now();
    const { id } = now;
    try { const o = await api(`/origins/${id}`); if (now?.id === id) show(o); } catch (e) { if (now?.id === id) { show(null); throw e; } }
  } };
}
