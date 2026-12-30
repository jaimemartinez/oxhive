// Is a button still the same one after the page asks again? It asks every few seconds, and one that is replaced while somebody presses it
// loses the click: the person pressed and nothing happened. It opens every page against a pretended server where all goes on (disks that
// fill, copies that advance, clocks that run), asks again with only the figures changed, and demands that whatever can be pressed, written
// in or chosen is the same as before, and also each text that says the same: replacing it loses what somebody was selecting to copy.
// The pages are those of `PAGES`, so a new one is looked at without anybody remembering, and fails if nothing is answered to it.
// node --experimental-vm-modules crates/oxhive-vm/tests/tools/steady.mjs [FOLDER]
// ONLY=networks opens only that page, and TELL=1 says what there was in each one.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { openPage } from "./pretend.mjs";

const root = resolve(process.argv[2] ?? fileURLToPath(new URL("../../ui", import.meta.url)));
const SYSTEMS = JSON.parse(readFileSync(new URL("../../src/systems.json", import.meta.url), "utf8"));
const NOW = Math.floor(Date.now() / 1000), DAY = 86400, GIB = 2 ** 30;
/** A figure: another one each time it is asked. What is not one of these stays as it was. */
class Figure { constructor(from, step) { Object.assign(this, { from, step }); } }
const moves = (from, step = Math.max(1, Math.round(from / 50))) => new Figure(from, step);
/** A text with one inside. */
const says = (text) => new Figure(text, null);
const at = (v, turn) => (v instanceof Figure ? (v.step === null ? v.from(turn) : v.from + v.step * turn) : Array.isArray(v) ? v.map((x) => at(x, turn)) : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, at(x, turn)])) : v);

// ---- What the server answers ----

