// The ports of a machine whose card goes out by NAT: what is open, opening one and closing it, without writing pairs of numbers.

import { attempt, btn, field, h, openDialog } from "./lib.js";
import { changePlan } from "./change.js";
import { code } from "./steps.js";
import { inFront, saveSettings } from "./together.js";
import { can } from "./users.js";

/** The usual ones, as they are written on the side of the node: below 1024 they are of its own services, and 8080 and 8443 may be of this page. */
const USUAL = { 22: 2222, 80: 8000, 443: 8444 };
const isLive = (vm) => vm.status !== "stopped" || Boolean(vm.suspended);
/** All that the machine is to have, with the ports of that card as `make` leaves them. */
const withPorts = (vm, i, make) => {
  const s = inFront(vm, isLive(vm)), slot = vm.settings.networks[i].slot;
  return { ...s, networks: s.networks.map((c, k) => ((slot == null ? k === i : c.slot === slot) && (c.mode ?? "user") === "user" ? { ...c, forwards: make(c.forwards ?? []) } : c)) };
};
/** Those of the node that its machines have already. */
const taken = (vm) => new Set([8080, 8443, 8445, ...vm.home.vms.flatMap((v) => [v.settings, v.next].flatMap((s) => s?.networks ?? []).flatMap((c) => c.forwards ?? []).map((f) => f.host))]);

function openPort(vm, i) {
  const used = taken(vm), free = (n) => { let p = USUAL[n] ?? (n < 1024 ? n + 8000 : n); while (used.has(p) && p < 65535) p++; return p; };
  const read = (f) => withPorts(vm, i, (all) => [...all, { host: Number(f.get("host")), guest: Number(f.get("guest")) }]);
  const plan = isLive(vm) && changePlan(vm, read);
  const { form } = openDialog(`Open a port of ${vm.settings.name}`, [
    field("Port in the machine", "guest", { type: "number", min: 1, max: 65535, value: 80 }, undefined, "Where its program listens: 22 for SSH, 80 for a web page, 3389 for the desktop of Windows."),
    field("Port of the node", "host", { type: "number", min: 1024, max: 65535, value: free(80) }, undefined, "What arrives here goes to the machine."),
    h("p", {}, "It opens for the node itself, at 127.0.0.1, and not for other computers. For them the machine needs a network of its own: press Edit… in Hardware, and choose Network or Bridge in Connection."),
    plan && plan.el,
  ], "Open", (f) => (plan ? plan.save(read(f)) : saveSettings(vm, read(f))));
  const { guest, host } = form.elements;
  let mine = false;
  host.addEventListener("input", () => { mine = true; });
  guest.addEventListener("input", () => { if (!mine && guest.validity.valid && guest.value) host.value = free(Number(guest.value)); });
  if (plan) plan.follow(form);
  guest.select();
}

const useIt = (f) => openDialog(`Use port ${f.host} from your computer`, [
  h("p", {}, "With SSH to the node, that port is also at yours while this is open:"),
  code(`ssh -N -L ${f.host}:127.0.0.1:${f.host} ${/^[\w.-]+$/.test(location.hostname) ? location.hostname : "NODE"}`),
  h("p", {}, "Then ", f.guest === 22 ? h("span", {}, "enter in the machine with ", h("code", {}, `ssh -p ${f.host} USER@127.0.0.1`)) : f.guest === 80 || f.guest === 443 ? h("span", {}, "open ", h("code", {}, `http${f.guest === 443 ? "s" : ""}://127.0.0.1:${f.host}`)) : h("span", {}, "use ", h("code", {}, `127.0.0.1:${f.host}`)), "."),
], "Close", () => {}, { only: true, wide: true });

/** The rows of a card, for the panel of the hardware. `why` is what stops changes now. */
export function portRows(vm, i, why) {
  const card = vm.settings.networks[i];
  if ((card.mode ?? "user") !== "user") return [];
  const may = can("administrator", "vm-configure", vm.id) && !vm.template;
  const shut = (f) => attempt(saveSettings(vm, withPorts(vm, i, (all) => all.filter((x) => x.host !== f.host)), { at: isLive(vm) && "now" }));
  return [
    ...(card.forwards ?? []).map((f) => [`Port ${f.host}`, [`to ${f.guest} in the machine`, h("div", { class: "line" }, btn("From your computer…", () => useIt(f), "plain"), may && btn("Close", () => shut(f), "plain", { why, "aria-label": `Close port ${f.host}` }))]]),
    ...(may ? [["", btn("Open a port…", () => openPort(vm, i), "plain", { why })]] : []),
  ];
}
