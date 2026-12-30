// The cluster this node belongs to, and the services that run on it.

import { ask, attempt, btn, date, h, head, mib, openDialog, plural, redraw, run, state } from "./lib.js";
import { CLUSTER, EDIT, RESTART, guide, off, onLinux, steps } from "./steps.js";
import { menuButton, table } from "./widgets.js";
import { everywhere } from "./users.js";
import { out as takenOut, removeNode } from "./leave.js";
import { votePanel } from "./vote.js";

/** What it can stand now and, if some are missing, with all of them. */
const standing = (d) => {
  const all = d.failures_tolerated_with_all ?? d.failures_tolerated;
  return !d.quorum || all === d.failures_tolerated ? `tolerates ${plural(all, "failure")}${d.quorum ? "" : " when all its nodes answer"}`
    : `${d.failures_tolerated ? `now tolerates ${plural(d.failures_tolerated, "failure")}` : "now tolerates no failure"}, and ${all} when all its nodes answer`;
};

const command = (S) => (onLinux(S) ? CLUSTER : "oxhive-cluster");

/** A node that joined with the memory that it had then, as the page of before wrote it, and has more now. */
function grown(S, d) {
  const mine = d?.nodes.find((n) => n.id === d.id)?.capacity.memory_mib, has = Math.floor(S.node.memory_total / 2 ** 20);
  if (d?.memory !== "before" || !(mine > 0) || mine >= has - has / 32) return null;
  return h("li", {}, `This node is in the cluster with ${mib(mine)} of memory and it has ${mib(has)}, so the rest is not given to its machines. If nobody chose that, let it follow what the node has:`, h("pre", {}, `${command(S)} memory automatic`));
}

/** Without a majority, only a person knows whether the others are lost. It is never done from here: what it needs to be told is asked for on the node itself. */
function alone(S, d) {
  if (d?.quorum !== false || !everywhere("administrator")) return null;
  const linux = onLinux(S);
  return h("li", {}, "Turn on the nodes that are off, or give them back their network: when most of them answer, it goes on by itself. ", btn("If they will never come back…", () =>
    openDialog("Let this node go on alone", h("div", { class: "fields inner" },
      h("p", {}, "It becomes the only node of its cluster, and it can start the protected machines whose disks it sees. What the others agreed later than this node knows is lost."),
      h("p", {}, "Go and look at the others first. If one of them is still running, there are two clusters, and a machine could run twice and its disk be lost."),
      steps([
        linux ? ["Stop Oxhive on this node. The machines go on running.", "systemctl stop oxhive"] : ["Close Oxhive on this node. The machines go on running."],
        ["It says which nodes would be out for ever, and it changes nothing until their names and a sentence are written.", `${command(S)} go-on-alone`],
        linux ? ["Start Oxhive again.", "systemctl start oxhive"] : ["Start Oxhive again."],
      ])), "Close", () => {}, { wide: true, only: true }), "plain"));
}

