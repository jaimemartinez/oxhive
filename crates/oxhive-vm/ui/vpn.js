// Remote access: the phones and laptops of each person, in their account, and those of everybody
// for whoever manages the users.

import { api, ask, btn, bytes, date, field, h, openDialog, plural, state } from "./lib.js";
import { unlessChanged } from "./together.js";
import { table } from "./widgets.js";
import { copyButton } from "./steps.js";
import { fileFor, newKeys } from "./wireguard.js";
import { qr } from "./qr.js";

const APP = "WireGuard, which is free and in the stores of iPhone and Android, and for Windows, macOS and Linux";
/** A device in use proves its key every two minutes. */
const isOn = (d) => d.last && Date.now() / 1000 - d.last < 180;
const seen = (d) => (isOn(d) ? "Now" : d.last ? date(d.last) : "Not since the start");
const condition = (d) => (d.waits ? state("paused", "Waiting") : !d.in ? state("failed", "Not let in yet") : isOn(d) ? state("running", "Connected") : state("stopped", "Not connected"));
/** What a cut answers if it could not be done at once: nobody may take it for done. */
const late = (r) => { if (r.waiting) throw new Error(`It is written down, but the network of this node has not done it yet, and it is tried again by itself: ${r.waiting}`); };

const fileName = (name) => `${name.toLowerCase().replace(/[^a-z0-9_=+.-]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 15) || "oxhive"}.conf`;
function download(name, text) {
  const url = URL.createObjectURL(new Blob([text], { type: "application/octet-stream" }));
  h("a", { href: url, download: name }).click();
  setTimeout(() => URL.revokeObjectURL(url), 10000);
}

/** The only time that the private key is seen. */
function handOver(name, d, secret, machines) {
  const file = fileFor(d, secret), save = fileName(name);
  const dlg = h("dialog", { class: "wide", "aria-label": name, onclose: () => dlg.remove(), oncancel: (e) => e.preventDefault() },
    h("h2", {}, `Set up ${name}`),
    h("div", { class: "fields" },
      d.waiting && h("p", { class: "error" }, `It is added, but it will not connect until the network of this node takes it, which is tried again by itself: ${d.waiting}`),
      h("p", {}, `Install ${APP}.`),
      secret ? [h("p", {}, "On a phone, add a tunnel from a QR code and point the camera here:"), qr(file, `Settings of ${name} as a QR code`), h("p", {}, "On this device, or on a laptop, save the file and import it as a tunnel:")]
        : h("p", {}, "Save the file, write in it the private key of the device, and import it as a tunnel:"),
      h("div", { class: "bar" }, btn("Save the file", () => download(save, file)), copyButton(file)),
      h("p", { class: "muted" }, secret ? "This code and this file let in whoever has them, as you. They are not kept anywhere and are not shown again: delete the file once it is imported." : "This node does not know the private key, and does not need it."),
      machines.length > 0 && [h("p", {}, "Once connected, the machines are at:"), h("ul", { class: "steps" }, machines.map((m) => h("li", {}, `${m.name}: ${m.ips.join(", ")}`)))]),
    h("div", { class: "actions" }, btn("It is set up", () => dlg.close(), "primary")));
  document.body.append(dlg);
  dlg.showModal();
}

// ---- My account ----