const progress = { done: moves(3 * GIB, GIB / 4), total: 40 * GIB };
const keep = { last: 3, daily: 7, weekly: 4, monthly: 0, yearly: 0 };
const card = { mode: "named", network: "lan", slot: 0, addresses: ["10.1.0.5"] };
const machine = (id, name, more) => ({
  agent: { addresses: [{ card: 0, ip: "10.1.0.5" }], hostname: name, kernel: "6.12", os: "Debian 13", state: "up", file_systems: [{ path: "/", used: moves(27 * GIB, GIB / 3), total: 30 * GIB }, { path: "/srv", used: GIB, total: 9 * GIB }] },
  arriving: null, backup: null, changes: [], clone: null, confinement: { landlock: 7, level: "full", missing: [] }, cpu_percent: moves(20, 7), disk_move: null, disks: [{ bus: "virtio", size_gib: 32 }, { bus: "virtio", size_gib: 8 }], ended: null, export: null,
  folder_trouble: [], guest: null, id, identity: `m${id}`, lost: null, macs: ["52:54:00:00:00:64"], memory_used: moves(GIB, GIB / 5), migration: null, numbers: [0, 1], problem: null, problem_stays: false, problem_unknown: false, protected: false, restored: null, restoring: null, security_fixed: false, serials: [null, "disk1"],
  settings: { boot: "disk", cores: 2, firmware: "bios", give_back: true, iso: null, memory_mib: 4096, name, networks: [card], note: "Ask Marta", secure_boot: false, tags: ["shop"], tpm: false, resources: { cpu_limit: 150, disk_limit: 200 } },
  share: { broken: [], connections: { limit: 32768, refused: moves(9, 5), ago: moves(30, 20) }, cpu_held: moves(4, 3), cpu_least: null, cpu_waited: moves(6, 4), memory_available: moves(GIB, GIB / 4), memory_ceiling: null, memory_returned: moves(GIB / 4), memory_silent: null, missing: [], network_limit: null },
  started: NOW - DAY, status: "running", suspended: null, template: false, tpm_lost: false, unlocked_in: null, unread: null, unsettled: null, waiting: false, ...more,
});
const backup = (id, vm, name, more) => ({ added: GIB, at_rest: true, automatic: true, container: false, copy: { state: "copied" }, created: NOW - DAY, deleted: null, id, kept_because: null, name, of: "own", point: false, protected_until: null, read: GIB, size: 32 * GIB, tpm: false, trial: { at: NOW - 3600, detail: "It started", outcome: "started", screen: true, vm }, verified: { at: NOW - DAY, damaged: 0 }, vm, ...more });
const container = {
  address: null, backup: null, busy: null, ended: null, held: [{ network: "lan", address: "10.1.0.9", name: "cache.lan" }], id: 200, identity: "c200", image: { digest: "sha256:aa", kind: "app", name: "docker.io/library/redis:7" }, missing: [], pending: true, replaced: null, revision: "r", started: NOW - DAY, state: "running", tags: ["shop"], was_in: ["db"],
  settings: { autostart: null, command: ["redis-server"], cpu: 200, disk_gib: 8, env: [{ name: "MODE", value: "fast", secret: false }], memory_mib: 1024, mounts: [{ volume: "data", path: "/data", read_only: false }], name: "cache", networks: [{ mode: "named", network: "lan", mac: "52:54:00:20:00:c8" }], restart: true, tasks: 512, protocols: "usual" },
  connections: { limit: 5000, refused: moves(9, 5), ago: moves(30, 20) },
  snapshots: [{ name: "before", created: NOW - DAY, used: moves(GIB / 8, 2 ** 25) }],
  usage: { cpu_percent: moves(12, 5), disk_size: 8 * GIB, disk_used: moves(2 * GIB, GIB / 4), memory: moves(GIB / 4), short: 0, tasks: moves(12, 1), volumes: { data: { used: moves(GIB, GIB / 9), size: 8 * GIB } } },
};
const VMS = [
  machine(100, "web"),
  machine(101, "db", { status: "stopped", cpu_percent: 0, memory_used: 0, started: null, agent: null, share: null }),
  // All that can go on in a machine, each thing in one of its own.
  machine(102, "saving", { backup: progress }), machine(103, "moving", { migration: { id: "x", stage: "copying", phase: "memory", decide: false, note: null, node: "node-2", pause_ms: 300, would_ms: moves(850, 40), ...progress, rate: moves(GIB / 10), remaining: moves(40, -3), started: NOW - 60 } }),
  machine(104, "leaving", { export: { kind: "ova", state: "running", name: "leaving.ova", ...progress, started: NOW - 60 } }), machine(105, "changing", { disk_move: { disk: 0, to: "fast", ...progress } }),
  machine(106, "waits", { changes: ["memory"], next: { boot: "disk", cores: 2, firmware: "bios", memory_mib: 8192, name: "waits", networks: [card] } }),
];
const cluster = { leader: 1, quorum: true, failures_tolerated: 1, warnings: ["The clock of node-3 is late"], leases: [{ vm: 100, node: 1, epoch: 3 }], nodes: [1, 2, 3].map((id) => ({ id, name: `node-${id}`, voter: true, maintenance: id === 3, address: `192.0.2.${id}:8700`, domain: "rack", capacity: { cpus: 8, memory_mib: 32768 } })) };
const intent = {
  networks: [{ name: "lan", kind: { local: { node: "a" } }, cidrs: ["10.1.0.0/24"], mtu: null, fronts: [{ name: "shop", port: 80, protocol: "tcp", to: "web", address: "10.1.0.20" }] }], groups: [{ name: "web", vms: ["vm-100"] }, { name: "db", vms: ["vm-101"] }],
  rules: [{ name: "web-to-db", from: { group: "web" }, to: "db", services: ["tcp/5432"] }], exits: [{ name: "out", from: "db", to: { cidr: "0.0.0.0/0" }, services: ["tcp/443"] }], bonds: [], nodes: [{ name: "a", ip: null, mtu: 1500 }],
};
const ports = (n) => ({ facts: { mac: `52:54:00:aa:00:0${n}`, driver: "e1000e", speed: 1000, errors: moves(n, 1), recent: { errors: 0, received: moves(GIB, GIB / 7), sent: moves(GIB, GIB / 7), seconds: 10 }, received: moves(GIB, GIB / 3), sent: moves(GIB, GIB / 3) }, carrier: true, name: `eth${n}`, group: null, problems: [], keeper: null, users: [], up: true });
const NETWORKS = { state: "ok", skipped: false, data: { crossing: null, intent, interfaces: [ports(0), ports(1)], networks: [{ name: "lan", here: true, problems: ["The bridge has no address"], state: "ok" }], node: "a", pending: { id: "p", seconds: moves(50, -7) }, ports: [{ vm: "vm-100", network: "lan", ips: ["10.1.0.5"], name: "web", plugged: true, card: "t100", received: moves(GIB, GIB / 3), sent: moves(GIB, GIB / 3) }], problems: [], revision: "r", warnings: ["The network lan is used by vm-100"] } };
const drive = (id, health, more) => ({ id, name: id, model: "Example 1T", health, why: health === "good" ? [] : ["it replaces sectors"], notes: [], mounts: ["/"], locations: [null], containers: true, kind: "ssd", size: 10 ** 12, serial: `S-${id}`, celsius: moves(38, 1), used: moves(20, 1), written: moves(10 ** 12), hours: moves(900, 24), replaced: moves(3, 1), waiting: 0, errors: 0, read: moves(NOW, 60), ...more });
const advice = (key, action, more) => ({ key, title: `About ${key}`, why: "It is larger than what it needs", needs: false, wins: "2 GiB of memory", worth: 3, figures: [["Used", "20%"]], risk: "It could need it at the end of the month", since: NOW - DAY, action, ...more });
const point = (id, good, more) => ({ id, what: `The ${id}`, is: "one", should: "another", why: "So that it is right", notes: [], since: NOW - DAY, good, kept: null, fix: good === false ? "repair" : null, unfixed: null, ...more });
const run = { plan: "all", site: "office", way: "rehearse", started: NOW - 60, seconds: moves(60, 9), ok: true, error: null, machines: [{ identity: "a", name: "ledger", state: "starting", text: "Starting", step: 1, running: null, seconds: moves(20, 9), behind: moves(30, 60) }] };
const there = (id, more) => ({ identity: id, name: id, number: 300, last: moves(NOW - 600, 60), behind: moves(600, 130), size: 32 * GIB, networks: ["network:lan"], old_name: id, old_name_of: null, number_free: true, here: null, replaced_by: null, lag: 10, ...more });
const shared = { id: "s1", accepted: true, member: true, revision: "r1", problems: ["A route is missing"], conflicts: [], from: "node-2", ports: [], definition: { name: "between", cidr: "10.9.0.0/24", version: 2, gateway: null, names: false, dns: [], rules: [{ name: "a-to-b", from: { group: "a" }, to: "b", services: ["tcp/80"] }], exits: [], groups: [{ name: "a", macs: [] }, { name: "b", macs: [] }], members: [{ id: "me", name: "a", share: 1 }, { id: "n2", name: "node-2", share: 2 }] }, members: [{ id: "me", name: "a", accepted: true, contact: null, cards: [] }, { id: "n2", name: "node-2", accepted: true, contact: { connected: true, large: true, seen: moves(3, 1), received: moves(GIB, GIB / 9), sent: moves(GIB, GIB / 9) }, cards: [] }], machines: [] };

