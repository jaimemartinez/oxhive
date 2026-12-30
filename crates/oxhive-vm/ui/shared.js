// Networks between nodes: who is in them, whether they hear each other and what they agreed.

import { api, ask, attempt, btn, clock, date, field, h, openDialog, plural, redraw, run, select, state } from "./lib.js";
import { menuButton, table } from "./widgets.js";
import { everywhere, lessHere } from "./users.js";
import { COLUMNS, EMPTY, exitDialog, inWords } from "./exits.js";

const words = (text) => text.split(/[\s,]+/).filter(Boolean);
const LABEL = { maxlength: 32, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore", autocomplete: "off" };
const when = (s) => (new Date(s * 1000).toDateString() === new Date().toDateString() ? clock(s) : date(s));
const source = (r) => r.from.group ?? r.from.cidr;

const nodeChoices = (V, chosen) => {
  const known = new Map([...V.nodes.map((x) => [x.fingerprint, x.name]), ...chosen.map((m) => [m.fingerprint, m.name])]);
  return h("div", { class: "choices" }, known.size
    ? [...known].map(([id, text]) => h("label", {}, h("input", { type: "checkbox", name: "member", value: id, checked: chosen.some((m) => m.fingerprint === id) }), text))
    : h("p", { class: "muted" }, "Pair this node with others first, in Nodes"));
};
const router = (d) => field("Router", "gateway", { required: false, placeholder: "Optional: address of the machine that is the way out", value: d?.gateway ?? "" });
const dns = (d) => field("DNS servers", "dns", { required: false, placeholder: "Optional", value: d?.dns.join(", ") ?? "" });
const naming = (d) => select("Names", "names", [["", "No"], ["1", `Machines find each other as web.${d?.name ?? "red"}.internal`]], d?.names ? "1" : "");
const about = () => h("p", { class: "muted" }, "With names, it is each node that asks the DNS servers for the names of the outside. Names, IPv6 and rules for what leaves need a version of Oxhive that knows about them on every node. Turn names and IPv6 off before going back to an older one.");
const six = (d) => field("IPv6", "six", { required: false, placeholder: "Optional: auto, or 2001:db8:1::/64", value: d?.ipv6 ?? "" });
const aboutSix = () => h("p", { class: "muted" }, "With auto, the network gets a private block of its own. Each machine has one address in it, given by DHCPv6: a system that does not ask for it that way only has the one of its cable, fe80::.");
const common = (V, f) => ({ ipv6: f.get("six").trim(), names: Boolean(f.get("names")), gateway: f.get("gateway").trim() || null, dns: words(f.get("dns")), members: [V.me, ...f.getAll("member")] });

/** `V` is what the node said of its networks between nodes, `chosen` the nodes that are already picked, and `done` gets what was written. */
/** `by` is the node that makes it, when that is not the one of the page: then the others accept it by the same order. */
export function betweenForm(V, { chosen = [], done, by }) {
  openDialog("New network between nodes", [
    field("Name", "name", { maxlength: 11, pattern: "[a-z][a-z0-9\\-]*", title: "Lowercase letters, digits or hyphen, starting with a letter", autocomplete: "off" }),
    field("Addresses", "cidr", { placeholder: "10.20.0.0/24" }),
    select("At most", "shares", [4, 8, 16, 32].map((n) => [n, `${n} nodes`]), 8),
    router(), dns(), naming(), six(), aboutSix(), about(), by && h("p", {}, `${by} makes it, with these nodes:`), nodeChoices(V, chosen),
    h("p", { class: "muted" }, "Each node gives addresses of its own part of the range, so the range and the number of nodes cannot be changed later. ", by ? "The others accept it when you apply the drawing." : "The others have to accept the network before anything reaches them."),
  ], "Create", (f) => done({ ...common(V, f), name: f.get("name"), cidr: f.get("cidr").trim(), shares: Number(f.get("shares")) }), { wide: true });
}

export function sharedNetworks(S) {
  const admin = everywhere("administrator", "networks-manage"), lacks = lessHere("administrator", "networks-manage"), url = `${S.base}/networks/shared`;
  const el = h("div"), notes = h("ul", { class: "notes" });
  let V = { networks: [], nodes: [], me: "" }, shown = "", stopped = false;

  const find = (id) => V.networks.find((n) => n.id === id);
  const others = (n) => n.members.filter((m) => !m.me);
  const exits = (n) => n.definition.exits ?? [];
  const name = (n) => n.definition.name;
  /** Why it cannot be edited: that takes this node in it, and one version of it. */
  const fixed = (n) => lacks ?? (!n.member ? "This node was taken out of it" : n.conflicts.length > 0 && "It has two versions: choose one first");
  const cardsOf = (n) => n.members.flatMap((m) => m.cards.map((c) => ({ ...c, node: m.name })));
  const machine = (n, mac) => cardsOf(n).find((c) => c.mac === mac)?.name ?? mac;

  async function load() {
    const v = await api(url);
    if (stopped) return;
    V = v;
    draw();
  }
  const send = (path, options) => run(`${url}${path}`, options).finally(() => load().catch(() => {}));
  /** Over the version that was on the screen: if somebody changed it since then, the node says so. */
  function change(n, next) {
    const d = n.definition;
    const now = { gateway: d.gateway, dns: d.dns, members: d.members.map((m) => m.fingerprint), groups: d.groups, rules: d.rules };
    return send(`/${n.id}`, { method: "PUT", body: { revision: n.revision, change: { ...now, ...next } } });
  }

  // ---- Networks ----

  function connection(n, m) {
    if (m.me) return ["running", "This node"];
    if (!m.paired) return ["failed", "Not paired with this node"];
    if (!m.accepted) return ["stopped", m.heard ? "Has not accepted it yet" : "Not reachable, or has not accepted it"];
    if (!n.accepted || !n.member) return ["stopped", "Not connected"];
    if (!m.contact) return ["unknown", "Connecting"];
    return m.contact.connected ? ["running", "Connected"] : ["failed", "Not connected"];
  }
  function health(n) {
    if (!n.accepted) return ["warn", `Invitation from ${n.from}`];
    if (!n.member) return ["failed", "This node was taken out"];
    if (n.conflicts.length) return ["failed", "Two versions"];
    if (n.problems.length) return ["failed", "Needs attention"];
    const all = others(n), up = all.filter((m) => connection(n, m)[1] === "Connected").length;
    return [up === all.length ? "running" : "warn", all.length ? `${up} of ${plural(all.length, "node")} connected` : "Only this node"];
  }

  const create = () => betweenForm(V, { done: (body) => send("", { method: "POST", body }) });
  const edit = (n) => openDialog(`Network ${name(n)}`, [router(n.definition), dns(n.definition), naming(n.definition), six(n.definition), aboutSix(), about(), nodeChoices(V, others(n))], "Save", (f) => change(n, common(V, f)), { wide: true });
  const accept = (n) => openDialog(`Accept ${name(n)}`, [
    h("p", {}, `Machines of this node that you put on ${name(n)} (${n.definition.cidr}) and those of ${others(n).map((m) => m.name).join(", ")} will reach each other as its rules allow. Traffic between nodes is encrypted.`),
  ], "Accept", () => send(`/${n.id}/accept`, { method: "POST" }));
  const leave = (n) => ask(n.accepted ? `Leave ${name(n)}` : `Decline ${name(n)}`, n.accepted
    ? "The network goes on in the other nodes. This one forgets it; to come back it has to be invited again."
    : "It will be offered again for as long as the other node has this one in the network.", n.accepted ? "Leave" : "Decline", () => send(`/${n.id}`, { method: "DELETE" }));

  /** What each version has that the other does not, in words. */
  function lines(n, d) {
    const who = (m) => m.fingerprint === V.me ? "this node" : n.members.find((x) => x.fingerprint === m.fingerprint)?.name ?? m.name;
    return [
      `Version ${d.version}, with ${d.members.map(who).join(", ")}`,
      `Router: ${d.gateway ?? "none"}. DNS: ${d.dns.join(", ") || "none"}. Names: ${d.names ? "yes" : "no"}. IPv6: ${d.ipv6 ?? "no"}`,
      ...d.groups.map((g) => `Group ${g.name}: ${g.macs.map((m) => machine(n, m)).join(", ") || "nobody"}`),
      ...d.rules.map((r) => `${source(r)} may reach ${r.to} on ${r.services.join(", ")}`),
      ...(d.exits ?? []).map(inWords),
    ];
  }
  function resolve(n, c) {
    const [mine, theirs] = [lines(n, n.definition), lines(n, c.definition)];
    const list = (a, b) => h("ul", { class: "steps" }, a.map((x) => h("li", {}, b.includes(x) ? x : h("b", {}, x))));
    openDialog(`Two versions of ${name(n)}`, [
      h("p", {}, `This node and ${c.name} changed the network without hearing each other. Choose which one stays; the other is discarded on every node.`),
      h("p", {}, "On this node:"), list(mine, theirs), h("p", {}, `On ${c.name}:`), list(theirs, mine),
      select("Keep", "ours", [["1", "The one of this node"], ["", `The one of ${c.name}`]], "1"),
    ], "Keep it everywhere", (f) => send(`/${n.id}/resolve`, { method: "POST", body: { revision: n.revision, node: c.node, ours: Boolean(f.get("ours")) } }), { wide: true });
  }

  const menu = (n) => (n.accepted ? [
    { label: "Edit…", icon: "edit", why: fixed(n), run: () => edit(n) },
    { label: "New group…", icon: "plus", why: fixed(n), run: () => groupDialog(n) },
    { label: "New rule…", icon: "plus", why: fixed(n) || (!n.definition.groups.length && "A rule needs a group: make one first"), run: () => ruleDialog(n) },
    { label: "New rule for what leaves…", icon: "plus", why: fixed(n) || (!n.definition.groups.length && "A rule needs a group: make one first"), run: () => leavingDialog(n) },
    { label: "Leave…", icon: "exit", danger: true, why: lacks, run: () => leave(n) },
  ] : [
    { label: "Accept…", icon: "plus", why: lacks, run: () => accept(n) },
    { label: "Decline…", icon: "trash", danger: true, why: lacks, run: () => leave(n) },
  ]);
  const nets = table({
    label: "Networks between nodes", id: (n) => n.id, sort: "name", menu,
    columns: [
      { id: "name", label: "Name", value: name },
      { id: "state", label: "State", value: (n) => health(n)[1], cell: (n) => state(...health(n)) },
      { id: "cidr", label: "Addresses", hide: "narrow", value: (n) => [n.definition.cidr, n.definition.ipv6].filter(Boolean).join(", ") },
      { id: "router", label: "Router", hide: "medium", value: (n) => n.definition.gateway ?? "None" },
      { id: "more", label: "", value: () => 0, cell: (n) => menuButton(() => menu(find(n.id) ?? n), `Actions for ${name(n)}`) },
    ],
    empty: () => h("p", {}, "A network between nodes lets machines keep their address and their connections when they move to another node."),
  });

  const links = table({
    label: "Connections with other nodes", id: (x) => `${x.n.id} ${x.m.fingerprint}`, sort: "net",
    columns: [
      { id: "net", label: "Network", hide: "narrow", value: (x) => name(x.n) },
      { id: "node", label: "Node", value: (x) => x.m.name, cell: (x) => [x.m.name, h("small", { class: "only-narrow" }, name(x.n))] },
      { id: "state", label: "Connection", value: (x) => connection(x.n, x.m)[1], cell: (x) => state(...connection(x.n, x.m)) },
      { id: "since", label: "Since", hide: "narrow", value: (x) => x.m.contact?.since ?? 0, cell: (x) => (x.m.contact?.since ? when(x.m.contact.since) : "") },
      { id: "vms", label: "Machines", hide: "medium", value: (x) => x.m.cards.map((c) => `${c.name} ${c.ips.join(" ")}`.trim()).join(", ") },
    ],
    empty: () => h("p", {}, "No other node is in these networks."),
  });

  // ---- Groups and rules ----

  function groupDialog(n, old) {
    const cards = cardsOf(n), all = [...new Set([...cards.map((c) => c.mac), ...(old?.macs ?? [])])];
    const about = (mac) => { const c = cards.find((x) => x.mac === mac); return c ? `${c.name} on ${c.node}` : `${mac} (gone)`; };
    openDialog(old ? `Group ${old.name} of ${name(n)}` : `New group of ${name(n)}`, [
      field("Name", "name", { ...LABEL, value: old?.name ?? "", readonly: Boolean(old) }),
      h("div", { class: "choices" }, all.length ? all.map((mac) => h("label", {}, h("input", { type: "checkbox", name: "mac", value: mac, checked: old?.macs.includes(mac) }), about(mac))) : h("p", { class: "muted" }, "There are no machines on this network")),
    ], "Save", (f) => {
      const next = { name: f.get("name"), macs: f.getAll("mac") }, { groups } = n.definition;
      return change(n, { groups: old ? groups.map((g) => (g.name === old.name ? next : g)) : [...groups, next] });
    });
  }
  function ruleDialog(n, old) {
    const { groups, rules } = n.definition, names = groups.map((g) => [g.name, g.name]);
    openDialog(old ? `Rule ${old.name} of ${name(n)}` : `New rule of ${name(n)}`, [
      select("Who", "from", [...names, ["", "The addresses below"]], old ? old.from.group ?? "" : names[0][0]),
      field("Addresses", "cidr", { required: false, placeholder: "192.0.2.0/24", value: old?.from.cidr ?? "" }),
      select("May reach", "to", names, old?.to ?? names[0][0]),
      field("On", "services", { placeholder: "tcp/5432, udp/5000-5010, icmp", value: old?.services.join(", ") ?? "" }),
    ], "Save", (f) => {
      const from = f.get("from") ? { group: f.get("from") } : { cidr: f.get("cidr").trim() };
      if (from.cidr === "") throw new Error("Write which addresses may reach the group");
      const base = `${from.group ?? "addresses"}-to-${f.get("to")}`.slice(0, 28);
      let id = old?.name ?? base;
      for (let i = 2; !old && [...rules, ...exits(n)].some((r) => r.name === id); i++) id = `${base}-${i}`;
      const next = { name: id, from, to: f.get("to"), services: words(f.get("services").toLowerCase()) };
      return change(n, { rules: old ? rules.map((r) => (r.name === old.name ? next : r)) : [...rules, next] });
    });
  }
  const drop = (n, what, item) => ask(`Delete ${item.name}`, `It is deleted from ${name(n)} on every node.`, "Delete", () => change(n, { [what]: n.definition[what].filter((x) => x.name !== item.name) }));
  const used = (n, g) => n.definition.rules.some((r) => r.to === g.name || r.from.group === g.name) || exits(n).some((r) => r.from === g.name || r.to.group === g.name);
  const leavingDialog = (n, old) => exitDialog({
    title: old ? `Rule ${old.name} of ${name(n)}` : `New rule of ${name(n)} for what leaves`, label: "Save", groups: n.definition.groups, old,
    taken: [...n.definition.rules, ...exits(n)].map((r) => r.name),
    notes: ["Every node of the network needs a version of Oxhive that knows these rules, and it is said if one does not."],
    save: (next) => change(n, { exits: old ? exits(n).map((r) => (r.name === old.name ? next : r)) : [...exits(n), next] }),
  });
  const groupMenu = ({ n, x }) => [
    { label: "Edit…", icon: "edit", why: fixed(n), run: () => groupDialog(n, x) },
    { label: "Delete…", icon: "trash", danger: true, why: fixed(n) || (used(n, x) && "A rule uses it: delete the rule first"), run: () => drop(n, "groups", x) },
  ];
  const ruleMenu = ({ n, x }) => [
    { label: "Edit…", icon: "edit", why: fixed(n), run: () => ruleDialog(n, x) },
    { label: "Delete…", icon: "trash", danger: true, why: fixed(n), run: () => drop(n, "rules", x) },
  ];
  const exitMenu = ({ n, x }) => [
    { label: "Edit…", icon: "edit", why: fixed(n), run: () => leavingDialog(n, x) },
    { label: "Delete…", icon: "trash", danger: true, why: fixed(n), run: () => drop(n, "exits", x) },
  ];
  const of = (what) => V.networks.filter((n) => n.accepted).flatMap((n) => (n.definition[what] ?? []).map((x) => ({ n, x })));
  const more = (what, items) => ({ id: "more", label: "", value: () => 0, cell: (r) => menuButton(() => items(of(what).find((y) => y.n.id === r.n.id && y.x.name === r.x.name) ?? r), `Actions for ${r.x.name}`) });
  const rules = table({
    label: "Rules between nodes", id: (r) => `${r.n.id} ${r.x.name}`, sort: "net", menu: ruleMenu,
    columns: [
      { id: "net", label: "Network", hide: "narrow", value: (r) => name(r.n) },
      { id: "from", label: "Who", value: (r) => source(r.x), cell: (r) => [source(r.x), h("small", { class: "only-narrow" }, name(r.n))] },
      { id: "to", label: "May reach", value: (r) => r.x.to },
      { id: "on", label: "On", value: (r) => r.x.services.join(", ") },
      more("rules", ruleMenu),
    ],
    empty: () => h("p", {}, "Without rules, nobody can start a connection to a machine on these networks."),
  });
  const leaving = table({
    label: "What may leave between nodes", id: (r) => `${r.n.id} ${r.x.name}`, sort: "net", menu: exitMenu,
    columns: [
      { id: "net", label: "Network", hide: "narrow", value: (r) => name(r.n) },
      ...COLUMNS.map((c, i) => ({ ...c, value: (r) => c.value(r.x), cell: i ? undefined : (r) => [c.value(r.x), h("small", { class: "only-narrow" }, name(r.n))] })),
      more("exits", exitMenu),
    ],
    empty: () => h("p", {}, EMPTY),
  });
  const groups = table({
    label: "Groups between nodes", id: (r) => `${r.n.id} ${r.x.name}`, sort: "net", menu: groupMenu,
    columns: [
      { id: "net", label: "Network", value: (r) => name(r.n) },
      { id: "name", label: "Group", value: (r) => r.x.name },
      { id: "vms", label: "Machines", value: (r) => r.x.macs.map((m) => machine(r.n, m)).join(", ") || "None" },
      more("groups", groupMenu),
    ],
    empty: () => h("p", {}, "Rules are written between groups of machines, on any node."),
  });

  // ---- Drawing ----

  const title = (text, ...tools) => h("div", { class: "bar" }, h("h2", {}, text), h("span", { class: "grow" }), tools);
  const details = h("div", {}, title("Connections"), links.el, title("Rules between nodes"), rules.el, title("What may leave between nodes"), leaving.el, title("Groups between nodes"), groups.el);
  el.append(title("Networks between nodes", admin && btn("New network between nodes…", create)), notes, nets.el, details);

  function note(text, action) {
    return h("li", {}, h("div", { class: "line" }, h("span", { class: "grow" }, text), action));
  }
  function draw() {
    const mine = V.networks.filter((n) => n.accepted);
    details.hidden = !mine.length;
    const key = JSON.stringify([V.fault, V.port, V.newer, V.networks.map((n) => [n.revision, n.accepted, n.member, n.problems, n.conflicts, n.from, n.members.map((m) => [m.name, m.contact?.large, m.contact?.connected])])]);
    if (key !== shown) {
      shown = key;
      const narrow = new Set(mine.flatMap((n) => others(n).filter((m) => m.contact?.connected && m.contact.large === false).map((m) => m.name)));
      const deaf = new Set(mine.flatMap((n) => others(n).filter((m) => m.accepted && m.contact?.connected === false).map((m) => m.name)));
      redraw(notes, [
        V.fault && mine.length > 0 && note(`The state of these networks is not known: ${V.fault}`),
        ...V.networks.filter((n) => !n.accepted).map((n) => note(`${n.from} invites this node to the network ${name(n)}, ${n.definition.cidr}.`, admin && [btn("Decline", () => leave(n), "plain"), btn("Accept", () => accept(n))])),
        ...mine.flatMap((n) => n.conflicts.map((c) => note(`${name(n)} was changed here and on ${c.name} without them hearing each other. Each node goes on with its own version.`, admin && btn("Choose one", () => resolve(n, c))))),
        ...mine.filter((n) => !n.member).map((n) => note(`This node was taken out of ${name(n)}. Its machines only reach each other: move them to another network and leave this one.`)),
        ...mine.flatMap((n) => n.problems.map((p) => note(`${name(n)}: ${p}`))),
        V.newer?.length > 0 && note(`${V.newer.join(", ")} has a newer version of Oxhive, and says of a network something that this one does not understand. Everything goes on as it was. Update this node before changing that network.`),
        deaf.size > 0 && note(`${[...deaf].join(", ")} cannot be heard. Machines of this node go on among themselves. Check that UDP port ${V.port ?? ""} is open between the nodes.`),
        narrow.size > 0 && note(`Large packets do not reach ${[...narrow].join(", ")}: the network in between has an MTU smaller than usual, and some connections may hang.`),
      ]);
    }
    nets.set(V.networks);
    links.set(mine.flatMap((n) => others(n).map((m) => ({ n, m }))));
    rules.set(of("rules"));
    leaving.set(of("exits"));
    groups.set(of("groups"));
  }

  return { el, load: () => attempt(load()), stop() { stopped = true; } };
}
