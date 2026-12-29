// What the system inside a machine says about itself, through its agent. It is text from the guest:
// it is only ever shown.

import { isAndroid } from "./android.js";
import { attempt, bytes, h, pct, run } from "./lib.js";
import { meter } from "./widgets.js";

/** The first address of each card, to fit in a table. */
export const guestAddress = (vm) => {
  const all = vm.agent?.addresses ?? [];
  return all.filter((a, i) => all.findIndex((b) => b.card === a.card) === i).map((a) => a.ip).join(", ");
};
/** To find a machine by it. */
export const guestWords = (vm) => [vm.agent?.hostname, vm.agent?.os, ...(vm.agent?.addresses ?? []).map((a) => a.ip)].filter(Boolean).join(" ");

const MISSING = "This machine was started without the connection for it. Restart it from here to add it: from inside is not enough.";
const QUIET = "Not answering. Install qemu-guest-agent in the system to see its addresses here and to back it up with its files at rest.";

const PHONE = "An Android has no guest agent: its addresses are not seen here, and its files are not at rest in a backup.";

const ASKED = "Asked for in the initial configuration, and not answering. It is installed on the first start, which can take some minutes, and tried again on the next ones if that was cut or had no way to the Internet.";

/** Rows and note for the panel of the system. */
export function systemLines(vm) {
  const a = vm.agent;
  if (!a) return { rows: [], note: "Nothing is known yet" };
  const card = (x) => (vm.settings.networks.length > 1 ? h("small", {}, `Network card ${x.card + 1}`) : "");
  return {
    rows: [
      ...(a.os ? [["System", [a.os, a.kernel ? h("small", {}, a.kernel) : ""]]] : []),
      ...(a.hostname ? [["Host name", a.hostname]] : []),
      ...a.addresses.map((x, i) => [i ? "" : "Addresses", [h("span", { class: "num" }, x.ip), card(x)]]),
      // An older node does not say them, and neither does an old agent.
      ...(a.file_systems ?? []).map((f, i) => [i ? "" : "Disks inside", [h("span", { class: "use" }, h("span", {}, `${f.path} ${pct((f.used / f.total) * 100)}`), meter((f.used / f.total) * 100)), h("small", {}, `${bytes(f.total - f.used)} free of ${bytes(f.total)}`)]]),
      ...(a.state === "up" ? [["Guest agent", "Answering"]] : []),
    ],
    note: isAndroid(vm) && !a.os ? PHONE : a.state === "missing" ? MISSING : a.state === "up" ? null : a.os ? "The guest agent has stopped answering: this is the last that it said." : vm.guest?.agent ? ASKED : QUIET,
  };
}

export const trimAction = (vm) => ({
  label: "Release unused space", icon: "iso", why: vm.status !== "running" ? "Only while it runs" : vm.agent?.state !== "up" ? "Its guest agent does not answer" : vm.backup ? "Wait for its backup" : vm.clone && "Wait for its copy",
  run: () => attempt(run(`${vm.url}/trim`, { method: "POST" })),
});