const mirrored = (name, serial, how) => ({ id: serial, name, model: "Example 980", serial, size: 931 * GIB, place: "bay 1", how, start: [], entry: true, lost: 0, since: null, started: name === "nvme0n1" });
/** One that was moved to a node that is not managed from here. */
const GONE = 900;
const ANSWERS = {
  "/node": { arm: null, audit_failing: false, bridge_supported: true, confinement: "available", cores: 8, cpu_percent: moves(31, 9), hostname: "node-1", memory_total: 32 * GIB, memory_used: moves(11 * GIB, GIB / 2), memory_returns: true, memory_returns_not_in: [], nfs: null, os: "Linux (Debian 13)", security: {}, uefi_supported: true, uptime: moves(90000, 400), version: "0.1.0" },
  "/processors": { able: true, node: { name: "node-1", processor: "Intel Xeon 6", maker: "Intel", qemu: "11.1", level: "Intel, as those of 2024", unprotected: [] }, shared: { id: "icelake", text: "Intel, as those of 2021 for servers (Ice Lake)", loses: ["calculations with matrices (AMX)"], names: ["amx-tile"], protections: [] },
    levels: [{ id: "graniterapids", text: "Intel, as those of 2024", loses: [], names: [], protections: [], not_in: ["node-2"] }], nodes: [{ name: "node-2", part: "counts", holds: "Without it, the machines would have a processor of Intel, as those of 2024", processor: "Intel Xeon Platinum", maker: "Intel", qemu: "10.0", level: "Intel, as those of 2021", unprotected: ["MDS (MD_CLEAR)"] }, { name: "node-3", part: "unknown", holds: null, processor: null, maker: null, qemu: null, level: null, unprotected: [] }] },
  "/vms": VMS, "/fleet": { nodes: [] },
  "/tasks": [
    { id: 12, action: "bring a machine", vm: null, about: "ledger", place: "From old, 192.0.2.9", user: "ana", started: NOW - 30, ended: null, state: "running", message: null, progress: { done: 0, total: 0, doing: "Waiting for another copy to end", waiting: true, stopping: false }, cancel: "POST /origins/old/coming/ledger/cancel" },
    { id: 10, action: "bring a machine", vm: null, about: "shop", place: "From old, 192.0.2.9", user: "ana", started: NOW - 600, ended: null, state: "running", message: null, progress: { done: moves(3 * GIB, GIB / 4), total: 400 * GIB, doing: "Disk 1 of 2", waiting: false, stopping: false }, cancel: "POST /origins/old/coming/shop/cancel" },
    { id: 9, action: "back up", vm: 102, user: "ana", started: NOW - 60, ended: null, state: "running", message: null }, { id: 8, action: "migrate", vm: 103, user: "ana", started: NOW - 60, ended: null, state: "running", message: null },
    { id: 7, action: "start", vm: 101, user: "ana", started: NOW - 600, ended: NOW - 500, state: "error", message: "It has no room" }, { id: 6, action: "start", vm: 100, user: "ana", started: NOW - 900, ended: NOW - 890, state: "ok", message: null },
    { id: 5, action: "migrate", vm: GONE, user: "ana", started: NOW - 990, ended: NOW - 980, state: "ok", message: "Now on node-2. The machine was stopped for 312 ms, and 290 were expected" },
  ],
  "/containers": { state: "ok", data: [container] },
  "/containers/200/logs": { data: "", next: 0, cut: false },
  "/containers/images": [{ digest: "sha256:aa", name: "docker.io/library/redis:7", kind: "app", boxes: [200], pulled: NOW - DAY, size: GIB, run: { ports: ["6379/tcp"], volumes: [], entrypoint: [], command: ["redis-server"] } }], "/containers/volumes": [{ name: "data", of: 200, used: moves(GIB), size_gib: 8, tags: ["shop"], revision: "r" }],
  "/containers/status": { problems: [], warnings: ["The space is almost gone"], pulling: { reference: "docker.io/library/nginx:1", ...progress } },
  "/cluster": { state: "ok", data: cluster },
  "/modules": { state: "ok", data: { modules: ["vm", "watch"].map((name) => ({ name, state: "running", healthy: true, restarts: moves(1, 1), since: NOW - DAY, pid: 900, last_exit: null })) } },
  "/nodes": { fingerprint: "f1", listen: "0.0.0.0:8445", listening: { arrived: null, firewalls: [], fixed: false, port: 8445, problem: null }, moves: [{ id: "x", vm: 100, name: "web", node: "node-2", stage: "handed-over", note: null, decide: true, seconds: moves(9, 9) }], nodes: [{ fingerprint: "f2", name: "node-2", address: "192.0.2.2:8445", manage: null }, { fingerprint: "f3", name: "node-3", address: null, manage: "viewer" }] },
  "/storage": [null, "fast"].map((name) => ({ disks: 4, free: moves(5e11, -3e9), kind: "ext4", machines: [100], missing_space: 0, name, path: `/var/${name}`, problem: null, promised: moves(6e11, 2e9), ready: true, safe_writes: null, share: null, total: 1e12, warnings: ["It holds the backups too"], written: moves(3e11, 1e9), unused: [] })), "/storage/pools": [],
  "/storage/replicated": { running: true, problem: null, node: {}, locations: [{ id: "p1", name: "three", me: 1, members: [1, 2, 3].map((slot) => ({ slot, name: `node-${slot}`, witness: slot === 3 })),
    nodes: [1, 2, 3].map((slot) => ({ slot, connected: slot !== 2, connecting: false, problem: null, damaged: 0, scrubbed: slot === 1 ? 1.7e9 : null, free: slot === 3 ? 0 : moves(5e11, -3e9), total: slot === 3 ? 0 : 1e12 })),
    disks: [{ file: "v1", machine: 100, index: 0, aside: 0, disk: { label: "web", at: { nodes: [1, 2], witness: 3 } }, state: { safety: "rebuilding", words: "It is on one node only, and is being copied", done: moves(20, 3), left: moves(600, -40), used_by: "node-1", forgotten: false } }] }] },
  "/shares": { state: "ok", user: 990, shares: [] },
  "/backups": {
    away: {}, beside_machines: true, held: { 101: { backup: "b2", created: NOW - DAY, reasons: ["Many files changed at once"] } }, hours: null, last_whole: {}, location: "/var/backups", longest_wait_hours: 24, longest_protection: 3650, not_freed: null, own_rules: { 100: { keep, protect_days: null } }, policy: { every_hours: 24, keep, protect_days: null }, revisions: { policy: "r", trials: "r", none: "n", own_rules: { 100: "r" }, replicas: {} }, trials: { every_days: 7 }, unknown: {}, unreadable: [],
    items: [backup("b1", 100, "web"), backup("b2", 101, "db"), backup("b3", 100, "web", { trial: { outcome: "running", ...progress } }), backup("b4", 200, "cache", { container: true, trial: null })],
    replicas: { 100: { max_lag_minutes: 10, hands_over: false, there: false, state: "ok", last: moves(NOW - 300, 60), lag: moves(300, 60), ...progress, error: null } },
    repositories: { copy: { error: null, far: null, free: moves(8e11, -2e9), last: moves(NOW - 900, 60), location: "/mnt/second", message: null, running: progress, same_drive: true, state: "ready" }, drives: { hard_lines: [], points: [] }, first: { beside_machines: true, bringing: null, encrypted: true, free: moves(8e11, -1e9), message: null, previous: null, state: "ready" } },
  },
  "/backups/copy": { items: [{ ...backup("c1", 100, "web"), kept_because: "it is protected", locked_until: NOW + 20 * DAY, protected_until: NOW + 20 * DAY }], location: "/mnt/second", unreadable: [], changes: [{ from: NOW - DAY, to: NOW - DAY + 90, deleted: 2, replaced: 1, keys: true }], points: [{ at: (NOW - DAY) * 1000 + 250, backups: 3 }] }, "/backups/received": { address: null, answers: null, items: [{ name: "office", address: "198.51.100.7", port: 8446, used: moves(GIB, GIB / 9), most_gib: 100, lock_days: 30, locked_until: NOW + 20 * DAY, last: moves(NOW, 60), state: "ok" }], starting: false },
  "/backups/b1/files": { volumes: [{ id: "0-1", name: "Disk 0, part 1", kind: "ext4", size: 30 * GIB, readable: true }], reasons: [] },
  "/alerts": { state: "ok", data: { alerts: [{ acceptable: true, critical: true, detail: "Its disk ends in 3 days", key: "disk_space:data", silenced_until: null, since: NOW - 900, stale: false, title: "The storage is almost full" }], backups_scheduled: true, checked: moves(NOW, 30), config_file: "/etc/oxhive/watch.toml", destinations: [{ name: "desk", kind: "webhook", everyone: false, last_sent: moves(NOW - 900, 60), error: null, target: "https://example.com/hook", queued: moves(2, 1), dropped: 0 }], ended: [{ key: "x", title: "It was late", since: NOW - DAY, ended: NOW - 900, critical: false }], fresh: true, notes: [], rules: [{ disabled: false, label: "Disk space running out", name: "disk_space" }], silences: [{ id: "z1", target: "disk_smart", until: NOW + DAY, reason: "It is being changed" }], sources: [{ message: null, name: "vm", state: "ok" }] } },
  "/actions": { alerts: "ok", deaf: null, destinations: [], events: [{ alert: false, event: "started", hows: [{ how: "ok", words: "one of its machines starts" }], machine: true, only_tells: false }], wrong: null, strange: [{ id: "a2", name: "Later" }],
    rules: [{ id: "a1", revision: "r", name: "Nights", owner: "ana", on: { machines: [{ here: true, id: 100, name: "web" }] }, machines: [100], left: [], when: { kind: "between", days: [1, 2], from: "08:00", to: "20:00" }, words: "On at 08:00, off at 20:00", zone: "UTC", cut_minutes: null, doing: false, notice: false, over: false, paused: false, stopped: null, next: [{ act: "stop", at: NOW + 900, note: null, skipped: false, text: "Friday at 20:00" }], last: null }] },
  "/vms/*/actions": { end: null, next: [{ act: "stop", at: moves(NOW + 900, DAY), rule: "Nights", text: "Friday at 20:00", trouble: null, words: "Off at 20:00", zone: "UTC" }], wrong: false },
  "/vms/*/snapshots": [{ name: "before", created: NOW - DAY, automatic: false }], "/vms/*/memory": { agent: true, reasons: [], snapshots: {}, suspended: null }, "/vms/*/links": { machines: [], template: null },
  "/vms/*/snapshot-rule": { general: { every_hours: 24, keep }, revision: "r", held_ms: [moves(1200, 300)], kept: null, last: moves(NOW - 900, 60), next: moves(NOW + 900, 60), rule: null, waiting: null }, "/snapshot-rule": { kept: {}, own: {}, revision: "r", rule: { every_hours: 24, keep }, waiting: {} },
  "/vms/*/folders": { folders: [{ name: "docs", path: "/srv/docs", write: false }], missing: null, not_accepted: [], user: "oxhive", wanted: [], why_not: null },
  "/vms/*/looks": { before: null, held: { backup: "b2", created: NOW - DAY, reasons: ["Many files changed at once"] }, since: null, items: [{ created: NOW - DAY, id: "b1", look: { at: moves(NOW, 60), before: null, changes: null, created: NOW - DAY, files: [], reasons: [], signs: "none", sudden: false, unseen: ["Programs were not looked at"] } }] },
  "/ha": { containers: [{ id: 200, name: "cache" }], missing: null, here: { 100: { alone: null, identity: "m100", marked: false, name: "web", running: true }, 101: { alone: "Disk 0 is only here", identity: "m101", marked: false, name: "db", running: false } },
    ha: { state: "ok", data: { node: 1, maintenance: { 3: { phase: "moving", waits: null, note: says((n) => `It is moving ${4 - n} machines`) } }, problems: ["The storage of node-3 is not seen"], warnings: [], nodes: [1, 2, 3].map((id) => ({ id, name: `node-${id}`, alive: true, maintenance: id === 3, text: says((n) => `Seen ${2 + n} s ago`) })), machines: [{ id: 100, identity: "m100", name: "web", node: 1, order: 1, text: says((n) => `Runs on node-1 for ${40 + n} min`), could_start_on: ["node-2"], cannot: { "node-3": "It is in maintenance" }, undecided: false }] } } },
  "/advice": { state: "ok", data: { at: moves(NOW, 60), node: "node-1", currency: "EUR", more: 0, nodes: [{ name: "node-1", cores: 8 }], problems: ["The history of node-3 is not read"], reading: null, since: Math.floor(NOW / DAY) - 3,
    advice: [advice("size", { do: "resize", vm: 100, cores: 2, memory_mib: 2048, name: "web" }, { figures: [["Used", moves(20, 1)]], wins: null, worth: moves(3, 1) }), advice("see", { path: "/drives", label: "Open drives" })], dismissed: [{ key: "old", title: "An old one", by: "ana", at: NOW - DAY, reason: null }],
    resources: [{ name: "Storage", unit: "bytes", level: moves(4e11, 2e9), limit: 1e12, text: "It ends in 90 days", points: [[20000, moves(3e11, 1e9)], [20007, moves(4e11, 1e9)]], outlook: { state: "ends", mid: 20090, low: 20050, high: 20150 } }], unknown: [{ about: "Memory", why: "There is little history", from: null }] } },
  "/advice/costs": { state: "ok", data: { alerts: true, costs: { node: moves(90, 1), spare: moves(30, 1), groups: { shop: moves(60, 1) }, machines: [{ id: 100, name: "web", total: moves(30, 1), memory: 10, processor: 10, space: 10 }] }, revision: "r", settings: { groups: [], prices: { busy_watts: 200, currency: "EUR", energy_kwh: 0.2, hardware: 2000, idle_watts: 60, space_tib: 5, years: 4 }, weekly: false } } },
  "/encryption": { state: "open", tried: NOW - DAY, why: null, no_tpm: null, by: "passphrase", machines: [100], open_backups: ["local"], open_copies: [] },
  "/balance": { state: "ok", data: { ready: true, version: 3, limit: 80, hold: null, put_away: [], hidden: 0, nodes: [1, 2, 3].map((id) => ({ id, name: `node-${id}`, cpu: [moves(30 * id, 3), 40], memory: [moves(20 * id, 2), 50], age: moves(60, 60), known: true, away: null })),
    machines: { m100: { name: "web", node: 1 }, m101: { name: "shop", node: 1 } }, rules: [{ id: "r1", name: "Copies apart", kind: "apart", must: false, machines: { m100: "web", m101: "shop" }, nodes: [] }], unmet: { r1: "web and shop are on node-1." },
    proposals: [{ key: "p1", title: "Move web to node-2", wrong: says((n) => `node-1 has been at ${90 + n} % for the last hour.`), gains: "node-1 has less work.", costs: "It stops for less than a second.", steps: [{ identity: "m100", id: 100, name: "web", from: 1, to: 2, protected: false, checked: true }] }],
    stuck: [], kept_off: [], warnings: [], rest: { hold: null, days: 7, nodes: [{ name: "node-3", needed: [], times: 4, hours: moves(20, 1), kwh: moves(9, 1), money: [2.5, "EUR"], unknown: [] }] },
    auto: { itself: true, from: null, to: null, title: null, waits: says((n) => `It rests for ${9 - n} minutes`), order: null, log: [{ n: 1, title: "Move shop to node-1", wrong: "node-2 had too much work", ended: NOW - DAY, failed: null, stopped_at: null, made: [{ id: 101, name: "shop", from: 2, to: 1, copied: false, took: 12, promised: 14, stopped: 180 }] }] } } },
  "/drives/mirror": { state: "ok", data: { places: 2, size: 900 * GIB, safe: false, least: 900 * GIB, halves: [mirrored("nvme0n1", "A1", "good"), mirrored("sda", "B2", "filling")],
    others: [{ id: "C3", name: "sdc", model: "Example 980", serial: "C3", size: 931 * GIB, place: "bay 3", refused: "", holds: ["Windows"], asks_for: "serial", written: "1 TB", seal: "x" }, { id: "D4", name: "sdd", model: "Stick", serial: "", size: GIB, place: "", refused: "it is too small", holds: [], asks_for: null, written: "1 GB", seal: "y" }],
    work: { doing: "filling", done: moves(400 * GIB, 9 * GIB), of: 900 * GIB, speed: moves(200e6, 1e6), left: moves(3000, 20), fast: false }, change: { id: "B2", model: "Example 980", serial: "B2", step: "fill", why: "", began: NOW - 600, ended: null },
    check: { last: NOW - 86400, found: 0, paused: false }, says: [{ what: "filling", of: "B2", grave: "note", text: "It is being filled" }] } },
  "/devices": { state: "ok", data: [{ port: "1-2", kind: "usb", name: "Key", what: "Security key", place: "Port 2", serial: "S1", twins: false, vm: null, why: null, notes: [] }, { port: "1-3", kind: "usb", name: "Printer", what: "Printer", place: "Port 3", serial: null, twins: false, vm: 100, why: null, notes: [] }] },
  "/drives": { state: "ok", data: { smartctl: false, drives: [drive("nvme0n1", "failing"), drive("sda", "good"), drive("sdb", "unknown")] } },
  "/ups": { watch: { host: "192.0.2.10", port: 3493, name: "ups", minutes: 5, off: true }, problem: null, now: { state: "battery", reading: { on_battery: true, low: false, replace: false, charge: moves(64, 1), left: moves(1200, 10) }, seen: 2, error: null, on_battery_for: moves(30, 5), told: null, refused: null } },
  "/setup/power": { machines: [{ id: 100, name: "web", protected: false }], tasks: [], cluster: null },
  "/setup": { state: "ok", definition: { ntp: [], dns: [], ksm: null, revision: "r", by: "ana", at: NOW - DAY }, problem: null, last: [{ thing: "ssh", how: "made", by: "ana", at: NOW - DAY, left: ["one file"] }], undo: ["ssh"], pending: { id: "p", thing: "ssh", points: ["ssh.root"], through: [], by: "ana", seconds: moves(5000, -20) }, way: null, points: [point("time.sync", false), point("ssh.root", true), point("kernel.ksm", null, { unfixed: "It is not known" })] },
  "/updates": { state: "ok", running: "0.1.0", silent: false, unread_by_previous: null, data: { installed: { version: "0.1.0", data: 1 }, previous: { version: "0.0.9", data: 1 }, ready: { version: "0.2.0", data: 1 }, keys: 1, no_return: null, job: { phase: "none", steps: [], notes: [], why: null } },
    nodes: null },
  "/logs": { lines: says((n) => Array.from({ length: n + 2 }, (_, i) => ({ at: NOW * 1000 + i * 7000, dated: true, level: "info", source: "vm", text: `Line ${i}`, vm: 100 })).reverse()), missing: [{ source: "services with root", why: "they do not answer" }], next: "older", sources: ["vm"] },
  "/access": { damaged: false, groups: { team: { members: ["eva"], grants: [] } }, lost: [], lost_unread: false, people: {}, permissions: [], projects: { shop: {} }, roles: [{ built_in: true, name: "viewer", permissions: ["vm-view"] }, { built_in: false, name: "helper", permissions: ["vm-view"] }], tags: [{ tag: "shop", waiting: [], roles: [], machines: [100] }] },
  "/audit/away": { server: { host: "logs.example.com", port: 6514, own_authority: true }, damaged: null, connected: false, since: NOW - 7200, why: "logs.example.com does not answer on port 6514", last: NOW - 7200, waiting: moves(12, 1), lost: 0 },
  "/audit": { actions: [["session.login", "logged in"]], failing: null, head: { hash: "ab", seq: moves(38, 1) }, items: [{ action: "vm.start", actor: { kind: "user", user: "ana" }, at: NOW - 60, code: null, ended: null, fields: {}, from: "192.0.2.9", id: 37, reason: null, result: "ok", task: null, text: "ana started machine 100 web", vm: { id: 100, name: "web" } }], next: 30 },
  "/downloads": { inside: [], items: [{ name: "debian.iso", state: "running", ...progress, by: "ana", from: "example.com", error: null, started: NOW - 60 }, { name: "old.iso", state: "failed", done: GIB, total: 2 * GIB, by: "ana", from: "example.com", error: "It was cut", started: NOW - 900 }] },
  "/systems": SYSTEMS,
  "/isos": [{ name: "tools.iso", size: GIB, used_by: [100], end: { state: "whole" } }], "/imports": [{ end: { state: "whole" }, name: "old.qcow2", progress: null, size: GIB }, { end: null, name: "new.qcow2", progress: progress, size: GIB }],
  "/sites": { cut: null, names: {}, revisions: { all: "r" }, plans: { all: { site: "office", networks: {}, steps: [{ machines: ["ledger"], wait_seconds: 20, wait_guest: false }] } }, running: run, runs: [{ ...run, started: NOW - DAY, seconds: 90 }], sites: [{ name: "office", home: null, open: true, error: null, machines: [there("ledger"), there("mail")], names: {} }, { name: "other", open: false, error: null, machines: [] }] },
  "/catalogue": { offers: [{ id: "small", name: "Small", about: "A small one", days: 30, places: { shop: {} }, projects: ["shop"], sizes: [{ name: "S", cores: 1, memory_mib: 1024, disk_gib: 10 }], template: { id: 101, name: "db" }, wrong: null, revision: "r" }] },
  "/requests": { ask: true, ends: [{ vm: 100, name: "web", project: "shop", longer: true, end: { at: NOW + 5 * DAY, text: "30 December", paused: false, ended: false } }], requests: [{ id: "q1", kind: "machine", name: "mine", offer: "Small", size: { name: "S" }, until: "2030-12-30", why: "To try", price: null, by: "eva", project: "shop", asked: NOW - 900, decide: true, mine: false, machine: null, stage: { state: "waiting" } }] },
  "/projects": [{ tag: "shop", limits: { machines: 5, cores: 10, memory_mib: 8192, disk_gib: 100 }, snapshots: null, used: { machines: 2, cores: moves(4, 1), memory_mib: moves(4096, 512), disk_gib: moves(40, 8) }, machines: 2, wrong: null }],
  "/users": ["ana", "eva"].map((name) => ({ access: { role: name === "ana" ? "administrator" : "operator", vms: null }, company: null, directory: false, disabled: false, managed: false, name, passkeys: 0, revision: "r", second_factor: false, tokens: 0 })),
  "/account/devices": { devices: [{ id: "d1", name: "phone", address: "10.213.0.2", last: moves(NOW - 60, 60), sent: moves(GIB, GIB / 9), received: moves(GIB, GIB / 9), waits: null, in: true }], on: true, days: 30, machines: [{ name: "web", ips: ["10.1.0.5"], problem: null }] }, "/login/company": { name: "Example", address: "http://localhost" }, "/audit/verify": { sound: true, report: { records: moves(38, 1), since: NOW - DAY, problems: [], head: { seq: moves(38, 1), hash: "ab" } } }, "/account/passkeys": { items: [], possible: false }, "/account/tokens": [{ id: "t1", name: "script", access: { role: "viewer", vms: null }, created: NOW - DAY, expires: NOW + DAY, used: moves(NOW - 60, 60) }],
  "/account/sign-ins": [{ action: "session.login", at: NOW - 900, company: false, directory: false, from: "192.0.2.9", id: 3, passkey: false, result: "ok", second_factor: false, why: null }],
  "/vpn": { cards: [], devices: [{ user: "ana", id: "d1", name: "phone", address: "10.213.0.2", last: moves(NOW - 60, 60), sent: moves(GIB, GIB / 9), received: moves(GIB, GIB / 9), waits: null, in: true }], places: [{ network: "lan", cidrs: ["10.1.0.0/24"] }], problem: null, problems: [], revision: "r", settings: { address: "vpn.example.com", on: true, port: 14794, range: "10.213.0.0/20" }, waiting: null },
  "/oidc": { config: { issuer: "https://login.example.com", client_id: "oxhive", name: "Example", rules: [], claim: "groups", secret_set: true, session_hours: 8, address: "http://localhost", redirect: "http://localhost/x", enabled: true }, damaged: false, problem: null, revision: "r" }, "/directory": { config: { servers: ["ldaps://dc.example.com"], base: "dc=example,dc=com", name: "Example", rules: [], account: "reader", kind: "ad", session_hours: 8, enabled: true }, damaged: false, problem: null, revision: "r" },
  "/https": { by: "authority", names: ["node.example.com"], ends: NOW + 40 * DAY, begins: NOW - DAY, issuer: "Example CA", fingerprint: "ab", acme: { asking: false, due: true, next: moves(NOW + 900, 60), error: "It did not answer", last: moves(NOW - 60, 60), url: "https://acme.example.com" }, problem: null },
  "/networks": NETWORKS, "/networks/captures": [{ id: "k1", machine: 100, network: "lan", whole: false, by: "ana", began: NOW - 30, until: moves(NOW + 60, 0), state: "running", result: null, error: null }, { id: "k2", machine: 100, network: "lan", whole: false, by: "ana", began: NOW - 300, until: NOW + 3000, state: "ready", result: { end: "time", bytes: GIB }, error: null }],
  "/networks/map": { state: "ok", out: ["eth0"], bridges: [], pieces: [{ name: "eth0", kind: "card", link: true, speed: 1000 }, { name: "eth1", kind: "card", link: false, problems: ["It has no link: look at its cable"] }],
    networks: [{ name: "lan", kind: "vlan", vlan: 20, over: "eth1", cidrs: ["10.1.0.0/24"], tags: { shop: 7 }, problems: ["eth1 has no link: look at its cable"] }], ways: [{ on: ["net:lan"], machines: 6, running: moves(3, 1) }, { on: ["nat", "net:lan"], machines: 1, running: 1, faults: 1 }],
    faults: [{ what: "card", name: "eth1", text: "It has no link: look at its cable" }, { what: "machine", name: "web", id: 100, on: ["net:lan"], text: "It runs, and its card on lan is not connected to the network" }], more_faults: 0 },
  "/networks/map/machines": { total: 2, faults: 1, machines: [{ id: 100, kind: "machine", name: "web", status: "running", tags: ["shop"], cards: [{ on: "net:lan", mac: "52:54:00:00:00:64", ips: ["10.1.0.5"] }], protected: false, problems: ["It runs, and its card on lan is not connected to the network"] },
    { id: 200, kind: "container", name: "cache", status: "running", tags: [], cards: [{ on: "net:lan", mac: "52:54:00:20:00:c8", ips: ["10.1.0.9"] }], protected: false, problems: [] }] },
  "/networks/seen": ["lan"], "/networks/services": { problem: null, fronts: [{ name: "shop", network: "lan", open: moves(4, 3), total: moves(90, 9), lost: 0, called: null, none: false, problem: null, machines: [{ vm: "vm-100", ip: "10.1.0.5", good: true, leaving: false, problem: null, since: NOW - DAY, open: moves(4, 3) }] }], ending: [] },
  "/networks/shared": { fault: null, me: "me", networks: [shared], newer: [], nodes: [{ fingerprint: "n2", name: "node-2" }], port: 8472 }, "/networks/talks": { talks: [], full: false, more: 0 },
};
const points = (from) => Array.from({ length: 30 }, (_, i) => moves(from + (i % 5), 1));
const HISTORY = { interval: 5, node: { cpu: points(30), memory: points(40) }, vms: Object.fromEntries(VMS.map((v) => [v.id, { cpu: points(20), memory: points(30) }])), containers: { 200: { cpu: points(9), memory: points(9) } } };
const ME = { access: { role: "administrator", vms: null }, authenticator: false, company: null, directory: false, managed: false, recovery_left: 0, rights: [{ group: null, on: { kind: "all" }, permissions: [], role: "administrator" }], rules: true, second_factor: false, token: false, user: "ana" };

