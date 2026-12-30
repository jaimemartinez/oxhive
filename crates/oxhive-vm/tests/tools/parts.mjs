// Networks and containers come turned off. Whoever administers the whole node turns them on where they were going to use them, with one press
// and what it does said before, and goes on with what they were doing. Nobody else is offered it, and what cannot be done says why.
// node --experimental-vm-modules crates/oxhive-vm/tests/tools/parts.mjs [FOLDER]
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { openPage } from "./pretend.mjs";

const root = resolve(process.argv[2] ?? fileURLToPath(new URL("../../ui", import.meta.url)));
const networks = { node: "node-1", revision: "1", pending: null, crossing: null, shared: [], left_groups: [], ports: [], interfaces: [], addresses: ["192.0.2.1"], networks: [], problems: [], warnings: [], intent: { nodes: [{ name: "node-1", ip: "0.0.0.0" }], networks: [], groups: [], rules: [], exits: [], bonds: [], fronts: [] } };
const image = { digest: "sha256:aa", name: "docker.io/library/nginx:latest", kind: "app", size: 1e8, pulled: 1.7e9, boxes: [], run: { ports: ["80/tcp"], volumes: [], entrypoint: [], command: ["nginx"], env: [] } };

/** Opens the page, does what is said and gives what is wrong. `step` presses a button or waits for a text in what is in front. */
async function look({ at = "/networks", role = "administrator", part = {}, state = "absent", old = 0, why = null, os = "Debian 13", factor = false }, steps) {
  const wrong = [], sent = [], on = { networks: state === "ok", containers: state === "ok" };
  const mine = { user: "ana", second_factor: factor, access: { role, vms: [] }, rights: [{ group: null, on: { kind: "all" }, role, permissions: [] }], rules: false };
  const parts = () => ["networks", "containers"].map((p) => ({ part: p, on: on[p], starts: on[p], missing: [], used: [], ...part }));
  const answers = { "/me": () => mine, "/vms": () => [], "/tasks": () => [], "/fleet": () => ({ nodes: [] }), "/modules": () => ({ state: "absent" }), "/alerts": () => ({ state: "absent" }), "/cluster": () => ({ state: "absent" }), "/storage": () => [], "/isos": () => [],
    "/node": () => ({ arm: null, audit_failing: false, bridge_supported: true, confinement: "available", cores: 4, cpu_percent: 3, hostname: "node-1", memory_total: 8e9, memory_used: 1e9, nfs: null, os, security: {}, uefi_supported: true, uptime: 60, version: "0.1.0" }),
    "/nodes": () => ({ fingerprint: "a", listen: null, listening: { arrived: null, firewalls: [], fixed: false, port: null, problem: null }, moves: [], nodes: [] }),
    "/backups": () => ({ items: [], unreadable: [], policy: {} }), "/networks": () => (on.networks ? { state: "ok", data: networks } : { state: "absent", skipped: false }), "/networks/shared": () => ({ networks: [], nodes: [], me: "a" }),
    "/containers": () => (on.containers ? { state: "ok", data: [] } : { state: "absent" }), "/containers/status": () => ({ problems: [], warnings: [], platforms: ["linux/amd64"], pulling: null }), "/containers/images": () => [image], "/containers/volumes": () => [],
    "/setup/parts": () => (old ? null : parts()) };
  const fetch = async (url, o = {}) => {
    const path = url.replace(/^\/api/, "").split("?")[0], method = o.method ?? "GET";
    if (method !== "GET") sent.push([method, path, o.body ? JSON.parse(o.body) : null]);
    let body = answers[path]?.(), status = body ? 200 : old && path === "/setup/parts" ? old : 404;
    if (method === "POST" && path === "/setup/parts" && !why) { const b = JSON.parse(o.body); on[b.part] = b.to === "on"; body = parts().find((p) => p.part === b.part); }
    if (method === "POST" && path === "/setup/parts" && why) { body = null; status = 409; }
    const text = JSON.stringify(body ?? { error: why ?? "The service does not answer" });
    return { ok: Boolean(body), status, headers: new Headers({ "content-type": "application/json" }), text: async () => text };
  };
  const { app, body, stop } = await openPage(root, { fetch, wrong, hash: `#${at}` });
  // A dialog that was closed is still there, because this is not a browser.
  const front = () => [...body.querySelectorAll("dialog")].at(-1) ?? app, bad = [];
  const until = async (f) => { for (let i = 0; i < 300; i++) { const v = f(); if (v) return v; await new Promise((r) => setTimeout(r, 10)); } return null; };
  for (const [kind, what] of steps) {
    if (kind === "says") { if (!(await until(() => front().textContent.includes(what)))) { bad.push(`it does not say “${what}”`); break; } }
    if (kind === "not" && front().textContent.includes(what)) bad.push(`it says “${what}”`);
    if (kind === "press") {
      const b = await until(() => [...front().querySelectorAll("button"), ...body.querySelectorAll("[role=menuitem]")].find((x) => !x.hidden && !x.closest("[hidden]") && (x.textContent === what || x.attrs["aria-label"] === what)));
      if (!b) { bad.push(`there is no “${what}”`); break; }
      if (b.closest("form") && b.attrs.type !== "button") b.closest("form").dispatchEvent(new Event("submit", { cancelable: true })); else b.click();
    }
    if (kind === "sent") { await until(() => sent.length); if (JSON.stringify(sent) !== JSON.stringify(what)) bad.push(`it sent ${JSON.stringify(sent)}`); }
  }
  const said = front().textContent;
  stop();
  return bad.length ? [...bad, ...wrong.slice(0, 2), `it says: ${said.slice(0, 1500)}`] : [];
}

