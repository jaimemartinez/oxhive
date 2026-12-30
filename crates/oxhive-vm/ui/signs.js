// What a person has to know about a node: what is wrong, what may go wrong and what is worth doing,
// each with what to do next. The first screen, the menu and the list of nodes read it from here.

import { date, plural } from "./lib.js";
import { everywhere, limitTo } from "./users.js";
import { alertSigns, placeOf } from "./alerts.js";
import { backupSigns } from "./backups.js";
import { cure, storageSigns } from "./storage.js";
import { fleet, reached } from "./nodes.js";
import { replicatedSigns } from "./replicated.js";
import { shortForSecure } from "./security.js";
import { actions, fallen } from "./machines.js";
import { PAGES } from "./pages.js";

/** What cures it goes first; looking at it, second. Without a cure, looking at it is what there is. */
const first = (cure, look) => (cure && !cure.why ? { act: cure, also: look } : { act: look });
const LEVELS = ["bad", "warn", "note"];

function machineSigns(N) {
  return N.vms.flatMap((v) => {
    const name = v.settings.name, look = { label: "Open", href: v.href }, one = (level, title, detail, fix) => ({ key: `vm:${v.key}:${title}`, level, title, detail, vm: v.id, ...first(fix, look) });
    if (v.migration?.decide) return [one("bad", v.migration.stage === "kept" ? `${name} is stopped with its memory until a disk can be read` : `${name}: a person has to settle its migration`, v.migration.note ?? "The other node does not answer", { label: v.migration.stage === "kept" ? "See it" : "Decide", href: v.href })];
    if (v.unread) return [one("bad", `${name} cannot be read`, `${v.unread.why}. ${v.unread.cure}.`)];
    if (v.problem) return [one("bad", `${name} is paused by an error`, v.problem.replace(/^Paused: ./, (x) => x.at(-1).toUpperCase()), cure(v) ?? actions(v).start)];
    if (v.lost) return [one("bad", `${name} is off: it arrived, but did not get to run`, `${v.lost.charAt(0).toUpperCase()}${v.lost.slice(1)}.`, actions(v).start)];
    if (fallen(v)) return [{ ...one("bad", `${name} stopped, and nobody asked for it`, `It was on ${date(v.ended_by.at)}. ${v.ended}`, actions(v).start), ends: v.id }];
    if (v.tpm_lost) return [one("warn", `The TPM of ${name} stopped`, "Restart the machine to have it back.", actions(v).reboot)];
    if (v.unlocked_in) return [one("warn", `The disks of ${name} may have lost their locks`, `The server of location ${v.unlocked_in} forgot them. ${v.status === "running" ? "It runs, but it" : "It"} does not move to another node without its disks, and no other node starts it, until it is stopped by force and started again.`)];
    if (v.folder_trouble?.length) return [one("warn", `${name} has trouble with a folder of the node`, `${v.folder_trouble.join(". ")}.`)];
    const short = shortForSecure(v.settings);
    if (short) return [one("warn", `${name} has too little memory for Secure Boot`, `${short} Give it more in its settings.`)];
    // Whoever sees the whole node has one sign for all of them.
    if (v.copy_flaw && !everywhere()) return [one("warn", v.copy_flaw.unsure ? `The QEMU of ${name} may lose writes when its disks are copied` : `The QEMU of ${name} can lose writes when its disks are copied`, `${v.copy_flaw.text}.`)];
    return [];
  });
}

/** Machines that run on a bridge with the address of one of another node: versions before took it from the number of the machine, and every
 * node has a machine 100. Whether both bridges reach the same network is not known here. Each two are told once, in the second node of `all`. */
