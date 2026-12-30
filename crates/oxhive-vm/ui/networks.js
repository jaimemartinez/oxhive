// Networks of the node, its firewall and the choice of network for a card.

import { WHERE, off, onLinux } from "./steps.js";
import { mayTurn, offEntry, turnOn } from "./off.js";
import { api, attempt, btn, field, h, icon, openDialog, plural, redraw, run, select, state } from "./lib.js";
import { menuButton, table } from "./widgets.js";
import { everywhere, guests, isBox, lessHere } from "./users.js";
import { placeOf } from "./machines.js";
import { sharedNetworks } from "./shared.js";
import { physicalCards } from "./cards.js";
import { conversations } from "./talks.js";
import { COLUMNS, EMPTY, exitDialog } from "./exits.js";
import { captures } from "./captures.js";
import { sharedServices } from "./services.js";
import { history } from "./seen.js";
import { drafts } from "./draft.js";

const words = (text) => text.split(/[\s,]+/).filter(Boolean);

// ---- Cards of a machine ----

/** Networks to choose from. Without the module the rest of the settings can still be changed. */
export async function networkNames(N) {
  const { data } = await api(`${N.base}/networks`).catch(() => ({}));
  return [...(data?.intent.networks ?? []), ...(data?.shared ?? [])].map((n) => n.name);
}

/** Every card repeats the same names, so nothing here may be disabled: `readNamed` counts on the order. */
export function namedFields(card, names) {
  const list = !card.network || names.includes(card.network) ? names : [card.network, ...names];
  const shown = [
    select("Name", "network", list.length ? list.map((n) => [n, names.includes(n) ? n : `${n} (not available)`]) : [["", "None"]], card.network ?? list[0] ?? ""),
  ];
  // It affects the rest of the network, so the server only takes it from those who manage the node.
  const special = [
    field("Fixed addresses", "addresses", { required: false, placeholder: "Any that nobody has fixed", value: (card.addresses ?? []).join(", ") }),
    select("Spoofing protection", "any_address", [["", "On"], ["1", "Off, it is a router"]], card.any_address ? "1" : ""),
    select("Serving DHCP", "dhcp_server", [["", "Blocked"], ["1", "Allowed"]], card.dhcp_server ? "1" : ""),
  ];
  special.forEach((el) => { el.hidden = !everywhere("administrator", "vm-configure"); });
  return h("div", { class: "cards" }, shown, special);
}

export function readNamed(f, i) {
  const at = (name) => f.getAll(name)[i];
  const addresses = words(at("addresses"));
  const bad = addresses.find((a) => !/^\d{1,3}(\.\d{1,3}){3}$/.test(a));
  if (bad) throw new Error(`${bad} is not an IPv4 address`);
  if (!at("network")) throw new Error("Choose a network for the card");
  return { network: at("network"), addresses, any_address: Boolean(at("any_address")), dhcp_server: Boolean(at("dhcp_server")) };
}

/** What is out of the ordinary in a card. */
export const cardLines = (c, six) => (c.mode !== "named" ? [] : [
  ...(six ? [["IPv6 address", [h("span", { class: "num" }, six), h("small", {}, "Given by DHCPv6: a system that does not ask for it that way only has fe80::")]]] : []),
  ...(c.addresses.length ? [["Fixed addresses", c.addresses.join(", ")]] : []),
  ...(c.any_address ? [["Spoofing protection", "Off"]] : []),
  ...(c.dhcp_server ? [["Serving DHCP", "Allowed"]] : []),
]);

// ---- Page ----