export function clusterPage(S) {
  const title = h("p", { class: "muted" }), notes = h("ul", { class: "notes" }), out = h("div"), vote = votePanel(S);
  let shown = "";
  const nameOfNode = (id) => S.cluster.data?.nodes.find((n) => n.id === id)?.name ?? String(id);
  const maintain = (n) => {
    const change = () => run(`${S.base}/cluster/nodes/${n.id}/maintenance`, { method: "PUT", body: { active: !n.maintenance } });
    n.maintenance ? attempt(change()) : ask(`Put ${n.name} in maintenance`, "It receives no new machines. The ones it is running stay where they are.", "Start maintenance", change);
  };
  const nodes = table({
    label: "Nodes", id: (n) => n.id, sort: "name",
    columns: [
      { id: "name", label: "Node", value: (n) => n.name },
      { id: "role", label: "Role", value: (n) => (n.id === S.cluster.data.leader ? "Leader" : n.voter ? "Voter" : "Does not vote yet") + (S.cluster.data.missing?.includes(n.name) ? ", does not answer" : "") },
      { id: "state", label: "Maintenance", value: (n) => (n.maintenance ? "Yes" : "No"), cell: (n) => (n.maintenance ? state("paused", "In maintenance") : "No") },
      { id: "address", label: "Address", hide: "narrow", value: (n) => n.address },
      { id: "domain", label: "Failure domain", hide: "medium", value: (n) => n.domain },
      { id: "cpus", label: "Cores", num: true, hide: "medium", value: (n) => n.capacity.cpus },
      { id: "memory", label: "Memory", num: true, hide: "narrow", value: (n) => n.capacity.memory_mib, cell: (n) => mib(n.capacity.memory_mib) },
      { id: "act", label: "", value: () => 0, sig: (n) => n.maintenance, cell: (n) => everywhere("administrator", "availability-manage") && menuButton(() => [
        { label: n.maintenance ? "End maintenance" : "Maintenance…", icon: n.maintenance ? "play" : "pause", run: () => maintain(n) },
        { label: "Remove from the cluster…", icon: "exit", danger: true, run: () => attempt(removeNode(S, n)) }], `Actions for ${n.name}`) },
    ],
    empty: () => h("p", {}, "No nodes"),
  });
  const leases = table({
    label: "Leases", id: (l) => l.vm, sort: "vm",
    columns: [{ id: "vm", label: "Machine", value: (l) => l.vm }, { id: "node", label: "Held by", value: (l) => nameOfNode(l.node) }, { id: "epoch", label: "Epoch", num: true, value: (l) => l.epoch }],
    empty: () => h("p", {}, "No machine is protected by the cluster yet."),
  });
  const left = table({
    label: "Removed nodes", id: (g) => g.id, sort: "at",
    columns: [{ id: "name", label: "Node", value: (g) => g.name }, { id: "at", label: "Removed", value: (g) => g.at, cell: (g) => date(g.at) }, { id: "by", label: "By", value: (g) => g.by }],
    empty: () => h("p", {}, "None"),
  });
  const gone = h("section", { hidden: true }, h("div", { class: "bar" }, h("h2", {}, "Removed nodes")), left.el);
  const form = () => guide("Make a cluster", ["On the first node it is created; the others join it with an invitation that is used once."],
    [["This is", "first", "yes", [["yes", "The first node"], ["", "One that joins"]]], ["Name", "name", S.node.hostname ?? "node"], ["Address", "address", "192.0.2.10:8700", { placeholder: "HOST:8700" }]],
    ({ first, name, address }) => {
      const linux = onLinux(S), prefix = command(S), self = `--name ${name} --address ${address}`;
      return [!first && ["On a node that is already in the cluster, ask for an invitation. It is valid for ten minutes.", `${prefix} invite`],
        [first ? "Create it on this node. The address has to be the one where the others reach it, and cannot be changed later." : "Join with it. It is asked for, so that it does not stay in the history of the terminal.", first ? `${prefix} init ${self}` : `${prefix} join - ${self}`],
        ...(linux ? [["Open the configuration and add the service.", EDIT, `[[modules]]\nname = "cluster"\ncommand = "oxhive-cluster"\nargs = ["--data", "/var/lib/oxhive/cluster", "serve"]\nhealth_url = "http://127.0.0.1:8701/healthz"`], RESTART] : [["Leave it running.", "oxhive-cluster serve"]])];
    });
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Cluster"), title)), notes, out],
    update() {
      const c = S.cluster, d = c.data;
      const kind = c.state === "ok" && d.removed ? `removed ${d.removed.at}` : c.state;
      if (kind !== shown) {
        shown = kind;
        out.replaceChildren(...(kind === "ok" ? [vote.el, h("div", { class: "bar" }, h("h2", {}, "Nodes")), nodes.el, h("div", { class: "bar" }, h("h2", {}, "Leases")), leases.el, gone]
          : d?.removed ? [takenOut(d.removed, onLinux(S))]
          : kind === "absent" ? [off("This node is not in a cluster", "A cluster keeps an agreement between nodes about who is there and which one holds each machine. It is what starting machines elsewhere after a failure will need. It takes three nodes, or two and a shared drive or a tiny computer with the third vote.",
            "It is not needed to manage several nodes from one place, nor to move machines between them: pairing them is enough.", null, h("a", { class: "btn", href: "#/nodes" }, "Pair nodes"), everywhere("administrator") && btn("How to make a cluster…", form, "plain"))]
            : [off("The cluster service is not answering", c.message, "The machines on this node are not affected.")]));
      }
      title.textContent = kind === "ok" ? `${d.quorum ? "Has quorum" : "No quorum"}, ${plural(d.nodes.length, "node")}, ${standing(d)}` : "";
      const warnings = d?.removed ? [] : d?.warnings ?? [], more = d?.removed ? [] : [alone(S, d), grown(S, d)].filter(Boolean), key = [...warnings, ...more.map((m) => m.textContent)].join();
      if (notes.dataset.key !== key) { notes.dataset.key = key; redraw(notes, [...warnings.map((w) => h("li", { class: d.nodes.some((n) => w.startsWith(`${n.name} `)) && "names" }, w)), ...more]); }
      if (kind === "ok") { vote.update(d); nodes.set(d.nodes); leases.set(d.leases); left.set(d.gone ?? []); gone.hidden = !d.gone?.length; }
    },
  };
}