export function sameAddresses(N, all) {
  const cards = (X) => X.vms.filter((v) => v.status === "running" && !v.migration).flatMap((v) => (v.macs ?? []).filter((_, i) => v.settings.networks[i]?.mode === "bridge").map((mac) => [mac, v]));
  const theirs = new Map(all.slice(0, Math.max(0, all.findIndex((X) => X.base === N.base))).filter(reached).flatMap(cards));
  return cards(N).filter(([mac]) => theirs.has(mac)).map(([mac, v]) => {
    const o = theirs.get(mac);
    return { key: `vm:${v.key}:${mac}`, level: "note", vm: v.id, title: `${v.settings.name} and ${o.settings.name}, of ${o.home.name}, have the same hardware address`, act: { label: "Open", href: v.href },
      detail: `Both have a card on a bridge with ${mac}. If their bridges reach the same network, each one takes the traffic of the other: switch one off and write another address in its card. New cards already get one of their own.` };
  });
}

function nodeSigns(N) {
  const out = [], link = (label, path) => ({ label, href: `${N.link}${path}` });
  if (N.node?.audit_failing) out.push({ key: "audit", level: "bad", path: "/audit", title: "What is done is not being recorded", detail: "The audit log cannot be written. Until it can, nothing can be deleted and no permission changed.", act: link("See why", "/audit") });
  const m = N.modules;
  if (m?.state === "error") out.push({ key: "services", level: "warn", path: "/modules", title: "The state of the services is not known", detail: `${m.message ?? "The supervisor does not answer"}. Machines are not affected.`, act: link("Open services", "/modules") });
  const broken = m?.data?.modules?.filter((x) => x.state === "failed" || (x.state === "running" && x.healthy === false)) ?? [];
  if (broken.length) out.push({ key: "services", level: "bad", path: "/modules", title: `${broken.map((x) => x.name).join(", ")} ${broken.length === 1 ? "does" : "do"} not work`, detail: "Machines keep running. What depends on it does not work until it starts again.", act: link("Open services", "/modules") });
  const c = N.cluster;
  if (c?.state === "error") out.push({ key: "cluster", level: "warn", path: "/cluster", title: "The cluster service does not answer", detail: `${c.message ?? ""}`, act: link("Open cluster", "/cluster") });
  if (c?.data?.quorum === false) out.push({ key: "cluster", level: "bad", path: "/cluster", title: "The cluster has no majority", detail: "Too many of its nodes do not answer, so it cannot decide anything. Machines keep running.", act: link("Open cluster", "/cluster") });
  // The ones in maintenance are told by the alert, if they are off for long.
  const lost = c?.data?.quorum && c.data.failures_tolerated === 0 && c.data.failures_tolerated_with_all > 0 ? (c.data.missing ?? []).filter((name) => !c.data.nodes.some((n) => n.maintenance && n.name === name)) : [];
  if (lost.length) out.push({ key: "margin", level: "warn", path: "/cluster", title: "The next failure of a node stops the protection", detail: `${lost.join(", ")} ${lost.length === 1 ? "does" : "do"} not answer. If one more fails there is no majority, and the protected machines stop on every node.`, act: link("Open cluster", "/cluster") });
  const flawed = N.vms.filter((v) => v.copy_flaw), one = flawed[0], ran = (v) => `${v.copy_flaw.version}${v.copy_flaw.unsure ? ", not known" : ""}`, versions = [...new Set(flawed.map(ran))];
  if (one) out.push({ key: "qemu", level: "warn", path: "/", title: `Copying the disks of ${flawed.length === 1 ? one.settings.name : plural(flawed.length, "machine")} while ${flawed.length === 1 ? "it runs" : "they run"} can lose data`,
    detail: `Because of the QEMU that runs, what is written just when a copy of the disks begins can be lost without any error: ${versions.map((x) => `${flawed.filter((v) => ran(v) === x).map((v) => v.settings.name).join(", ")} (${x})`).join("; ")}. Update QEMU on this node to ${[...new Set(flawed.map((v) => v.copy_flaw.cure))].join(", or ")} or later, and then stop ${flawed.length === 1 ? "the machine and start it" : "each one and start it"} again: a restart from inside is not enough.`, act: flawed.length === 1 ? { label: "Open", href: one.href } : link("Open machines", "/") });
  for (const x of N.nodes?.moves ?? []) if (x.decide && !N.vms.some((v) => v.id === x.vm)) out.push({ key: `move:${x.id}`, level: "bad", path: "/nodes", title: `${x.name}: a person has to settle its migration`, detail: x.note ?? "", act: N.base ? null : link("Decide", "/nodes") });
  return out;
}