/** `keys` is the panel of the passkeys, which knows what else proves who one is. */
export function devicesPanel(me, keys) {
  let v = { on: false, devices: [] };
  const usable = () => (v.machines ?? []).filter((m) => m.ips.length);

  const add = () => {
    const own = field("Public key", "key", { required: false, autocomplete: "off", spellcheck: false, placeholder: "Only if the device already made its own" });
    openDialog("Add a device", [
      h("p", {}, "Your phone or laptop reaches the machines that you may use, from anywhere, as if it were in their network. The rest of what it does goes out as always."),
      field("Name", "name", { maxlength: 40, placeholder: "My phone", autocomplete: "off" }),
      me().managed ? h("p", { class: "muted" }, "You must have signed in within the last 15 minutes: that proves that it is you.") : [field("Current password", "password", { type: "password", autocomplete: "current-password" }), keys.proof()],
      h("details", {}, h("summary", {}, "I have my own key"), own),
    ], "Add", async (f) => {
      const name = f.get("name").trim(), given = f.get("key").trim();
      if (!name) throw new Error("Give the device a name");
      const made = given ? { key: given } : newKeys();
      const d = await api("/account/devices", { method: "POST", body: { name, key: made.key, proof: me().managed ? {} : await keys.prove(f) } });
      handOver(name, d, made.secret, usable());
      await update();
    });
  };
  const remove = (d) => ask(`Remove ${d.name}`, "It is cut at once, also what it has open. To use it again, add it again.", "Remove", async () => {
    try { late(await api(`/account/devices/${d.id}`, { method: "DELETE" })); } finally { await update(); }
  });

  const list = table({
    label: "Devices", id: (d) => d.id, sort: "name",
    columns: [
      { id: "name", label: "Device", value: (d) => d.name, sig: (d) => JSON.stringify([d.name, d.waits, lacking(d)]), cell: (d) => [d.name, d.waits && h("small", {}, d.waits), lacking(d).length > 0 && h("small", {}, `It was added before ${lacking(d).join(", ")} was open: to reach it, remove it and add it again`)] },
      { id: "state", label: "State", value: (d) => (d.waits ? "Waiting" : isOn(d) ? "Connected" : "Not connected"), sig: (d) => `${d.waits} ${d.in} ${isOn(d)}`, cell: condition },
      { id: "last", label: "Last connected", hide: "narrow", value: (d) => d.last ?? 0, sig: seen, cell: seen },
      { id: "act", label: "", value: () => 0, cell: (d) => btn("Remove", () => remove(d), "plain") },
    ],
    empty: () => h("p", {}, usable().length ? "None yet. With one, you reach your machines from anywhere, without opening them to the Internet." : v.machines?.length ? "None of your machines can be reached yet: an administrator has to open its network." : "There is no machine that you may reach like this: an administrator has to give you access to one."),
  });
  /** Networks that a device does not look for here, because they came after it. */
  const lacking = (d) => Object.entries(v.networks ?? {}).filter(([n, c]) => c.some((x) => !(d.networks[n] ?? []).includes(x))).map(([n]) => n);

  const plus = btn("Add device", add), problem = h("p", { class: "error" }), about = h("p", { class: "muted" }), reach = h("ul", { class: "steps" });
  const el = h("section", { hidden: true }, h("div", { class: "bar" }, h("h2", {}, "Remote access"), h("span", { class: "grow" }), plus), problem, list.el, about, reach);
  function draw() {
    el.hidden = !v.on && !v.devices.length;
    problem.textContent = v.problem ?? (v.on ? "" : "An administrator turned remote access off: these devices do not connect.");
    problem.hidden = !problem.textContent;
    plus.disabled = !v.on || Boolean(v.problem) || !usable().length;
    list.set(v.devices);
    about.hidden = !v.on || !v.devices.length;
    about.textContent = `They stop if you do not enter this page for ${v.days} days, until you do.${usable().length ? " They reach these machines, on every port. If the place from where you connect uses the same addresses, they are not reached from there:" : " There is nothing now that they could reach."}`;
    reach.hidden = about.hidden;
    reach.replaceChildren(...(v.machines ?? []).map((m) => h("li", {}, m.problem ? `${m.name}, not reachable. ${m.problem}` : `${m.name}: ${m.ips.join(", ")}`)));
  }
  async function update() { v = await api("/account/devices"); draw(); }
  return { el, update, count: () => v.devices.length };
}

// ---- Everybody ----

