// Saving when somebody else changes the same thing meanwhile. What was shown goes with what is wanted, and the node joins both
// changes. Only what both changed in the same place is asked about, and nothing that was written is lost while it is.

import { api, date, h, mib, openDialog, plural, run, tell } from "./lib.js";

const NAMES = {
  name: "Name", cores: "Processor", memory_mib: "Memory", iso: "Disc in the drive", firmware: "Firmware", boot: "Boot first from", secure_boot: "Secure Boot", tpm: "TPM", autostart: "Automatic start", screen: "Screen",
  cpu: "Processor", disk_gib: "Disk", tasks: "Processes", command: "Command", restart: "Start again if it ends by itself", on: "Which machines", when: "When", zone: "Time zone", cut_minutes: "If a system does not shut down", then: "What is done",
  system: "Prepared for", os: "System inside", note: "Note", give_back: "Its free memory", nested: "Virtual machines inside it", processor: "Kind of processor", importance: "Importance", cpu_share: "Share of the processor", cpu_limit: "Never more than", cpu_guaranteed: "Always at least",
  memory_guaranteed: "Memory that is always its own", disk_limit: "Its disks, never more than", disk_operations: "Operations of its disks", network_limit: "Each network card, never more than", connection_limit: "Open connections of each card", protocols: "Protocols",
};
const LIMITS = new Set(["importance", "cpu_share", "cpu_limit", "cpu_guaranteed", "memory_guaranteed", "disk_limit", "disk_operations", "network_limit", "connection_limit"]);
const onOff = (v) => (v ? "On" : "Off"), some = (v, text) => (v == null ? "Nothing set" : text);
const WORDS = {
  cores: (v) => plural(v, "core"), memory_mib: mib, iso: (v) => v ?? "None", firmware: (v) => (v === "uefi" ? "UEFI" : "Legacy BIOS"), boot: (v) => ({ disk: "Disk", cdrom: "Installation disc", device: "A device of the node" })[v] ?? v,
  secure_boot: onOff, tpm: onOff, autostart: (v) => (v ? `Together with the node, order ${v.order ?? 0}, then waits ${plural(v.delay_secs ?? 0, "second")}` : "By hand"),
  screen: (v) => [`card ${v.card}`, `pointer ${v.pointer}`, v.tools && "clipboard and size", v.sound && "sound"].filter(Boolean).join(", "), system: (v) => (v === "windows" ? "Windows" : v === "android" ? "Android" : "Linux, BSD or another"), os: (v) => v ?? "Not said",
  note: (v) => v || "Empty", give_back: (v) => (v ? "Goes back to the node" : "Stays with the machine"), nested: (v) => (v ? "Yes" : "No"), processor: (v) => ({ shared: "The best that all the nodes have", node: "All that its node has" })[v] ?? v, cpu_share: (v) => some(v, `${v}`), cpu_limit: (v) => some(v, `${v / 100} cores of the node`), cpu_guaranteed: (v) => some(v, `${v / 100} cores of the node`),
  memory_guaranteed: (v) => some(v, mib(v)), disk_limit: (v) => some(v, `${v} MiB per second`), disk_operations: (v) => some(v, `${v} per second`), network_limit: (v) => some(v, `${v} Mbit per second`), connection_limit: (v) => some(v, `${v} at most`), protocols: (v) => (v === "usual" ? "TCP, UDP and ping" : "Any"),
  folders: (v) => (v ? (v.write ? "Shared, and it can write" : "Shared, only to be read") : "Not shared"),
  cpu: (v) => plural(v / 100, "core"), disk_gib: (v) => `${v} GiB`, command: (v) => v.join(" ") || "What the image says", restart: onOff, cut_minutes: (v) => (v ? `Cut its power after ${plural(v, "minute")}` : "Leave it running"),
  env: (v) => (!v ? "Taken away" : v.secret ? (v.value === null ? "A secret, the one that it has" : "A new secret") : v.value || "Empty"), mounts: (v) => (!v ? "Taken away" : `At ${v.path}${v.read_only ? ", only to be read" : ""}`),
  networks: (v) => (!v ? "Taken away" : v.hardware_address != null || v.mac?.address != null ? `${say("networks", { ...v, hardware_address: null, mac: null })}, hardware address ${(v.hardware_address ?? v.mac.address) || "given by Oxhive"}` : v.model && v.model !== "virtio" ? `${say("networks", { ...v, model: null })}, ${v.model}` : v.mode === "nat" ? `NAT${v.ports.length ? `, ports ${v.ports.map((p) => `${p.host}:${p.guest}`).join(", ")}` : ""}` : v.mode === "bridge" ? `Bridge ${v.bridge}` : v.mode === "named" ? [`Network ${v.network}`, v.addresses?.length && `only ${v.addresses.join(", ")}`, v.address && `address ${v.address}`, v.any_address && "any address", v.dhcp_server && "may give addresses"].filter(Boolean).join(", ")
    : `NAT${v.forwards?.length ? `, ports ${v.forwards.map((f) => `${f.host}:${f.guest}`).join(", ")}` : ""}`),
};
const EACH = { tags: "Tag", folders: "Folder", env: "Variable", mounts: "Volume", on: "Machine" };
const nameOf = (c) => (c.field === "networks" ? (typeof c.of === "number" ? `Network card ${c.of + 1}` : c.of === "NAT" ? "Card with NAT" : `Card in ${c.of}`) : c.of !== undefined && EACH[c.field] ? `${EACH[c.field]} ${c.of}` : NAMES[c.field] ?? c.field);
/** `words` are of whoever knows more, such as the names of the machines of a rule. */
const say = (field, v, words = {}) => (words[field] ?? WORDS[field] ?? String)(v);
const who = (c) => (c.yours ? "you, in another window or with a token" : c.by ?? "somebody else"), when = (c) => (c.at ? `, ${date(c.at)}` : "");

