// The cluster this node belongs to, and the services that run on it.

import { ask, attempt, btn, date, h, head, mib, missing, plural, run, state } from "./lib.js";
import { table } from "./widgets.js";
import { everywhere } from "./users.js";

export function clusterPage(S) {
  const title = h("p", { class: "muted" }), notes = h("ul", { class: "notes" }), out = h("div");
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
      { id: "role", label: "Role", value: (n) => (n.id === S.cluster.data.leader ? "Leader" : n.voter ? "Voter" : "Does not vote yet") },
      { id: "state", label: "Maintenance", value: (n) => (n.maintenance ? "Yes" : "No"), cell: (n) => (n.maintenance ? state("paused", "In maintenance") : "No") },
      { id: "address", label: "Address", hide: "narrow", value: (n) => n.address },
      { id: "domain", label: "Failure domain", hide: "medium", value: (n) => n.domain },
      { id: "cpus", label: "Cores", num: true, hide: "medium", value: (n) => n.capacity.cpus },
      { id: "memory", label: "Memory", num: true, hide: "narrow", value: (n) => n.capacity.memory_mib, cell: (n) => mib(n.capacity.memory_mib) },
      { id: "act", label: "", value: () => 0, sig: (n) => n.maintenance, cell: (n) => everywhere("administrator") && btn(n.maintenance ? "End maintenance" : "Maintenance…", () => maintain(n), "plain") },
    ],
    empty: () => h("p", {}, "No nodes"),
  });
  const leases = table({
    label: "Leases", id: (l) => l.vm, sort: "vm",
    columns: [{ id: "vm", label: "Machine", value: (l) => l.vm }, { id: "node", label: "Held by", value: (l) => nameOfNode(l.node) }, { id: "epoch", label: "Epoch", num: true, value: (l) => l.epoch }],
    empty: () => h("p", {}, "No machine is protected by the cluster yet."),
  });
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Cluster"), title)), notes, out],
    update() {
      const c = S.cluster, d = c.data;
      const kind = c.state;
      if (kind !== shown) {
        shown = kind;
        out.replaceChildren(...(kind === "ok" ? [h("div", { class: "bar" }, h("h2", {}, "Nodes")), nodes.el, h("div", { class: "bar" }, h("h2", {}, "Leases")), leases.el]
          : kind === "absent" ? [missing("This node works on its own", "To join several nodes, start the cluster service on this machine. Everything else keeps working without it.", "oxhive-cluster init --name NAME --address HOST:8700 --memory-mib MIB\noxhive-cluster serve")]
            : [missing("The cluster service is not answering", "The machines on this node are not affected.")]));
      }
      title.textContent = kind === "ok" ? `${d.quorum ? "Has quorum" : "No quorum"}, ${plural(d.nodes.length, "node")}, tolerates ${plural(d.failures_tolerated, "failure")}` : kind === "error" ? c.message : "Not configured";
      const warnings = d?.warnings ?? [];
      if (notes.dataset.key !== warnings.join()) { notes.dataset.key = warnings.join(); notes.replaceChildren(...warnings.map((w) => h("li", {}, w))); }
      if (kind === "ok") { nodes.set(d.nodes); leases.set(d.leases); }
    },
  };
}

const MODULE = { running: ["running", "Running"], starting: ["busy", "Starting"], backoff: ["busy", "Restarting"], failed: ["failed", "Failed"], stopping: ["busy", "Stopping"], stopped: ["stopped", "Stopped"] };
export function modulesPage(S) {
  const out = h("div");
  let shown = "";
  const list = table({
    label: "Services", id: (m) => m.name, sort: "name",
    columns: [
      { id: "name", label: "Service", value: (m) => m.name },
      { id: "state", label: "State", value: (m) => (MODULE[m.state] ?? ["", m.state])[1], sig: (m) => `${m.state} ${m.healthy}`, cell: (m) => (m.state === "running" && m.healthy === false ? state("busy", "Not answering") : state(...(MODULE[m.state] ?? ["busy", m.state]))) },
      { id: "restarts", label: "Restarts", num: true, value: (m) => m.restarts },
      { id: "since", label: "Since", hide: "narrow", value: (m) => m.since, cell: (m) => date(m.since) },
      { id: "pid", label: "Process", num: true, hide: "medium", value: (m) => m.pid ?? "–" },
      { id: "exit", label: "Last exit", hide: "medium", value: (m) => m.last_exit ?? "" },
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
          ? missing("The supervisor is not running", "Nobody restarts the services if they fail. Machines and this console work all the same.")
          : missing("The supervisor is not answering", m.message));
      }
      if (m.state === "ok") list.set(m.data.modules);
    },
  };
}