/** All of them, the worst first. Null while they are not known. */
export function signsOf(N) {
  if (!reached(N)) return N.state === "waiting" ? null : [{ home: N, id: `${N.base}node`, key: "node", level: "bad", path: "/nodes", title: `${N.name} does not answer`, detail: `${N.message ?? ""}${N.at ? `. Last seen on ${date(N.at / 1000)}. Its machines may be running all the same` : ""}`.replace(/^\. /, ""), act: { label: "Open node", href: N.home } }];
  if (!N.node) return null;
  return limitTo(N.limit, () => {
    // What another node says may have any shape: it must not break the page.
    const from = (fn) => { try { return fn(); } catch (e) { console.error(e); return []; } };
    // Of another node, its own page may have read something newer.
    const known = N.base && !N.slow ? Object.assign(Object.create(N), Object.fromEntries(Object.entries(N.health ?? {}).filter(([, v]) => v))) : N;
    const own = [...from(() => machineSigns(N)), ...from(() => sameAddresses(N, fleet.list())), ...(everywhere() ? [() => nodeSigns(known), () => storageSigns(known), () => alertSigns(known)].flatMap(from) : []), ...from(() => backupSigns(known)), ...from(() => replicatedSigns(known)),
      ...PAGES.flatMap((p) => (p.sign && p.needs(N) ? from(() => [p.sign(N)].flat().filter(Boolean).map((s) => ({ key: p.path, path: p.path, act: { label: "Open", href: `${N.link}${p.path}` }, ...s }))) : []))];
    // The alerts tell again what is already here, with less to do about it.
    const SAME = { audit: "audit", module: "services", backup_store: "backups", cluster_margin: "margin" };
    const ONE = { "qemu:writes": "qemu", "backup_store:second-copy": "backups:copy", "backup_store:waits": "backups:waits", "backup_store:short": "backups:short", "backup_store:hours": "backups:hours" };
    const same = (key) => (ONE[key] ? ONE[key] : key === "no_data:containers" ? "containers" : key.startsWith("container_stopped:") ? `container:${N.name}/c${key.split(":")[1]}` : key.startsWith("copies_") ? key.replace(/^.*:(location-)?/, "replicated:") : SAME[key.split(":")[0]]);
    // These have a sign of their own, whatever the place of the others.
    const ended = (key) => /^vm_(stopped|memory):/.test(key) && Number(key.split(":")[1]);
    const twin = (s) => s.alert && own.find((x) => !x.alert && (x.ends !== undefined ? x.ends === ended(s.alert) : x.place !== undefined && !ONE[s.alert] ? x.place === placeOf(s.alert) : x.key === same(s.alert)));
    // What stays counts for both pages, and is as bad as either says.
    for (const s of own) { const t = twin(s); if (t) { t.told = true; if (s.level === "bad") t.level = "bad"; } }
    return own.filter((s) => !twin(s)).map((s) => Object.assign(s, { home: N, id: `${N.base}${s.key}` })).sort((a, b) => LEVELS.indexOf(a.level) - LEVELS.indexOf(b.level));
  });
}

const problems = (list) => list.filter((s) => s.level !== "note");
/** For the entry of a page: how many, and in words for who does not see the mark. */
export function markOf(list, paths) {
  const mine = problems(list).filter((s) => paths.includes(s.path) || (s.told && paths.includes("/alerts")));
  return mine.length ? { count: mine.length, bad: mine.some((s) => s.level === "bad"), text: `${plural(mine.length, "problem")}: ${mine.map((s) => s.title).join(". ")}` } : null;
}
export { problems };