/** What others changed and stays, in one line each. */
const kept = (list, words) => list.map((c) => `${nameOf(c)}: ${c.field === "tags" || (c.field === "on" && c.of !== undefined) ? (c.now === null ? "taken away" : "added") : say(c.field, c.now, words)} (${who(c)}${when(c)})`);

/** Asks about each thing that both changed. Gives those of whoever asks that go on; fails if they leave it for later. */
const decide = (what, data, words) => new Promise((ok, no) => {
  let done = false;
  openDialog(`Somebody else changed ${what} too`, [
    h("p", {}, "Nothing is saved yet. Choose what stays. The rest of what you wrote is saved with it."),
    data.clashes.map((c, i) => h("fieldset", {}, h("legend", {}, nameOf(c)), h("p", { class: "muted" }, `It was: ${c.seen == null && c.of !== undefined ? "not there" : say(c.field, c.seen, words)}`),
      ["theirs", "mine"].map((side) => h("label", { class: "check" }, h("input", { type: "radio", name: `side-${i}`, value: side, required: true }),
        h("span", {}, side === "theirs" ? "Keep theirs" : "Put mine", h("small", {}, side === "theirs" ? `${say(c.field, c.theirs, words)} (${who(c)}${when(c)})` : say(c.field, c.mine, words))))))),
    data.theirs?.length > 0 && [h("p", {}, "This changed too, and it stays:"), h("ul", { class: "notes" }, kept(data.theirs, words).map((t) => h("li", {}, t)))],
  ], "Save", async (f) => { done = true; ok(data.clashes.filter((c, i) => f.get(`side-${i}`) === "mine")); }, {
    onclose: () => { if (!done) no(new Error(`Nothing was saved: somebody else changed ${what} too. What you wrote is still here`)); },
  });
});

const KEY = { networks: (c) => c.slot ?? c.network ?? "NAT", env: (e) => e.name, mounts: (m) => m.volume, folders: (f) => f.name };
const putOne = (list, field, of, v) => {
  const its = (x) => KEY[field](x) === of;
  return v === null ? list.filter((x) => !its(x)) : list.some(its) ? list.map((x) => (its(x) ? v : x)) : [...list, v];
};
/** Those that go on, over what the node had already put together. */
function put(joined, mine) {
  const s = structuredClone(joined);
  for (const { field, of, mine: v } of mine) {
    if (LIMITS.has(field)) s.resources = { ...s.resources, [field]: v };
    else s[field] = KEY[field] && of !== undefined ? putOne(s[field] ?? [], field, of, v) : v;
  }
  return s;
}
const putFolders = (joined, mine) => mine.reduce((l, { of, mine: v }) => putOne(l, "folders", of, v), joined);

/** `send(wants, seen)` asks the node once. */
async function save(what, send, wants, seen, over, { quiet = false, words } = {}) {
  const others = new Map();
  for (let tries = 0; ; tries++) {
    try {
      const { theirs = [] } = await send(wants, seen) ?? {};
      for (const c of theirs) others.set(nameOf(c), c);
      if (others.size && !quiet) tell(`Saved. Somebody else had changed ${what} too, and it stays. ${kept([...others.values()], words).join(". ")}`);
      return;
    } catch (e) {
      // It changed once more while it was being saved: the node says now what clashes.
      if (e.status === undefined && /^Nothing was saved, because somebody else/.test(e.message) && tries < 5) continue;
      if (e.status !== 409 || !e.data?.clashes) throw e;
      const mine = await decide(what, e.data, words);
      for (const c of e.data.theirs ?? []) others.set(nameOf(c), c);
      wants = over(e.data.joined, mine);
      seen = e.data.now;
    }
  }
}