/** What the page asks for. `lacks` gets what nobody has written above. */
function server(now, lacks) {
  return async (url, { method = "GET" } = {}) => {
    const path = url.replace(/^\/api/, "").split("?")[0], vm = /^\/vms\/(\d+)$/.exec(path);
    const one = path === "/me" ? ME : /^\/tasks\/\d+$/.test(path) ? ANSWERS["/tasks"].find((t) => t.id === Number(path.slice(7))) : path === "/history" ? HISTORY : path === "/containers/200" ? container : vm ? VMS.find((v) => v.id === Number(vm[1])) : /\/metrics$/.test(path) ? { series: [], step: 60 }
      : path in ANSWERS ? ANSWERS[path] : ANSWERS[path.replace(/^\/vms\/\d+\//, "/vms/*/")];
    if (one === undefined || method !== "GET") lacks.add(`${method} ${path}`);
    const body = one === undefined ? { error: "Nobody answers this" } : at(one, now.turn), status = one === undefined ? 404 : 200, text = JSON.stringify(body);
    return { ok: status === 200, status, headers: new Headers({ "content-type": "application/json" }), text: async () => text, blob: async () => ({}), body: { getReader: () => ({ read: () => new Promise(() => {}), cancel() {} }) } };
  };
}

// ---- Is it the same? ----

const PRESSED = "button, a, input, select, textarea, summary";
const say = (e) => `${e.tagName.toLowerCase()} "${(e.getAttribute("aria-label") || e.textContent || e.attrs.name || "").trim().slice(0, 60)}"`;
const inside = (e, main) => { for (let x = e; x; x = x.parentNode) if (x === main) return true; return false; };
/** Where it is, so that whoever reads it finds it in the script. */
const where = (e) => { const p = e.closest("section, table, header, ul"); return p ? ` in ${p.tagName.toLowerCase()} "${(p.getAttribute("aria-label") || p.querySelector("h1, h2")?.textContent || p.className || "").slice(0, 40)}"` : ""; };

let wrong = [];
process.on("unhandledRejection", (e) => wrong.push(`it fails: ${e?.stack?.split("\n").slice(0, 3).join(" ") ?? e}`));
async function look(path) {
  wrong = [];
  const lacks = new Set(), now = { turn: 0, late: 0 };
  // Each time later than all that the pages wait before they ask again for something.
  const page = await openPage(root, { fetch: server(now, lacks), hash: `#${path}`, wrong, clock: () => Date.now() + now.late });
  const main = () => page.app.querySelector("main"), next = async () => { now.turn++; now.late += 400_000; await page.again(120); await new Promise((r) => setTimeout(r, 60)); };
  for (let i = 0; i < 100 && (!main() || main().classList.contains("loading")); i++) await new Promise((r) => setTimeout(r, 10));
  await next();
  const all = page.app.querySelectorAll("*"), before = new Map(), title = main()?.querySelector("h1")?.textContent;
  for (const e of all) if (e.matches(PRESSED) || !e.children.length && e.textContent.trim()) before.set(e, { pressed: e.matches(PRESSED), text: say(e), where: where(e) });
  const figures = main()?.textContent;
  await next();
  const text = main()?.textContent ?? "", others = new Set([...page.app.querySelectorAll("*")].map(say));
  for (const [e, was] of before) if (!inside(e, page.app) && others.has(was.text)) wrong.push(`${was.pressed ? "PRESSED" : "text"}: another ${was.text}${was.where}`);
  const odd = /.{0,40}(undefined|NaN|Invalid Date|\[object|\bnull\b).{0,20}/.exec(text);
  if (odd) wrong.push(`it writes: ${odd[0]}`);
  // Without an answer the page would look right because it is empty.
  for (const one of lacks) if (one.startsWith("GET ")) wrong.push(`nobody answers ${one}: write it above`);
  if (!title) wrong.push("the page stays blank");
  page.stop();
  return { wrong: [...new Set(wrong)], lacks, title, buttons: [...before.values()].filter((x) => x.pressed).length, moved: figures !== text, text };
}

const { PAGES } = (await openPage(root, { fetch: server({ turn: 0 }, new Set()), wrong: [] })).load("pages.js");
/** The pages that are of one thing need which one. */
const OF = { "/containers": ["/containers/200"], "/backups/files": ["/backups/b1/files"], "/backups/signs": ["/backups/signs/100"], "/logs/of": ["/logs/vm"], "/tasks": ["/tasks", "/activity"], "/tasks/of": ["/tasks/10", "/tasks/7", "/tasks/12"], "/screen": ["/screen/100"],
  "/networks/map": ["/networks/map", "/networks/map/edit", "/networks/map/network/lan~20", "/networks/map/port/node-1/eth1", "/networks/map/machine/node-1/100", "/networks/map/node/node-1", "/networks/map/see"] };
const paths = [...PAGES.flatMap((p) => (p.match ? OF[p.path] ?? [`${p.path}?`] : [p.path])), "/local", ...VMS.map((v) => `/vm/${v.id}`), `/vm/${GONE}`].filter((p) => !process.env.ONLY || p.slice(1) === process.env.ONLY);
let bad = 0, still = 0;
for (const path of paths) {
  const r = await look(path);
  // Whoever moved it needs to know how it went and where to go on.
  if (path === `/vm/${GONE}`) for (const words of ["is now on node-2", "stopped for 312 ms", "What it may do here…", "Open Nodes"]) if (!r.text.includes(words)) r.wrong.push(`the machine that was moved does not say: ${words}`);
  still += r.buttons;
  if (r.wrong.length) { bad++; console.error(`${path} (${r.title}):\n    ${r.wrong.join("\n    ")}`); }
  if (process.env.TELL) console.log(`${path}: ${r.title}, ${r.buttons} that can be pressed${r.moved ? "" : ", NO FIGURE MOVES"}${r.lacks.size ? `, nobody answers ${[...r.lacks].join(", ")}` : ""}${process.env.ONLY ? `\n${r.text}` : ""}`);
}

// ---- What stays does what the new one would do ----

{
  const { h, redraw } = (await openPage(root, { fetch: server({ turn: 0 }, new Set()), wrong: [] })).load("lib.js"), box = h("div"), did = [], faults = [];
  const must = (what, yes) => { if (!yes) faults.push(what); };
  const rows = (list, turn) => redraw(box, list.map((x) => h("li", { "data-key": x }, h("span", {}, `${x} ${turn}%`), h("button", { type: "button", onclick: () => did.push(`${x} ${turn}`) }, "Cancel"))));
  const button = (i) => box.querySelectorAll("button")[i], first = () => { rows(["a", "b"], 1); return [button(0), button(1)]; };
  let [a, b] = first();
  rows(["a", "b"], 2);
  must("the button is another after only a figure changed", button(0) === a && button(1) === b);
  must("the figure is not written", box.textContent === "a 2%Cancelb 2%Cancel");
  a.click();
  must(`the button does what it did before, not what it says now: ${did}`, did.join() === "a 2");
  rows(["b", "c"], 3);
  must("the button of a row that went away is that of another one", button(0) === b && button(1) !== a);
  rows(["c", "b"], 4);
  must("a row that moved is another", button(1) === b);
  // One that says or does another thing is another one.
  const one = (props, text) => { redraw(box, [h("button", { type: "button", ...props }, text)]); return button(0); };
  const start = one({}, "Start");
  must("a button that says another thing is the same", one({}, "Stop") !== start);
  const link = (href, text) => { redraw(box, [h("a", { href }, text)]); return box.querySelector("a"); }, to = link("#/a", "1 machine");
  must("a link that goes elsewhere is the same", link("#/a", "2 machines") === to && link("#/b", "2 machines") !== to);
  const field = (value, more) => { redraw(box, [h("input", { value }), more && h("p", {}, more)]); return box.querySelector("input"); }, typed = field("x", "1");
  typed.value = "what somebody types";
  must("what somebody types is lost", field("x", "2") === typed && typed.value === "what somebody types");
  must("a field stays with the old value when the server says another", field("y", "3").value === "y");
  const more = (n) => { redraw(box, [h("details", {}, h("summary", {}, "More"), `${n}`)]); return box.querySelector("details"); }, open = more(1);
  open.setAttribute("open", "");
  must("what somebody unfolded is folded again", more(2) === open && open.hasAttribute("open"));
  const quiet = h("button", { type: "button", onclick: () => did.push("old") }, "Go");
  redraw(box, [quiet]);
  redraw(box, [h("button", { type: "button" }, "Go")]);
  did.length = 0;
  button(0).click();
  must("a button that does nothing now does what it did", !did.length);
  if (faults.length) { bad++; console.error(`redraw, of lib.js:\n    ${faults.join("\n    ")}`); }
}

console.log(`${paths.length} pages asked again with other figures, ${still} things to press or write in, ${bad} pages wrong`);
process.exit(bad ? 1 : 0);