const turned = (part, to) => ["sent", [["POST", "/setup/parts", { part, to, proof: { code: "" } }]]], nothing = ["sent", []];
const cases = {
  "networks, and then the new one": [{}, [["says", "Networks of your own are turned off"], ["not", "systemctl"], ["press", "Turn on…"], ["says", "the network of the node stays as it is"], ["says", "node-1"], ["press", "Turn on"], turned("networks", "on"), ["says", "New network"], ["says", "Reaches"]]],
  "containers, on the way to the first one": [{ at: "/" }, [["press", "New container…"], ["says", "Turn on containers"], ["says", "kernel of the node"], ["press", "Turn on"], turned("containers", "on"), ["says", "nginx"]]],
  "somebody who only looks": [{ role: "viewer" }, [["says", "Whoever administers the whole node"], ["not", "Turn on…"]]],
  "a package is missing": [{ part: { missing: ["nftables"] } }, [["press", "Turn on…"], ["says", "apt update && apt install nftables"], ["not", "enable --now"], nothing]],
  "the part that does it is off": [{ old: 409 }, [["press", "Turn on…"], ["says", "It cannot be done from the page now"], ["says", "systemctl enable --now oxhive-net"], nothing]],
  "an older node": [{ old: 404 }, [["press", "Turn on…"], ["says", "older version"], ["says", "systemctl enable --now oxhive-net"], nothing]],
  "it does not start": [{ why: "It did not start: the address is taken" }, [["press", "Turn on…"], ["press", "Turn on"], ["says", "the address is taken"], turned("networks", "on")]],
  "it is used": [{ state: "ok", part: { used: ["network office", "machine web"] } }, [["press", "More of networks"], ["press", "Turn off networks of your own…"], ["says", "network office"], ["says", "machine web"], nothing]],
  "nobody uses it": [{ state: "ok" }, [["press", "More of networks"], ["press", "Turn off networks of your own…"], ["says", "does not start any more"], ["press", "Turn off"], turned("networks", "off")]],
  "nobody uses the containers": [{ state: "ok", at: "/containers/images" }, [["press", "More of containers"], ["press", "Turn off containers…"], ["says", "The images and the volumes stay"], ["press", "Turn off"], turned("containers", "off")]],
  "on Windows there are none": [{ os: "Windows 11" }, [["says", "need Linux"], ["not", "Turn on"]]],
  "with a second factor it is asked for": [{ factor: true }, [["press", "Turn on…"], ["says", "Code"]]],
};
let bad = 0;
for (const [name, args] of Object.entries(cases)) {
  const wrong = await look(...args);
  if (wrong.length) { bad++; console.error(`${name}: ${wrong.join("\n    ")}`); }
}
console.log(`${Object.keys(cases).length} ways, ${bad} wrong`);
process.exit(bad ? 1 : 0);