/** What whoever changes the settings of a machine has in front. `waits`: with what waits for its next start. */
export function inFront(vm, waits) {
  const s = vm.settings;
  if (!waits || !vm.next || (vm.status === "stopped" && !vm.suspended)) return s;
  return { ...vm.next, name: s.name, tags: s.tags, note: s.note, os: s.os, autostart: s.autostart, resources: s.resources };
}
/** The body to ask with. An earlier version on its node knows nothing of this, and takes what comes. */
export const withSeen = (vm, wants, waits) => (vm.revision === undefined ? wants : { ...wants, seen: inFront(vm, waits) });

/** Saves the settings of a machine as it was given. `at` is when, as the node calls it; `quiet`, when what others changed says nothing. */
export const saveSettings = (vm, wants, { at, query = "", quiet = false } = {}) => {
  const path = `${vm.url}?${[at && `at=${at}`, query].filter(Boolean).join("&")}`.replace(/\?$/, "");
  return save(`the settings of ${vm.settings.name}`, (body, seen) => run(path, { method: "PUT", body: seen ? { ...body, seen } : body }), wants, withSeen(vm, {}, Boolean(at)).seen, put, { quiet });
};
export const saveFolders = (vm, wants, seen) =>
  save(`the folders of ${vm.settings.name}`, (folders, before) => run(`${vm.url}/folders`, { method: "PUT", body: before ? { folders, seen: before } : { folders } }), wants, vm.revision === undefined ? undefined : seen, putFolders);

/** All the settings of a container. `path` is where it is. */
export const saveContainer = (path, c, wants) =>
  save(`the settings of ${c.settings.name}`, (body, seen) => run(path, { method: "PUT", body: seen ? { ...body, seen } : body }), wants, c.revision === undefined ? undefined : c.settings, put);
/** The tags of something that is not a machine: `had` are those that it was shown with, and `old` is a node that knows nothing of this. */
export const saveTags = (path, tags, had, old) => api(`${path}/tags`, { method: "PUT", body: old ? { tags } : { tags, seen: had } });
/** A rule as it is asked for, from how the node shows it. */
const asked = (r) => ({ name: r.name, on: r.on.machines ? { machines: r.on.machines.map((m) => m.id) } : r.on, when: r.when, zone: r.zone, cut_minutes: r.cut_minutes ?? null, ...(r.then && { then: { ...r.then, machine: r.then.machine?.id ?? null } }) });
export function saveRule(path, r, wants, vms) {
  const machine = (id) => vms.find((v) => v.id === id)?.settings.name ?? `machine ${id}`;
  const DAY = ["", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"], ACT = { start: "Start", stop: "Shut down", restart: "Restart" };
  const days = (l) => (l.length === 7 ? "every day" : l.map((d) => DAY[d]).join(", "));
  const words = {
    on: (o) => (o.all ? "Any that its owner may see" : o.tag ? `Those with the tag ${o.tag}` : o.machines.map(machine).join(", ") || "None"),
    when: (w) => ({ between: () => `On from ${w.from} to ${w.to}, ${days(w.days)}`, every: () => `${ACT[w.act]} at ${w.at}, ${days(w.days)}`, once: () => `${ACT[w.act]} once, on ${w.date} at ${w.at}`, event: () => `${w.event.replaceAll("_", " ")}, ${w.how.replaceAll("_", " ")}` })[w.kind](),
    then: (t) => (t.what === "tell" ? `Tell ${t.destination}${t.reason ? ", and why" : ""}` : `${{ ...ACT, snapshot: "Take a snapshot of" }[t.what]} ${t.machine === null ? "the one that it happened to" : machine(t.machine)}`),
  };
  return save(`the rule ${r.name}`, (body, seen) => api(path, { method: "PUT", body: seen ? { ...body, seen } : body }), wants, r.revision === undefined ? undefined : asked(r), put, { words });
}

/**
 * What is replaced whole and cannot be joined, such as a rule: only if it is still the one that was shown. `seen` is its revision, and
 * a node that does not give one does not look. If somebody changed it, `look` reads it again and gives the new one, so that saving again
 * is a decision and not an accident. `send` gets what goes after the path.
 */
export function unlessChanged(seen, look) {
  let revision = seen;
  return async (send) => {
    try { return await send(revision === undefined ? "" : `?revision=${revision}`); } catch (e) {
      if (!/^(Somebody changed this|The machine was changed) in the meantime/.test(e.message)) throw e;
      revision = await look();
      throw new Error(`Somebody changed it in the meantime: look at it again. Nothing was saved.${document.querySelector("dialog[open]") ? " What you wrote is still here, and if you save again it goes in the place of theirs." : ""}`);
    }
  };
}
/** The same for what is written in a machine and is not joined. */
export const ofMachine = (vm) => unlessChanged(vm.revision, async () => (await api(vm.url)).revision);
