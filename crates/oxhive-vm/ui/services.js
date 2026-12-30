// Services that several machines give together: one address, and each new connection goes to the
// machine that has the fewest.

import { api, attempt, btn, date, field, h, openDialog, plural, select, state } from "./lib.js";
import { menuButton, table } from "./widgets.js";

const NAME = { maxlength: 32, pattern: "[a-z0-9]([a-z0-9\\-]*[a-z0-9])?", title: "Lowercase letters, digits or hyphen", autocomplete: "off" };
const PORT = { type: "number", min: 1, max: 65535 };
const ONLY_HERE = "Only this node gives the service. If the node stops, so does the service, and high availability does not take it to another one. A machine that moves to another node is no longer of it.";
const NOWHERE = "It needs a network that is only of this node: create one above";
/** The node only shares them where nobody else could answer at the same address. */
const fits = (n) => Boolean(n.kind.local) || Object.keys(n.kind.vlan?.interfaces ?? {}).length === 1;

/** `lacks`: why whoever looks cannot change them, or null. */
export function sharedServices({ S, now, propose, lacks, vmName }) {
  let said = null, failed = "", busy = false;
  const note = h("p", { class: "error", role: "status", hidden: true }), ending = h("p", { class: "muted", hidden: true });

  const declared = () => now().intent.networks.flatMap((n) => (n.fronts ?? []).map((f) => ({ ...f, network: n.name })));
  /** What it stands on is gone, or another version wrote it. It is kept until somebody decides. */
  const broken = () => (now().intent.broken ?? []).map((b, i) => ({ ...b.front, name: b.front.name ?? "Without a name", network: b.network, broken: b, at: i }));
  const all = () => [...declared(), ...broken()];
  const key = (f) => (f.broken ? `broken/${f.at}/${f.network}/${f.name}` : `${f.network}/${f.name}`);
  const row = (f) => ({ ...f, live: said?.fronts.find((x) => key(x) === key(f)) });

  function health(f) {
    if (f.broken) return ["failed", "Does not work"];
    if (failed) return ["busy", "Not known"];
    if (said?.problem) return ["failed", "Not shared"];
    if (!f.live) return ["busy", "Starting"];
    if (f.live.problem) return ["failed", "Not shared"];
    const all = f.live.machines.filter((m) => !m.leaving), good = all.filter((m) => m.good).length;
    if (!all.length) return ["failed", "Without machines"];
    if (f.live.none || all.every((m) => m.problem && !m.good)) return ["failed", "No machine answers"];
    if (all.some((m) => m.good === null && !m.problem)) return ["busy", "Checking"];
    return good < all.length ? ["warn", `${good} of ${all.length} answer`] : ["running", "Working"];
  }

  /** Of all the services: the program of before only says how many. */
  const older = () => !failed && said?.before && `Still open from before the last update: ${plural(said.before.open, "connection")}, in the services of this node. What is left is cut at ${date(said.before.until)}.`;
  const machineState = (m) => (m.leaving ? ["busy", "Leaving"] : m.good === null ? (m.problem ? ["stopped", "Not used"] : ["busy", "Checking"]) : m.good ? ["running", "Answers"] : ["failed", "Does not answer"]);

  function details(f) {
    if (f.broken) {
      return openDialog(`Service ${f.name}`, [
        h("p", { class: "error" }, `${f.broken.why}.`),
        h("p", {}, f.broken.newer ? "Nothing of it is lost: with the version that wrote it, it works again." : f.network ? "Nobody can call it. Edit it so that it works again, or delete it. It does not come back by itself." : "The networks go on working. The file is kept on the node, beside the new one, when something is changed here."),
      ], "Close", () => {}, { only: true });
    }
    const l = f.live, more = (m) => [m.problem, m.good !== null && m.since && `${m.good ? "Answers" : "Out"} since ${date(m.since)}`, m.good !== null && `${m.open} open`].filter(Boolean).join(". ");
    openDialog(`Service ${f.name}`, [
      h("ul", { class: "steps" }, [
        `Address: ${f.address}, port ${f.port}`, l?.called && `Name: ${l.called}`, f.from ? `Only the group ${f.from} may call it` : `Everybody in ${f.network} may call it`,
        l && `Connections: ${l.open} open, ${l.total} since it began${l.lost ? `, ${l.lost} that no machine took` : ""}`,
      ].filter(Boolean).map((t) => h("li", {}, t))),
      (failed || said?.problem || l?.problem) && h("p", { class: "error" }, failed || said?.problem || l.problem),
      older() && h("p", {}, older()),
      l?.none && h("p", { class: "error" }, "No machine passes the test, so new connections are tried on all of them."),
      l && h("ul", { class: "plan" }, l.machines.map((m) => h("li", {}, h("div", { class: "grow" }, `${vmName(m.vm)} ${m.ip ?? ""}`,
        h("small", {}, m.leaving ? `No longer of the service. ${plural(m.open, "connection")} still open.` : more(m))), state(...machineState(m))))),
      h("p", { class: "muted" }, "Every 3 seconds the node opens a connection to each machine. One that fails three times in a row gets no new ones until it answers again."),
      h("p", { class: "muted" }, ONLY_HERE),
    ], "Close", () => {}, { only: true });
  }

  function dialog(old) {
    const N = now(), nets = N.intent.networks.filter(fits);
    const of = (name) => [...new Set(N.ports.filter((p) => p.network === name).map((p) => p.vm))];
    const net = select("Network", "network", nets.map((n) => [n.name, n.name]), nets.find((n) => n.name === old?.network)?.name ?? (nets.find((n) => of(n.name).length > 1) ?? nets[0]).name);
    const groups = N.intent.groups.map((g) => [g.name, g.name]);
    const to = select("Machines", "to", [["", "Choose them now"], ...groups.map(([g]) => [g, `The group ${g}`])], groups.some(([g]) => g === old?.to) ? old.to : "");
    const pick = h("div", { class: "choices" }), address = h("div");
    const chosen = () => nets.find((n) => n.name === net.querySelector("select").value);
    const drawNet = () => {
      const n = chosen(), ids = of(n.name);
      pick.replaceChildren(...(ids.length ? ids.map((id) => h("label", {}, h("input", { type: "checkbox", name: "vm", value: id }), vmName(id))) : [h("p", { class: "muted" }, `No machine has a card in ${n.name} yet`)]));
      address.replaceChildren(field("Address", "address", { required: !n.dhcp, placeholder: n.dhcp ? "Optional: a free one is chosen" : "One of the network that nobody uses", value: old?.network === n.name ? old.address : "" }));
    };
    const drawTo = () => { pick.hidden = to.querySelector("select").value !== ""; };
    net.addEventListener("change", drawNet);
    to.addEventListener("change", drawTo);
    net.hidden = Boolean(old && !old.broken);
    drawNet();
    drawTo();
    openDialog(old ? `Service ${old.name}` : "New service", [
      field("Name", "name", { ...NAME, value: old?.name ?? "", readonly: Boolean(old), placeholder: "web" }), net,
      field("Port", "port", { ...PORT, value: old?.port ?? "" }, "TCP"),
      field("Port in the machines", "to_port", { ...PORT, required: false, value: old?.to_port ?? "" }, undefined, "Leave it empty if it is the same."),
      to, pick, address,
      select("Who may call it", "from", [["", "The whole network"], ...groups.map(([g]) => [g, `Only the group ${g}`])], old?.from ?? ""),
      h("label", { class: "check" }, h("input", { type: "checkbox", name: "proxy", checked: Boolean(old?.proxy) }), h("span", {}, "Tell the machines who calls, with the PROXY protocol. Only for programs that are set to expect it: with the others the service would not work.")),
      h("p", { class: "muted" }, "The machines see the address of the service, not that of whoever calls. It needs no rule to reach them."),
      h("p", { class: "muted" }, ONLY_HERE),
    ], "Continue", (f) => {
      const name = f.get("name"), network = net.querySelector("select").value, vms = f.getAll("vm"), at = f.get("address").trim();
      if (!f.get("to") && !vms.length) throw new Error("Choose the machines that give it");
      if (!f.get("to") && N.intent.groups.some((g) => g.name === name)) throw new Error(`There is already a group called ${name}: choose it in Machines, or give the service another name`);
      const other = f.get("to_port") && f.get("to_port") !== f.get("port");
      const next = { name, port: Number(f.get("port")), to: f.get("to") || name, ...(at && { address: at }), ...(other && { to_port: Number(f.get("to_port")) }), ...(f.get("from") && { from: f.get("from") }), ...(f.get("proxy") && { proxy: true }) };
      return propose(old ? `Change the service ${name}` : `Create the service ${name}`, (i) => {
        if (!f.get("to")) i.groups.push({ name, vms });
        const n = i.networks.find((x) => x.name === network);
        if (old?.broken) i.broken.splice(old.at, 1);
        n.fronts = old && !old.broken ? n.fronts.map((x) => (x.name === name ? next : x)) : [...(n.fronts ?? []), next];
      });
    }, { wide: true });
  }

  const remove = (f) => attempt(propose(`Delete the service ${f.name}`, (i) => {
    if (f.broken) return i.broken.splice(f.at, 1);
    const n = i.networks.find((x) => x.name === f.network);
    n.fronts = n.fronts.filter((x) => x.name !== f.name);
  }, true));
  const fixed = (f) => f.broken && (f.broken.newer ? "A later version wrote it: it is changed with that one, or deleted"
    : !f.network ? "It is not known of which network it is: it can only be deleted" : !now().intent.networks.some(fits) && NOWHERE);
  const menu = (f) => [
    { label: "Details…", icon: "network", run: () => details(f) },
    { label: "Edit…", icon: "edit", why: lacks ?? fixed(f), run: () => dialog(f) },
    { label: "Delete…", icon: "trash", danger: true, why: lacks, run: () => remove(f) },
  ];
  const where = (f) => (f.address ? `${f.address}:${f.port}` : "");
  const list = table({
    label: "Services of several machines", id: key, name: (f) => f.name, sort: "name", menu, open: details,
    columns: [
      { id: "name", label: "Service", value: (f) => f.name, sig: (f) => JSON.stringify([f.name, where(f), f.live?.called, f.broken?.why]), cell: (f) => h("div", { class: "alert-text tight" }, f.name, h("small", { class: "only-narrow num" }, where(f)), f.live?.called && h("small", {}, f.live.called), f.broken && h("small", {}, f.broken.why)) },
      { id: "state", label: "State", value: (f) => health(f)[1], cell: (f) => state(...health(f)) },
      { id: "address", label: "Address", hide: "narrow", value: where, cell: (f) => h("span", { class: "num" }, where(f)) },
      { id: "to", label: "Group", hide: "narrow", value: (f) => f.to },
      { id: "open", label: "Open", num: true, hide: "narrow", value: (f) => f.live?.open ?? 0 },
      { id: "more", label: "", value: () => 0, cell: (f) => menuButton(() => menu(row(all().find((x) => key(x) === key(f)) ?? f)), `Actions for ${f.name}`) },
    ],
    empty: () => h("p", {}, "Several machines that do the same can answer at one address. If one stops, the others go on."),
  });
  const tool = btn("New service…", () => dialog());
  tool.hidden = Boolean(lacks);

  function draw() {
    if (!now()) return;
    const any = declared(), wrong = any.length ? failed || said?.problem : "";
    tool.disabled = !now().intent.networks.some(fits);
    tool.title = tool.disabled ? NOWHERE : "";
    note.hidden = !wrong;
    note.textContent = wrong || "";
    ending.hidden = !any.length || !older();
    ending.textContent = older() || "";
    list.set(all().map(row));
  }

  return {
    tool, el: h("div", {}, note, ending, list.el),
    /** With the networks, that are read again every few seconds. */
    async update() {
      draw();
      if (busy || !declared().length) return;
      busy = true;
      try { said = await api(`${S.base}/networks/services`); failed = ""; } catch (e) { failed = e.message; }
      busy = false;
      draw();
    },
  };
}
