// What the page of a cluster of two nodes says: that nothing is protected against the loss of a node without a third vote, what it offers,
// and what it says once there is one. Whatever it is pressed asks the server for exactly that.
// node --experimental-vm-modules crates/oxhive-vm/tests/tools/two-nodes.mjs [FOLDER]
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { openPage } from "./pretend.mjs";

const root = resolve(process.argv[2] ?? fileURLToPath(new URL("../../ui", import.meta.url)));
const third = (more) => ({ id: 3, kind: "drive", mark: "m1", name: "nas", title: "the shared drive nas", nonce: "n1", pair: [1, 2], by: "ana", at: 1.7e9, votes: true, rests: false, answers: true, why: null, spoilt: false, sees_other: true, took_ms: 4, ...more });
const drive = (mark, name, why_not = null) => ({ mark, name, why_not }), none = "If either node fails, the protected machines of both stop.";

/** Opens the page of the cluster and waits until it says what it should. */
async function look({ nodes = 2, third = null, offers = { refused: null, drives: [] }, role = "administrator" }, says, not = [], press) {
  const wrong = [], sent = [];
  const cluster = { id: 1, leader: 1, quorum: true, voters: 2, failures_tolerated: 0, warnings: [], removed: null, leases: [], missing: [], third, nodes: Array.from({ length: nodes }, (_, i) => ({ id: i + 1, name: `node-${i + 1}`, voter: true, maintenance: false, address: "192.0.2.1:8700", domain: "", capacity: { cpus: 8, memory_mib: 32768 } })) };
  const answers = { "/me": { user: "ana", access: { role, vms: [] }, rights: [{ group: null, on: { kind: "all" }, role, permissions: [] }], rules: false }, "/vms": [], "/tasks": [], "/fleet": { nodes: [] }, "/containers": { state: "absent" }, "/modules": { state: "absent" }, "/alerts": { state: "absent" },
    "/node": { arm: null, audit_failing: false, bridge_supported: true, confinement: "available", cores: 4, cpu_percent: 3, hostname: "node-1", memory_total: 8e9, memory_used: 1e9, nfs: null, os: "Linux", security: {}, uefi_supported: true, uptime: 60, version: "0.1.0" },
    "/nodes": { fingerprint: "a", listen: null, listening: { arrived: null, firewalls: [], fixed: false, port: null, problem: null }, moves: [], nodes: [] }, "/cluster": { state: "ok", data: cluster }, "/cluster/vote": offers };
  const fetch = async (url, o = {}) => {
    const path = url.replace(/^\/api/, "").split("?")[0], method = o.method ?? "GET";
    if (method !== "GET") sent.push([method, path, o.body ? JSON.parse(o.body) : null]);
    const body = method === "GET" ? answers[path] : {}, text = JSON.stringify(body ?? { error: "not pretended" });
    return { ok: Boolean(body), status: body ? 200 : 404, headers: new Headers({ "content-type": "application/json" }), text: async () => text };
  };
  const { app, stop } = await openPage(root, { fetch, wrong, hash: "#/cluster" });
  const panel = () => [...app.querySelectorAll("section")].find((s) => s.querySelector("h2")?.textContent === "Third vote" && !s.hidden);
  const text = () => panel()?.textContent ?? "";
  for (let i = 0; i < 200 && !(says.length ? says.every((s) => text().includes(s)) : i > 30); i++) await new Promise((r) => setTimeout(r, 10));
  const bad = says.filter((s) => !text().includes(s)).map((s) => `it does not say “${s}”`).concat(not.filter((s) => text().includes(s)).map((s) => `it says “${s}”`));
  if (!says.length && panel()) bad.push("the panel is there");
  if (press) {
    const b = [...(panel()?.querySelectorAll("button") ?? [])].find((x) => x.textContent === press[0]);
    b?.click();
    await new Promise((r) => setTimeout(r, 60));
    if (JSON.stringify(sent) !== JSON.stringify([press[1]])) bad.push(`“${press[0]}” sent ${JSON.stringify(sent)}`);
  }
  stop();
  return bad.length ? [...bad, ...wrong.slice(0, 2), `it says: ${text()}`] : [];
}

const good = { refused: null, drives: [drive("m1", "nas"), drive("m2", "old", "node-2: it is mounted with NFS 3")] };
const cases = {
  "nothing, and a drive that can": [{ offers: good }, [none, "Both nodes have the drive nas", "old cannot have it: node-2: it is mounted with NFS 3", "Use a witness…"], [], ["Give the vote to nas", ["PUT", "/cluster/vote", { drive: "m1" }]]],
  "nothing, and no drive that can": [{ offers: { refused: null, drives: [good.drives[1]] } }, [none, "so use a witness", "Use a witness…"], ["Give the vote"]],
  "nothing, and the other node is off": [{ offers: { refused: "node-2 does not answer. Both nodes have to be there for this", drives: [] } }, [none, "It cannot be chosen now: node-2 does not answer"], ["Give the vote"]],
  "nothing, for somebody who only looks": [{ role: "viewer", offers: good }, [none, "Somebody who manages availability"], ["Give the vote"]],
  "the drive votes": [{ third: third(), offers: good }, ["nas", "Votes", "Take it away…"], [none]],
  "the drive does not answer": [{ third: third({ answers: false, why: "it took more than 20 s" }), offers: good }, ["Does not answer this node", "it took more than 20 s"], [none]],
  "the drive went back": [{ third: third({ spoilt: true, answers: false, votes: true, why: "it gave back something older" }), offers: good }, ["It does not count any more", "Choose another one", "Choose a drive…"]],
  "a witness": [{ third: third({ kind: "witness", mark: undefined, address: "192.0.2.9:7443", name: "tiny", took_ms: 31 }), offers: good }, ["tiny", "192.0.2.9:7443", "31 ms"], [none]],
  "three nodes, and it rests": [{ nodes: 3, third: third({ votes: false, rests: true }) }, ["Not needed"], [none, "Change it…"]],
  "three nodes and nothing": [{ nodes: 3 }, []],
};
let bad = 0;
for (const [name, args] of Object.entries(cases)) {
  const wrong = await look(...args);
  if (wrong.length) { bad++; console.error(`${name}: ${wrong.join("\n    ")}`); }
}
console.log(`${Object.keys(cases).length} clusters, ${bad} wrong`);
process.exit(bad ? 1 : 0);