const MODULE = { running: ["running", "Running"], starting: ["busy", "Starting"], backoff: ["busy", "Restarting"], failed: ["failed", "Failed"], stopping: ["busy", "Stopping"], stopped: ["stopped", "Stopped"] };
/** For how long it has not answered, although it is seen to work. */
const silent = (m) => (m.silent_since ? Math.max(0, Math.round((Date.now() / 1000 - m.silent_since) / 5) * 5) : null);

export function modulesPage(S) {
  const out = h("div");
  let shown = "";
  const list = table({
    label: "Services", id: (m) => m.name, sort: "name",
    columns: [
      { id: "name", label: "Service", value: (m) => m.name },
      { id: "state", label: "State", value: (m) => (MODULE[m.state] ?? ["", m.state])[1], sig: (m) => `${m.state} ${m.healthy} ${silent(m)} ${m.waits_for_drive}`, cell: (m) => (silent(m) !== null ? state("warn", m.waits_for_drive ? `Waiting for a drive for ${silent(m)} s: it is not restarted, because it could not end. Look at the drives of this node` : `Slow: it has not answered for ${silent(m)} s`) : m.state === "running" && m.healthy === false ? state("warn", "Not answering") : state(...(MODULE[m.state] ?? ["busy", m.state]))) },
      { id: "restarts", label: "Restarts", num: true, value: (m) => m.restarts },
      { id: "since", label: "Since", hide: "narrow", value: (m) => m.since, cell: (m) => date(m.since) },
      { id: "pid", label: "Process", num: true, hide: "medium", value: (m) => m.pid ?? "–" },
      { id: "exit", label: "Last exit", hide: "medium", value: (m) => m.last_exit ?? "" },
      { id: "log", label: "", value: () => 0, cell: (m) => everywhere("administrator", "logs-view") && h("a", { class: "btn plain", href: `${S.link}/logs/${m.name}`, "aria-label": `Log of ${m.name}` }, "Log") },
    ],
    empty: () => h("p", {}, "The supervisor has no services configured."),
  });
  return {
    el: [head("Services", h("p", { class: "muted" }, "Each one is a separate process: if one fails, the rest keep working")), out],
    update() {
      const m = S.modules;
      if (m.state !== shown) {
        shown = m.state;
        out.replaceChildren(m.state === "ok" ? list.el : m.state === "absent"
          ? off("Nobody restarts the services if they fail", "This server was started on its own. The supervisor starts it together with the alerts, and starts again whatever fails.", "The machines and this page work all the same.",
            onLinux(S) ? [["With the package installed, it is the service of the system.", "systemctl enable --now oxhive"], ["Without the package, close this server and start this instead. The machines go on running.", "oxhive run"]] : [["Close this server and start this instead. The machines go on running.", "oxhive run"]])
          : off("The supervisor is not answering", m.message, "The machines and this page work all the same.", onLinux(S) && [["See what it says.", "journalctl -u oxhive -n 50 --no-pager"]]));
      }
      if (m.state === "ok") list.set(m.data.modules);
    },
  };
}