export function devicesPage(S) {
  let v = null, last = 0;
  const line = (k, ...c) => h("div", {}, h("dt", {}, k), h("dd", {}, c));
  const notes = h("ul", { class: "notes" }), panel = h("section", { class: "panel" }), open = h("section"), tools = h("div", { class: "tools" });
  const load = async () => { last = Date.now(); v = await api("/vpn"); draw(); };
  const save = async (settings) => { try { late(await unlessChanged(v.revision, () => {})((q) => api(`/vpn/settings${q}`, { method: "PUT", body: settings }))); } finally { await load(); } };

  const edit = (on) => {
    const s = v.settings;
    openDialog(on && !s.on ? "Turn on remote access" : "Remote access", [
      !s.on && h("p", {}, "People will add phones and laptops from their account, and each device will reach only the machines that its owner may use, in the networks that you open."),
      field("Name or address from outside", "address", { value: s.address || (/^[\d.]+$|:/.test(location.hostname) || !location.hostname.includes(".") ? "" : location.hostname), placeholder: "vpn.example.com", autocomplete: "off", title: "Where the devices find this node when they are away" }),
      field("Port", "port", { type: "number", min: 1024, max: 65535, value: s.port }, "UDP"),
      field("Addresses of the devices", "range", { value: s.range, readonly: v.devices.length > 0, title: v.devices.length ? "Each device has its own written in it" : "A private block that is not used here nor where people connect from" }),
      h("p", { class: "muted" }, `If this node is behind a router, send that UDP port from the router to this node.${v.devices.length ? " The devices have the name and the port written in them: with others, each one has to be added again." : ""}`),
    ], on && !s.on ? "Turn on" : "Save", (f) => save({ on, address: f.get("address").trim(), port: Number(f.get("port")), range: f.get("range").trim() }));
  };
  const off = () => ask("Turn off remote access", `${v.devices.length ? `${plural(v.devices.length, "device")} will be cut at once. They stay here, and connect again if you turn it on.` : "Nobody has a device yet."}`, "Turn off", () => save({ ...v.settings, on: false }));
  const cut = (d) => ask(`Cut ${d.name} of ${d.user}`, "It is out at once, also what it has open. Its owner can add it again unless you disable them or take the permission away.", "Cut", async () => {
    try { late(await api(`/vpn/${encodeURIComponent(d.user)}/${d.id}`, { method: "DELETE" })); } finally { await load(); }
  });

  const list = table({
    label: "Devices", id: (d) => d.id, sort: "user",
    columns: [
      { id: "user", label: "Person", value: (d) => d.user },
      { id: "name", label: "Device", value: (d) => d.name, sig: (d) => `${d.name} ${d.waits}`, cell: (d) => [d.name, d.waits && h("small", {}, d.waits)] },
      { id: "state", label: "State", value: (d) => (d.waits ? "Waiting" : isOn(d) ? "Connected" : "Not connected"), sig: (d) => `${d.waits} ${d.in} ${isOn(d)}`, cell: condition },
      { id: "last", label: "Last connected", hide: "narrow", value: (d) => d.last ?? 0, sig: seen, cell: seen },
      { id: "through", label: "Downloaded and sent", hide: "medium", value: (d) => (d.sent ?? 0) + (d.received ?? 0), cell: (d) => (d.last ? `${bytes(d.sent)} and ${bytes(d.received)}` : "") },
      { id: "address", label: "Address", hide: "medium", value: (d) => d.address, cell: (d) => h("span", { class: "num" }, d.address) },
      { id: "act", label: "", value: () => 0, cell: (d) => btn("Cut", () => cut(d), "plain") },
    ],
    empty: () => h("p", {}, v?.settings.on ? "Nobody has added a device yet. Each person does it in My account." : "Nobody has a device."),
  });

  let shown = "";
  function draw() {
    const s = v.settings, places = v.places ?? [], bad = (v.cards ?? []).filter((c) => c.problem);
    list.set(v.devices);
    const now = JSON.stringify([s, places, bad, v.problem, v.problems, v.waiting]);
    if (now === shown) return;
    shown = now;
    tools.replaceChildren(...(s.on ? [btn("Turn off", off), btn("Settings", () => edit(true))] : [btn("Turn on", () => edit(true), "primary", { disabled: Boolean(v.problem) })]));
    notes.replaceChildren(...[
      v.problem && h("li", { class: "bad" }, v.problem),
      s.on && v.waiting && h("li", { class: "bad" }, `The network of this node does not have the last changes, and they are tried again by themselves: ${v.waiting}`),
      ...(v.problems ?? []).map((p) => h("li", {}, p)),
      s.on && !v.problem && !places.length && h("li", {}, h("div", { class: "line" }, h("span", { class: "grow" }, "No network is open to the devices, so they reach nothing. Edit a network and open it."), h("a", { class: "btn", href: `${S.link}/networks` }, "Networks"))),
    ].filter(Boolean));
    panel.replaceChildren(h("dl", {}, line("State", s.on ? state("running", "On") : state("stopped", "Off")), ...(s.address ? [line("Devices call at", `${s.address}, UDP port ${s.port}`)] : []), line("Addresses of the devices", s.range),
      line("Open networks", places.length ? places.map((p) => h("div", {}, `${p.network}, ${p.cidrs.join(", ")}`)) : "None")));
    open.hidden = !bad.length;
    open.replaceChildren(h("div", { class: "bar" }, h("h2", {}, "Machines that no device reaches")), h("ul", { class: "steps" }, bad.map((c) => h("li", {}, `${c.name ?? c.vm}, in ${c.network}. ${c.problem}`))));
  }
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Remote access"), h("p", { class: "muted" }, "Phones and laptops that reach the machines from outside, each one only those of its owner")), tools), notes, panel,
      h("div", { class: "bar" }, h("h2", {}, "Devices")), list.el, open],
    async update() { if (Date.now() - last > 5000) await load(); },
  };
}
