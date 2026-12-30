// Turns on and off, in a node, the two parts that come off: networks of one's own and containers. See parts.rs.

import { api, attempt, changed, h, openDialog } from "./lib.js";
import { onLinux, steps } from "./steps.js";
import { everywhere, limitTo, me } from "./users.js";
import { reached } from "./nodes.js";
import { secondStep } from "./passkeys.js";

const PARTS = {
  networks: {
    name: "networks of your own", unit: "oxhive-net", packages: "nftables",
    gives: "With it you make networks for your machines and containers, with their addresses, their names and a firewall.",
    same: "By itself it changes nothing: the network of the node stays as it is, and so does whatever runs. What changes, you see before, when you make a network.",
    why: "It may change the network of the node, so it comes turned off.",
    ends: "The machines go on, with NAT. The groups and the rules of the firewall stay in the node for when it is turned on again.",
  },
  containers: {
    name: "containers", unit: "oxhive-box", packages: "runc xz-utils dmsetup nftables",
    gives: "With it, applications that are given out as images, and small Linux systems, run without a machine of their own.",
    same: "By itself it changes nothing: the machines and the network of the node stay as they are.",
    why: "Containers use the kernel of the node, so they are less apart from it than machines are, and they come turned off.",
    ends: "The machines go on. The images and the volumes stay in the node for when it is turned on again.",
  },
};

/** Whether whoever looks may turn them on and off there. */
export const mayTurn = (N) => onLinux(N) && reached(N) && limitTo(N.limit, () => everywhere("administrator"));

async function look(N, part) {
  const seen = (await api(`${N.base}/setup/parts`).catch((e) => { throw e.status === 404 ? new Error("That node runs an older version, which cannot be told from here") : e; })).find((p) => p.part === part);
  if (!seen) throw new Error("That node runs an older version, which cannot be told from here");
  return seen;
}
const send = async (N, part, to, proof) => {
  await api(`${N.base}/setup/parts`, { method: "POST", body: { part, to, proof } });
  if (part === "containers") N.containers = await api(`${N.base}/containers`);
  changed();
};
const where = (N) => N.node?.hostname ?? N.name ?? "this node";

/** `then` is what the person was going to do. */
export async function turnOn(N, part, then) {
  const p = PARTS[part], second = secondStep(me()), title = `Turn on ${p.name}`;
  let seen;
  try { seen = await look(N, part); } catch (e) {
    // The terminal is the way out when the page has none.
    openDialog(title, [h("p", {}, `It cannot be done from the page now. ${e.message}.`), steps([["Turn it on by hand.", `apt update && apt install ${p.packages} && systemctl enable --now ${p.unit}`]])], "Close", () => {}, { only: true, wide: true });
    return;
  }
  if (seen.missing.length) {
    openDialog(title, [h("p", {}, "The system of this node lacks what this needs, and Oxhive does not install packages of the system by itself."), steps([["Install it, and come back here.", `apt update && apt install ${seen.missing.join(" ")}`]])], "Close", () => {}, { only: true, wide: true });
    return;
  }
  const going = h("p", { class: "muted", role: "status" });
  const { dlg } = openDialog(title, [h("p", {}, `A service starts on ${where(N)}, now and each time that the node starts. ${p.gives}`), h("p", {}, p.same), h("p", { class: "muted" }, `${p.why} It can be turned off again while nothing uses it.`), second.fields, going], "Turn on", async (f) => {
    const proof = await second.prove(f);
    going.textContent = "Starting it. It takes some seconds.";
    try { await send(N, part, "on", proof); } finally { going.textContent = ""; }
    // Once this one is closed, and not if somebody closed it meanwhile.
    if (dlg.isConnected) setTimeout(() => attempt((async () => then?.())()));
  });
}

export async function turnOff(N, part, then) {
  const p = PARTS[part], second = secondStep(me()), title = `Turn off ${p.name}`, seen = await look(N, part);
  if (seen.used.length) {
    openDialog(title, [h("p", {}, "It cannot be turned off, because this uses it:"), h("ul", { class: "steps" }, seen.used.slice(0, 20).map((u) => h("li", {}, u)), seen.used.length > 20 && h("li", {}, `And ${seen.used.length - 20} more`))], "Close", () => {}, { only: true });
    return;
  }
  openDialog(title, [h("p", {}, `Its service stops on ${where(N)}, and does not start any more with the node. ${p.ends}`), second.fields], "Turn off", async (f) => {
    await send(N, part, "off", await second.prove(f));
    await then?.();
  }, { danger: true });
}
/** For a menu. */
export const offEntry = (N, part, then) => ({ label: `Turn off ${PARTS[part].name}…`, icon: "power", danger: true, run: () => attempt(turnOff(N, part, then)) });