const NAME = { maxlength: 11, pattern: "[a-z][a-z0-9\\-]*", title: "Lowercase letters, digits or hyphen, starting with a letter", autocomplete: "off" };
const LABEL = { maxlength: 32, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letters, digits, dot, hyphen or underscore", autocomplete: "off" };
const copy = (x) => JSON.parse(JSON.stringify(x));
const source = (r) => r.from.group ?? r.from.cidr ?? r.from.cidr6;

/** Shows only the fields of the chosen kind; the others are disabled so that they do not block the form. */
function choose(control, groups) {
  const choice = control.querySelector("select");
  const sync = () => {
    for (const [kind, list] of Object.entries(groups)) for (const el of list) {
      el.hidden = kind !== choice.value;
      el.querySelectorAll("input, select, textarea").forEach((x) => { x.disabled = el.hidden; });
    }
  };
  choice.addEventListener("change", sync);
  sync();
}

const toNumber = (ip) => ip.split(".").reduce((n, x) => n * 256 + Number(x), 0);
/** An address for the node to let the devices of people in, near the end, where nobody chooses any. */
function doorFor(cidr, taken) {
  const [base, len] = cidr.split("/"), first = toNumber(base), size = 2 ** (32 - Number(len));
  for (let n = first + size - 4; n > first; n--) {
    const ip = [24, 16, 8, 0].map((b) => Math.floor(n / 2 ** b) % 256).join(".");
    if (!taken.includes(ip)) return ip;
  }
  throw new Error("The network has no free address for remote access");
}

/**
 * The form of a network of a node. `N` has what that node said of its networks, `given` what is already known of a new one, and `done` gets a title and
 * what has to be changed in the networks that are wanted.
 */
export function networkForm(N, old, { given = {}, done }) {
  const k = old?.kind ?? {}, vlan = k.vlan, tunnel = k.vxlan;
  const mine = vlan?.interfaces[N.node];
  const about = (i) => [i.needed && "used by the node", !i.whole && i.tagged && "only with a VLAN", !i.carrier && "no link"].filter(Boolean).join(", ");
  const usable = N.interfaces.filter((i) => i.tagged || i.whole || i.name === mine).map((i) => [i.name, i.group ? `Group ${i.group}` : about(i) ? `${i.name} (${about(i)})` : i.name]);
  if (mine && !usable.some(([n]) => n === mine)) usable.unshift([mine, `${mine} (missing)`]);
  const me = N.intent.nodes.find((n) => n.name === N.node);
  const others = N.intent.nodes.filter((n) => n.name !== N.node && tunnel?.nodes.includes(n.name));
  const kind = select("Reaches", "kind", [["local", "Only this node"], ["vlan", "A physical network"], ["vxlan", "Other nodes, by a tunnel"]], vlan ? "vlan" : tunnel ? "vxlan" : given.kind ?? "local");
  const groups = {
    local: [
      select("Its machines get their address", "dhcp", [["", "By themselves, or from one of them"], ["1", "From this node"], ["names", "From this node, and also names"]], old?.dhcp ? (old.dhcp.names ? "names" : "1") : ""),
      field("DNS servers", "servers", { required: false, placeholder: "Optional: 192.0.2.53", value: (old?.dhcp?.dns ?? []).join(", ") }),
      h("p", { class: "muted" }, `With names, a machine called web is web.${old?.name ?? "lan"}.internal for the others${old ? "" : ", if the network is called lan"}, and it is this node that asks those servers for the rest. To choose the address of a machine, write it in its card.`),
    ],
    vlan: [
      select("Interface", "interface", usable, mine ?? (usable.some(([n]) => n === given.over) ? given.over : usable[0]?.[0] ?? "")),
      field("VLAN", "vlan", { type: "number", min: 1, max: 4094, required: false, value: vlan?.vlan ?? "" }, undefined, "Leave it empty for the whole interface."),
    ],
    vxlan: [
      field("Tunnel number", "vni", { type: "number", min: 1, max: 16777215, value: tunnel?.vni ?? "" }, "the same on every node"),
      select("Address of this node", "ip", [...new Set([...(me && me.ip !== "0.0.0.0" ? [me.ip] : []), ...N.addresses])].map((a) => [a, a]), me && me.ip !== "0.0.0.0" ? me.ip : N.addresses[0] ?? ""),
      h("label", {}, h("span", {}, "Other nodes"), h("span", { class: "control" }, h("textarea", { name: "others", rows: 3, required: true, placeholder: "node-b 192.0.2.12", value: others.map((n) => `${n.name} ${n.ip}`).join("\n") }))),
      h("p", { class: "muted" }, "Create the same network on each of them. Tunnels are not encrypted: use them on a network you trust."),
    ],
  };
  // Only a network of one node can have it.
  const door = select("Devices of people", "door", [["", "Do not reach it"], ["1", "Reach it by remote access"]], old?.door ? "1" : "");
  choose(kind, groups);
  const only = () => { door.hidden = kind.querySelector("select").value === "vxlan"; };
  kind.querySelector("select").addEventListener("change", only);
  only();
  openDialog(old ? `Network ${old.name}` : "New network", [
    field("Name", "name", { ...NAME, value: old?.name ?? given.name ?? "", readonly: Boolean(old) }), kind, groups.local, groups.vlan, groups.vxlan,
    field("Addresses", "cidrs", { placeholder: "10.10.0.0/24", value: old?.cidrs.join(", ") ?? "" }),
    field("Router", "gateway", { required: false, placeholder: "Optional: no machine may take its address", value: old?.gateway ?? "" }),
    field("IPv6", "six", { required: false, placeholder: "Optional: 2001:db8:1::/64", value: old?.ipv6?.cidr ?? "" }),
    field("IPv6 router", "router6", { required: false, placeholder: "Optional: fe80::1", value: old?.ipv6?.router ?? "" }),
    door,
  ], "Continue", async (f) => {
    const next = { ...(old ?? { mtu: null }), name: f.get("name"), cidrs: words(f.get("cidrs")) };
    delete next.gateway;
    if (f.get("gateway").trim()) next.gateway = f.get("gateway").trim();
    delete next.door;
    if (f.get("door") && f.get("kind") !== "vxlan") {
      next.door = old?.door && old.cidrs[0] === next.cidrs[0] ? old.door : doorFor(next.cidrs[0] ?? "", [next.gateway, ...N.ports.filter((p) => p.network === next.name).flatMap((p) => p.ips)]);
    }
    delete next.ipv6;
    const [six, router6] = ["six", "router6"].map((k) => f.get(k).trim());
    if (router6 && !six) throw new Error("Write also the IPv6 block of the network");
    if (six) next.ipv6 = { cidr: six, ...(router6 && { router: router6 }) };
    delete next.dhcp;
    const dns = words(f.get("servers") ?? "");
    if (f.get("dhcp")) next.dhcp = { ...(f.get("dhcp") === "names" && { names: true }), ...(dns.length && { dns }) };
    else if (dns.length) throw new Error("Those DNS servers are only of use if this node gives the addresses");
    const nodes = f.get("kind") !== "vxlan" ? [] : f.get("others").split("\n").map(words).filter((x) => x.length).map((x) => {
      if (x.length !== 2) throw new Error("Write one node per line: its name and its address");
      return { name: x[0], ip: x[1] };
    });
    next.kind = {
      local: () => ({ local: { node: N.node } }),
      vlan: () => {
        if (!f.get("interface")) throw new Error("This node has no interface that networks may use");
        return { vlan: { vlan: f.get("vlan") ? Number(f.get("vlan")) : null, interfaces: { ...vlan?.interfaces, [N.node]: f.get("interface") } } };
      },
      vxlan: () => ({ vxlan: { vni: Number(f.get("vni")), nodes: [N.node, ...nodes.map((n) => n.name)] } }),
    }[f.get("kind")]();
    await done(old ? `Change ${old.name}` : `Create ${next.name}`, (i) => {
      i.networks = old ? i.networks.map((n) => (n.name === old.name ? next : n)) : [...i.networks, next];
      const self = i.nodes.find((n) => n.name === N.node);
      if (nodes.length) self.ip = f.get("ip");
      for (const n of nodes) {
        const known = i.nodes.find((x) => x.name === n.name);
        known ? known.ip = n.ip : i.nodes.push({ ...n, mtu: self.mtu });
      }
      const used = new Set(i.networks.flatMap((n) => n.kind.vxlan?.nodes ?? Object.keys(n.kind.vlan?.interfaces ?? {})));
      i.nodes = i.nodes.filter((n) => n.name === N.node || used.has(n.name));
    });
  }, { wide: true });
}

/** Also while this page is not open: another firewall can appear at any time. */
export async function loadCrossing(N) {
  const v = await api(`${N.base}/networks`).catch(() => null);
  N.crossing = v?.state === "ok" ? v.data.crossing ?? null : null;
}

export const crossingSign = (N) => (N.crossing ? { level: "warn", title: "Another firewall is in the way of what Oxhive connects", detail: `${N.crossing.text}.`, act: { label: "See how to let it through", href: `${N.link}/networks` } } : []);

/** What it stops, and what to type in the node: it is not ours to change. */
const crossingNote = (c) => h("li", {}, h("b", {}, `${c.text}.`),
  c.lines.length ? [h("p", {}, `To let it through. ${WHERE}`), h("pre", { class: "code" }, c.lines.join("\n")),
    c.lines.some((l) => l.includes("DOCKER-USER")) && h("p", {}, "They are lost when the node starts again. The README of oxhive-net says how to keep them.")] : h("p", {}, "Its rules are of whoever put them there: ask them to let through what is ours."),
  h("p", {}, "To see what it does: ", h("code", {}, c.look)));

/** On the page of a machine or of a container that was restored or came from another node: that it had groups, or that nobody knows it. */
export function groupsNote(g, link) {
  if (!g.was_in && !g.groups_unknown) return null;
  const mine = everywhere("administrator", "networks-manage"), to = (text, other) => (mine ? h("a", { href: `${link}/networks` }, text) : other);
  return g.groups_unknown
    ? h("li", {}, "It was restored, and its backup does not say in which groups of the firewall it was. If some rules protected it, they do not count for it now. ", to("Look at it in Networks", "Ask whoever manages the networks."))
    : h("li", {}, "It is not in the groups of the firewall where it was before: their rules do not count for it. ", to("Put it back in Networks", "Whoever manages the networks can put it back."));
}

export function networksPage(S) {
  const admin = everywhere("administrator", "networks-manage"), lacks = lessHere("administrator", "networks-manage");
  const out = h("div"), pending = h("ul", { class: "notes" }), notes = h("ul", { class: "notes" });
  const between = sharedNetworks(S);
  let N = null, shown = "", looked = "", keepable = "", noteKey = "", pendingKey = "", last = 0, keeping = null, stopped = false;

  /** Containers have cards, groups and rules like the machines. */
  const guest = (id) => guests(S).find((v) => `vm-${v.id}` === id);
  const kind = (id) => (isBox(Number(id.slice(3))) ? ["box", "Container"] : ["vm", "Machine"]);
  const vmName = (id) => guest(id)?.settings.name ?? `${kind(id)[1]} ${id.slice(3)}`;
  /** The module only knows them by number. */
  const named = (text) => text.replace(/\bvm-\d+\b/g, vmName);
  const link = (id) => (!guest(id) ? vmName(id) : h("a", { href: placeOf(Number(id.slice(3)), S) }, vmName(id)));
  const links = (ids) => ids.flatMap((id, i) => [i ? ", " : null, link(id)]);

  // ---- Changes: always seen before they are made ----

  async function load() {
    last = Date.now();
    between.load();
    const v = await api(`${S.base}/networks`);
    if (stopped) return;
    N = v.state === "ok" ? v.data : null;
    S.crossing = N?.crossing ?? null;
    draw(v);
  }

  /** `mutate` gets a copy of the intent; then the consequences are shown, and only then it is applied. */
  async function propose(title, mutate, danger = false) {
    const intent = copy(N.intent), { revision } = N;
    mutate(intent);
    const p = await api(`${S.base}/networks/preview`, { method: "POST", body: { revision, intent } });
    const list = (items) => h("ul", { class: "steps" }, items.map((x) => h("li", {}, named(x))));
    openDialog(title, [
      p.steps.length ? [h("p", {}, "This will be done on the node:"), list(p.steps)] : h("p", {}, "Nothing has to change on the node."),
      p.warnings.length > 0 && [h("p", {}, "Keep in mind:"), list(p.warnings)],
      p.risks.length > 0 && [h("p", {}, h("b", { class: "error" }, "You could lose access to the node:")), list(p.risks),
        h("label", { class: "check" }, h("input", { type: "checkbox", name: "accept", required: true }), "I understand and want to go on")],
      p.confirm && h("p", { class: "muted" }, "If the node cannot be reached afterwards, the change undoes itself within a minute."),
    ], "Apply", async () => {
      await run(`${S.base}/networks`, { method: "PUT", body: { revision, intent, accept_risk: p.risks.length > 0 } });
      await load();
      // Reaching this point from outside already proves it; with a risk, a person has to look.
      const id = N?.pending?.id;
      if (id && !p.risks.length) attempt(keep(id, 3000));
    }, { danger, wide: true });
  }

  async function keep(id, wait = 0) {
    keeping = id;
    if (N) drawNotes();
    try {
      if (wait) {
        await new Promise((r) => setTimeout(r, wait));
        const v = await api(`${S.base}/networks`);
        // Somebody may have decided in the meantime.
        if (v.data?.pending?.id !== id) return;
      }
      await run(`${S.base}/networks/confirm`, { method: "POST", body: { id } });
    } finally {
      keeping = null;
      await load().catch(() => {});
    }
  }
  const undo = () => run(`${S.base}/networks/revert`, { method: "POST" }).finally(load);

  // ---- Networks ----

  const kindName = (n) => {
    const k = n.kind;
    if (k.local) return "This node only";
    if (k.vxlan) return `Between ${plural(k.vxlan.nodes.length, "node")}, VXLAN ${k.vxlan.vni}`;
    const i = k.vlan.interfaces[N.node];
    return `${k.vlan.vlan === null ? "Untagged" : `VLAN ${k.vlan.vlan}`}${i ? ` on ${i.startsWith("oxn-") ? `the group ${i.slice(4)}` : i}` : ""}`;
  };
  const usersOfAny = (id) => N.ports.some((p) => p.vm === `vm-${id}`);
  const usersOf = (name) => [...new Set(N.ports.filter((p) => p.network === name).map((p) => p.vm))];
  const health = (n) => N.networks.find((x) => x.name === n.name) ?? { here: false, problems: [] };
  const healthOf = (n) => { const x = health(n); return !x.here ? ["stopped", "Not on this node"] : x.problems.length ? ["failed", "Needs attention"] : ["running", "Working"]; };

  const networkDialog = (old) => networkForm(N, old, { done: propose });

  const removeNetwork = (n) => attempt(propose(`Delete ${n.name}`, (i) => { i.networks = i.networks.filter((x) => x.name !== n.name); }, true));
  const addresses = (n) => openDialog(`Addresses of ${n.name}`, [
    h("ul", { class: "steps" }, N.ports.filter((p) => p.network === n.name).map((p) => h("li", {}, `${vmName(p.vm)}: ${p.ips.join(", ") || "any"}${p.name ? `, ${p.name}` : ""}`))),
    n.dhcp && h("p", { class: "muted" }, "Each machine keeps its address while it exists, also when it is off."),
  ], "Close", () => {}, { only: true });
  const connected = (n) => {
    const names = usersOf(n.name).map(vmName), more = names.length - 3;
    return names.length > 0 && `Connected to it: ${names.slice(0, 3).join(", ")}${more > 0 ? ` and ${more} more` : ""}`;
  };
  const networkMenu = (n) => [
    { label: "Addresses…", icon: "network", why: !usersOf(n.name).length && "Nothing is connected to it", run: () => addresses(n) },
    { label: "Edit…", icon: "edit", why: lacks, run: () => networkDialog(n) },
    { label: "Delete…", icon: "trash", danger: true, why: lacks ?? connected(n), run: () => removeNetwork(n) },
  ];
  const nets = table({
    label: "Networks", id: (n) => n.name, sort: "name", menu: networkMenu,
    columns: [
      { id: "name", label: "Name", value: (n) => n.name, sig: (n) => `${n.name} ${kindName(n)}`, cell: (n) => [n.name, h("small", { class: "only-narrow" }, kindName(n))] },
      { id: "state", label: "State", value: (n) => healthOf(n)[1], cell: (n) => state(...healthOf(n)) },
      { id: "kind", label: "Reaches", hide: "narrow", value: kindName },
      { id: "cidrs", label: "Addresses", hide: "narrow", value: (n) => [...n.cidrs, ...(n.ipv6 ? [n.ipv6.cidr] : [])].join(", "), sig: (n) => JSON.stringify([n.cidrs, n.ipv6, n.door]), cell: (n) => [[...n.cidrs, ...(n.ipv6 ? [n.ipv6.cidr] : [])].join(", "), n.door && h("small", {}, "Open to remote access")] },
      { id: "vms", label: "Connected", hide: "medium", value: (n) => usersOf(n.name).map(vmName).join(", "), cell: (n) => links(usersOf(n.name)) },
      { id: "more", label: "", value: () => 0, cell: (n) => menuButton(() => networkMenu(N.intent.networks.find((x) => x.name === n.name) ?? n), `Actions for ${n.name}`) },
    ],
    empty: () => [h("p", {}, "No networks yet. Machines can use NAT meanwhile."), admin && btn("New network…", () => networkDialog())],
  });

  // ---- Firewall ----

  function groupDialog(old) {
    const ids = [...new Set([...guests(S).filter((v) => !v.template).map((v) => `vm-${v.id}`), ...(old?.vms ?? [])])];
    // One that is gone, or that whoever looks may not see, stays in the group until somebody takes it out.
    const called = (id) => `${vmName(id)}${guest(id) ? "" : ", not seen here"}`;
    openDialog(old ? `Group ${old.name}` : "New group", [
      field("Name", "name", { ...LABEL, value: old?.name ?? "", readonly: Boolean(old) }),
      h("div", { class: "choices" }, ids.length ? ids.map((id) => h("label", {}, h("input", { type: "checkbox", name: "vm", value: id, checked: old?.vms.includes(id) }), h("span", { class: "of", title: kind(id)[1] }, icon(kind(id)[0]), h("span", { class: "sr" }, `${kind(id)[1]} `), called(id)))) : h("p", { class: "muted" }, "There are no machines or containers")),
    ], "Continue", (f) => propose(old ? `Change group ${old.name}` : `Create group ${f.get("name")}`, (i) => {
      const next = { name: f.get("name"), vms: f.getAll("vm") };
      i.groups = old ? i.groups.map((g) => (g.name === old.name ? next : g)) : [...i.groups, next];
    }));
  }
  const exits = () => N.intent.exits ?? [];
  const inUse = (g) => (N.intent.rules.some((r) => r.to === g.name || r.from.group === g.name) || exits().some((r) => r.from === g.name || r.to.group === g.name) ? "rule" : N.intent.networks.some((n) => n.fronts?.some((f) => f.to === g.name || f.from === g.name)) && "service");
  const groupMenu = (g) => [
    { label: "Edit…", icon: "edit", why: lacks, run: () => groupDialog(g) },
    { label: "Delete…", icon: "trash", danger: true, why: lacks ?? (inUse(g) && `A ${inUse(g)} uses it: delete the ${inUse(g)} first`), run: () => attempt(propose(`Delete group ${g.name}`, (i) => { i.groups = i.groups.filter((x) => x.name !== g.name); }, true)) },
  ];
  const groupList = table({
    label: "Groups", id: (g) => g.name, sort: "name", menu: groupMenu,
    columns: [
      { id: "name", label: "Group", value: (g) => g.name },
      { id: "vms", label: "Members", value: (g) => g.vms.map(vmName).join(", "), cell: (g) => (g.vms.length ? links(g.vms) : h("span", { class: "muted" }, "None")) },
      { id: "more", label: "", value: () => 0, cell: (g) => menuButton(() => groupMenu(N.intent.groups.find((x) => x.name === g.name) ?? g), `Actions for ${g.name}`) },
    ],
    empty: () => h("p", {}, "Rules are written between groups of machines and containers, such as web and db."),
  });

  /** What was stopped, as a rule that is still to be read. */
  function allow(l) {
    const small = (vm) => N.intent.groups.filter((g) => g.vms.includes(vm)).sort((a, b) => a.vms.length - b.vms.length)[0];
    const to = small(l.to_vm), alone = l.from_vm && small(l.from_vm)?.vms.length === 1 && small(l.from_vm);
    if (!to) return openDialog("Allow it", h("p", {}, `${vmName(l.to_vm)} is in no group. Rules are written between groups: put it in one first.`), "Close", () => {}, { only: true });
    ruleDialog(null, { from: alone ? { group: alone.name } : { cidr: l.from.ip }, to: to.name, services: [l.service] });
  }
  function ruleDialog(old, seed = old) {
    const names = N.intent.groups.map((g) => [g.name, g.name]);
    const from = select("Who", "from", [...names, ["", "Some addresses"]], seed?.from.group ?? (seed || !names.length ? "" : names[0][0]));
    const cidr = field("Addresses", "cidr", { placeholder: "192.0.2.0/24", value: seed?.from.cidr ?? seed?.from.cidr6 ?? "" });
    choose(from, { "": [cidr] });
    openDialog(old ? `Rule ${old.name}` : "New rule", [
      from, cidr, select("May reach", "to", names, seed?.to ?? names[0][0]),
      field("On", "services", { placeholder: "tcp/5432, udp/5000-5010, icmp", value: seed?.services.join(", ") ?? "" }),
      field("Name", "name", { ...LABEL, required: false, placeholder: "Optional", value: old?.name ?? "" }),
    ], "Continue", (f) => {
      const services = words(f.get("services").toLowerCase());
      const who = f.get("from") ? { group: f.get("from") } : { [f.get("cidr").includes(":") ? "cidr6" : "cidr"]: f.get("cidr").trim() };
      const taken = new Set([...N.intent.rules.filter((r) => r.name !== old?.name), ...exits()].map((r) => r.name));
      let name = f.get("name");
      if (!name) {
        const base = `${who.group ?? "addresses"}-to-${f.get("to")}`.slice(0, 28);
        name = base;
        for (let n = 2; taken.has(name); n++) name = `${base}-${n}`;
      }
      const next = { name, from: who, to: f.get("to"), services };
      return propose(`${source(next)} may reach ${next.to} on ${services.join(", ")}`, (i) => {
        i.rules = old ? i.rules.map((r) => (r.name === old.name ? next : r)) : [...i.rules, next];
      });
    });
  }
  const narrowing = everywhere("administrator", "traffic-history") && drafts(S, { rules: () => N.intent.rules, exits, groups: () => N.intent.groups, source, propose, named });
  const ruleMenu = (r) => [
    { label: "Edit…", icon: "edit", why: lacks, run: () => ruleDialog(r) },
    ...(narrowing && admin ? [{ label: "Narrow it…", icon: "edit", why: lacks, run: () => attempt(narrowing.narrow(r)) }] : []),
    { label: "Delete…", icon: "trash", danger: true, why: lacks, run: () => attempt(propose(`Delete rule ${r.name}`, (i) => { i.rules = i.rules.filter((x) => x.name !== r.name); }, true)) },
  ];
  const ruleList = table({
    label: "Rules", id: (r) => r.name, sort: "name", menu: ruleMenu,
    columns: [
      { id: "from", label: "Who", value: source },
      { id: "to", label: "May reach", value: (r) => r.to },
      { id: "services", label: "On", value: (r) => r.services.join(", ") },
      { id: "name", label: "Rule", hide: "narrow", value: (r) => r.name },
      { id: "more", label: "", value: () => 0, cell: (r) => menuButton(() => ruleMenu(N.intent.rules.find((x) => x.name === r.name) ?? r), `Actions for ${r.name}`) },
    ],
    empty: () => h("p", {}, "Without rules, nobody can start a connection to a machine on these networks. The machines can still go out."),
  });

  const leavingDialog = (old) => exitDialog({
    title: old ? `Rule ${old.name}` : "New rule for what leaves", label: "Continue", groups: N.intent.groups, old,
    taken: [...N.intent.rules, ...exits()].map((r) => r.name),
    save: (next, title) => propose(title, (i) => { i.exits = old ? i.exits.map((r) => (r.name === old.name ? next : r)) : [...(i.exits ?? []), next]; }),
  });
  const exitMenu = (r) => [
    { label: "Edit…", icon: "edit", why: lacks, run: () => leavingDialog(r) },
    // An empty list, and not without one: the node would think that whoever sends it does not know of them.
    { label: "Delete…", icon: "trash", danger: true, why: lacks, run: () => attempt(propose(`Delete rule ${r.name}`, (i) => { i.exits = i.exits.filter((x) => x.name !== r.name); }, true)) },
  ];
  const exitList = table({
    label: "Rules for what leaves", id: (r) => r.name, sort: "from", menu: exitMenu,
    columns: [...COLUMNS,
      { id: "name", label: "Rule", hide: "narrow", value: (r) => r.name },
      { id: "more", label: "", value: () => 0, cell: (r) => menuButton(() => exitMenu(exits().find((x) => x.name === r.name) ?? r), `Actions for ${r.name}`) },
    ],
    empty: () => h("p", {}, EMPTY),
  });

  // ---- Why does this not arrive? ----

  const STEP = { passes: ["running", "Passes"], unknown: ["warn", "Not known"], stops: ["failed", "Stops here"] };
  const PART = { card: "Card", network: "Network", address: "Address", leaving: "Leaving", nodes: "Between nodes", arriving: "Arriving", limit: "Limit" };
  const place = (s) => {
    const rule = s.rule && N?.intent?.rules.find((r) => r.name === s.rule);
    if (rule) return btn(`Rule ${rule.name}`, () => ruleDialog(rule), "plain");
    const exit = s.rule && N?.intent && exits().find((r) => r.name === s.rule);
    if (exit) return btn(`Rule ${exit.name}`, () => leavingDialog(exit), "plain");
    if (s.what === "arriving" && s.state === "stops" && admin && N?.intent) return btn("New rule…", () => (N.intent.groups.length ? ruleDialog() : groupDialog()), "plain");
    return s.vm && h("a", { href: placeOf(Number(s.vm.slice(3)), S) }, `Open ${vmName(s.vm)}`);
  };
  const oneWay = (w, many) => [many && h("h3", {}, w.network ? `By ${w.network}` : "By its other card"),
    h("ol", { class: "way" }, w.steps.map((s) => h("li", {}, h("b", {}, PART[s.what] ?? s.what), h("span", {}, named(s.detail)), state(...STEP[s.state]), h("span", { class: "to" }, place(s)))))];
  // What the rules say is one thing, and what one packet does, another.
  const trying = (body) => {
    const said = h("div", { role: "status" });
    const go = btn("Follow a real packet", async () => {
      go.disabled = true;
      said.replaceChildren(h("p", {}, "Try the connection now, and again if it fails: it is looked at for 20 seconds. Nothing is sent for you."));
      try {
        const t = await api(`${S.base}/networks/try`, { method: "POST", body });
        said.replaceChildren(h("p", { class: "outcome" }, state(STEP[t.state][0], { passes: "Answered", unknown: "Not known", stops: "It stops" }[t.state]), h("span", {}, named(t.detail))));
      } catch (e) { said.replaceChildren(h("p", { class: "error" }, named(e.message))); }
      go.disabled = false;
    });
    return h("div", { class: "trying" }, go, h("p", { class: "muted" }, "If a lot goes by those cards, it goes slower for those 20 seconds: up to 30 % in a busy test machine, and not measured on a real one."), said);
  };
  const answer = h("div", { class: "answer", "aria-live": "polite" });
  const ends = h("datalist", { id: "ends" });
  const input = (name, label, placeholder, list) => h("input", { name, required: true, "aria-label": label, placeholder, list, autocomplete: "off" });
  const question = h("form", { class: "question", onsubmit: async (e) => {
    e.preventDefault();
    const f = new FormData(question);
    const end = (text) => {
      const found = guests(S).filter((v) => v.settings.name === text.trim() || String(v.id) === text.trim());
      return found.length === 1 ? `vm-${found[0].id}` : text.trim();
    };
    const body = { from: end(f.get("from")), to: end(f.get("to")), service: f.get("service").trim().toLowerCase() };
    try {
      const a = await api(`${S.base}/networks/follow`, { method: "POST", body });
      // The way that goes furthest is the one that counts; the others, if somebody wants to see them.
      const [first, ...rest] = a.ways;
      answer.replaceChildren(...[h("p", { class: "outcome" }, state(STEP[a.state][0], { passes: "Not stopped by Oxhive", unknown: "Not known", stops: "It does not arrive" }[a.state]), a.state !== "stops" && h("span", {}, `${a.summary}.`)),
        a.changing && h("p", { class: "muted" }, "The last change is not kept yet. This is with it, and may be another once it is kept or undone."),
        first && oneWay(first, rest.length > 0), rest.length > 0 && h("details", {}, h("summary", {}, plural(rest.length, "other way")), rest.map((w) => oneWay(w, true))),
        admin && first?.look && trying(body)].flat(3).filter(Boolean));
    } catch (err) { answer.replaceChildren(h("p", { class: "error" }, named(err.message))); }
  } }, h("span", {}, "From"), input("from", "From", "machine or address", "ends"), h("span", {}, "to"), input("to", "To", "machine or address", "ends"),
  h("span", {}, "on"), input("service", "Service", "tcp/443"), h("button", { class: "btn" }, "Check"), ends);

  // ---- Drawing ----

  const add = (label, action) => { const b = btn(label, action); b.hidden = !admin; return b; };
  const newNetwork = btn([icon("plus"), "New network…"], () => networkDialog(), "primary");
  // It needs what the node says of its cards.
  newNetwork.hidden = true;
  const turns = mayTurn(S), more = h("span", { hidden: true }, turns && menuButton(() => [offEntry(S, "networks", load)], "More of networks"));
  const on = () => turnOn(S, "networks", async () => { await load(); if (N) networkDialog(); });
  const newRule = add("New rule…", () => (N.intent.groups.length ? ruleDialog() : groupDialog()));
  const physical = physicalCards({ now: () => N, propose, admin });
  const talks = conversations(S), taken = everywhere("administrator", "traffic-capture") && captures(S);
  const services = sharedServices({ S, now: () => N, propose, lacks, vmName });
  const kept = everywhere("administrator", "traffic-history") && history(S, () => N.networks.map((n) => n.name), admin && allow);
  const section = (title, ...tools) => h("div", { class: "bar" }, h("h2", {}, title), h("span", { class: "grow" }), tools);
  const content = [pending, notes, nets.el,
    section("Who may reach whom", admin && narrowing && btn("Go back…", () => attempt(narrowing.back())), newRule), ruleList.el,
    section("What may leave", add("New rule…", () => (N.intent.groups.length ? leavingDialog() : groupDialog()))), exitList.el,
    section("Groups", add("New group…", () => groupDialog())), groupList.el,
    section("Services of several machines", services.tool), services.el,
    section("Why does this not arrive?"), question, answer,
    section("Conversations", talks.tool), talks.el,
    ...(kept ? [section("What was seen"), kept.el] : []),
    ...(taken ? [section("Captures", taken.tool), taken.el] : []),
    section("Physical cards", physical.tool), physical.el, between.el];
  // Without the service, what is still true: how each one reaches the outside.
  const macOf = (c) => (isBox(c.v.id) ? c.n.mac : c.v.macs[c.i]) ?? "";
  const cards = table({
    label: "Network cards", id: (c) => c.key, sort: "name",
    columns: [
      { id: "name", label: "Name", value: (c) => c.v.settings.name, cell: (c) => h("a", { href: placeOf(c.v.id, S) }, c.v.settings.name) },
      { id: "kind", label: "Connected by", value: (c) => ({ user: "NAT", nat: "NAT", bridge: `Bridge ${c.n.bridge}`, named: `Network ${c.n.network}` })[c.n.mode] ?? c.n.mode },
      { id: "ports", label: "Published ports", hide: "narrow", value: (c) => (c.n.forwards ?? c.n.ports ?? []).map((f) => `${f.host} to ${f.guest}`).join(", ") },
      { id: "mac", label: "Address of the card", hide: "medium", value: (c) => macOf(c), cell: (c) => h("span", { class: "num" }, macOf(c)) },
      { id: "ip", label: "Addresses", hide: "narrow", value: (c) => (isBox(c.v.id) ? [c.n.mode === "nat" ? c.v.address : c.v.held?.find((x) => x.network === c.n.network)?.address].filter(Boolean) : (c.v.agent?.addresses ?? []).filter((a) => a.card === c.i).map((a) => a.ip)).join(", ") },
    ],
    empty: () => h("p", {}, "Nothing has a network card yet"),
  });
  const allCards = () => guests(S).flatMap((v) => v.settings.networks.map((n, i) => ({ key: `${v.id}-${i}`, v, n, i })));

  // ---- What came from another node or was restored, without some of its groups ----

  const forget = (id) => api(`${S.base}/networks/groups/${id}/forget`, { method: "POST" }).then(load);
  function drawLeft() {
    return (N.left_groups ?? []).map((l) => {
      const v = guests(S).find((x) => x.id === l.vm), into = l.groups.filter((n) => N.intent.groups.some((g) => g.name === n)), gone = l.groups.filter((n) => !into.includes(n));
      if (!v) return null;
      const back = () => propose(`Put ${v.settings.name} in ${into.join(", ")}`, (i) => {
        i.groups = i.groups.map((g) => (into.includes(g.name) ? { ...g, vms: [...new Set([...g.vms, `vm-${l.vm}`])] } : g));
      });
      if (l.unknown) return h("li", {}, h("div", { class: "line" }, h("span", { class: "grow" }, h("a", { href: placeOf(v.id, S) }, v.settings.name),
        ` was restored, and ${l.why}. It is in none now. If it was in some, add it to them: until then nothing that their rules say counts for it.`),
      btn("It was in none", () => attempt(forget(l.vm)))));
      return h("li", {}, h("div", { class: "line" }, h("span", { class: "grow" }, h("a", { href: placeOf(v.id, S) }, v.settings.name),
        l.why ? ` was restored, and is not in the ${l.groups.length === 1 ? "group" : "groups"} where it was: ${l.why}. ` : ` came from ${l.from}, and is not in the groups where it was. `,
        into.length > 0 && `Nothing that the rules allow to ${into.join(", ")} counts for it. `,
        gone.length > 0 && `This node has no ${gone.length === 1 ? "group" : "groups"} ${gone.join(", ")}: if its rules are needed here, make ${gone.length === 1 ? "it" : "them"} with ${v.settings.name}.`),
      btn("Leave it out", () => attempt(forget(l.vm))), into.length > 0 && btn("Put it back…", () => attempt(back()), "primary")));
    }).filter(Boolean);
  }

  function drawNotes() {
    const wrong = [...N.networks.flatMap((n) => (n.here ? n.problems.map((p) => `${n.name}: ${p}`) : [])), ...N.problems];
    // Of any machine, also one that waits for its next start.
    const open = admin ? S.vms.flatMap((v) => [...new Set([v.settings, v.next].flatMap((s) => s?.networks ?? []).filter((c) => c.any_address || c.dhcp_server).map((c) => `${c.network}: ${[c.any_address && "spoofing protection off", c.dhcp_server && "may serve DHCP"].filter(Boolean).join(", ")}`))].map((what) => ({ v, what }))) : [];
    const key = JSON.stringify([wrong, N.warnings, N.crossing, N.left_groups, guests(S).map((v) => v.settings.name), open.map((o) => o.what)]);
    if (key !== noteKey) {
      noteKey = key;
      redraw(notes, [...(wrong.length ? [h("li", {}, h("div", { class: "line" }, h("b", { class: "grow" }, "The node is not as it was decided"),
        admin && btn("Repair", () => attempt(propose("Repair the networks", () => {})), "plain")), h("ul", { class: "steps names" }, wrong.map((p) => h("li", {}, named(p)))))] : []),
      ...(N.crossing ? [crossingNote(N.crossing)] : []),
      ...N.warnings.map((w) => h("li", {}, named(w))),
      ...(admin ? drawLeft() : []),
      ...(open.length ? [h("li", { class: "plain" }, h("b", {}, "Cards that can affect the other machines of their network"),
        h("p", {}, "It is what a router or a DHCP server needs. If one of these is neither, turn it off in its settings."),
        h("ul", { class: "steps names" }, open.map((o) => h("li", {}, h("a", { href: o.v.href }, o.v.settings.name), ` on ${o.what}`))))] : [])]);
    }
    const p = N.pending, at = JSON.stringify([p, keeping]);
    if (at === pendingKey) return;
    pendingKey = at;
    redraw(pending, !p ? [] : [h("li", { "data-key": p.id }, h("div", { class: "line" },
      h("span", { class: "grow" }, keeping === p.id ? "Checking that the node can still be reached…" : p.seconds ? `The last change undoes itself in ${plural(p.seconds, "second")} unless you keep it.` : "Nobody kept the last change in time, and it is being undone."),
      admin && keeping !== p.id && p.seconds > 0 && [btn("Undo now", () => attempt(undo())), btn("Keep", () => attempt(keep(p.id)), "primary")]))]);
  }

  function draw(v) {
    const kind = v.state === "ok" ? "ok" : JSON.stringify(v);
    newNetwork.hidden = !admin || v.state !== "ok";
    more.hidden = !turns || v.state !== "ok";
    if (kind !== shown) {
      shown = kind;
      out.replaceChildren(...(v.state === "ok" ? content : [v.state === "absent"
        ? !onLinux(S) ? off("Networks of your own need Linux", "Their service only exists for it. On this node, machines go out by NAT, and their ports can be published in the settings of each one.")
        : v.skipped ? off("Networks of your own do not work: nftables is missing", "Their service is turned on, but it does not start without that package of the system.",
          "Machines on NAT work all the same. Those on a network of this page or on a bridge cannot start, and the services of several machines do not answer.",
          admin && [["Install it, and start their service.", "apt update && apt install nftables && systemctl restart oxhive-net"]])
        : off("Networks of your own are turned off", "With them, machines have switches with addresses and names of their own, VLAN, a firewall by groups, and networks that reach other nodes.",
          "Machines on NAT work all the same. Those on a network of this page or on a bridge keep their traffic while they run, but cannot start.",
          null, turns ? btn("Turn on…", () => attempt(on()), "primary") : h("p", {}, "Whoever administers the whole node can turn them on here."))
        : off("The network service is not answering", v.message, "The machines that run keep their traffic.", onLinux(S) && [["See what it says.", "journalctl -u oxhive-net -n 50 --no-pager"]]), section("How each one is connected now"), cards.el]));
    }
    if (!N) { cards.set(allCards()); return; }
    if (taken && kind !== looked) taken.look();
    const names = N.networks.map((n) => n.name).join(" ");
    if (kept && (kind !== looked || names !== keepable)) kept.look();
    keepable = names;
    looked = kind;
    drawNotes();
    nets.set(N.intent.networks);
    ruleList.set(N.intent.rules);
    exitList.set(exits());
    groupList.set(N.intent.groups);
    physical.update();
    services.update();
    redraw(ends, guests(S).filter((x) => usersOfAny(x.id)).map((x) => h("option", { value: x.settings.name })));
  }

  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Networks"), h("p", { class: "muted" }, "Virtual switches of this node and their firewall")), h("div", { class: "tools" }, newNetwork, more)), out],
    // It makes the module look at the whole network of the node, so not on every refresh.
    async update() { if (Date.now() - last > (N?.pending ? 2000 : 6000)) await load(); },
    stop() { stopped = true; between.stop(); },
  };
}
