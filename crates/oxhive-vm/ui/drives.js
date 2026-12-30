// The drives of the node: how each one is, what is on it and what to do. What could not be read is never shown as good.

import { api, btn, bytes, date, h, head, openDialog, plural, state } from "./lib.js";
import { table } from "./widgets.js";
import { freeSpace } from "./storage.js";
import { WHERE, off, onLinux } from "./steps.js";
import { mirrorPanel } from "./mirror.js";

const HEALTH = { failing: ["failed", "About to fail", 0], worn: ["warn", "Wearing out", 1], unknown: ["stopped", "Not known", 2], good: ["running", "Good", 3] };
const KIND = { nvme: "NVMe", ssd: "Solid state", hdd: "Hard disk", virtual: "Virtual" };
const ON = "systemctl enable --now oxhive-node", how = (d) => HEALTH[d.health] ?? HEALTH.unknown;
const titled = (d) => (d.model ? `${d.name}, ${d.model}` : d.name);
const place = (l) => l ?? "Data folder";
/** What is on it, as a person knows it: the storage and, if there is none, the folders of the system. */
const holds = (d) => (d.locations.length || d.containers ? [...d.locations.map(place), ...(d.containers ? ["Containers"] : [])] : d.mounts).join(", ");
/** The machines with disks there: what is lost with it. */
const machines = (N, d) => N.vms.filter((v) => v.disks?.some((x) => d.locations.includes(x.place?.location ?? null))).map((v) => v.settings.name);
/** The containers there, with their volumes: all of a node are in one place. */
const boxes = (N, d) => (d.containers && N.containers?.state === "ok" ? N.containers.data.map((c) => c.settings.name) : []);
const said = (l) => l.map((w) => w[0].toUpperCase() + w.slice(1)).join(". ");
const some = (l) => (l.length > 5 ? `${l.slice(0, 4).join(", ")} and ${l.length - 4} more` : l.join(", "));
const years = (n) => (n < 8760 ? plural(Math.round(n / 24), "day") : `${(n / 8760).toLocaleString("en", { maximumFractionDigits: 1 })} years`);
const DO = { failing: "Back up what is on it now, move it to another drive and replace this one.", worn: "Have another one ready, and move what matters before it fails." };

/** What another node says is only taken with the shape that the page expects. */
export async function loadDrives(N) {
  const v = await api(`${N.base}/drives`, { signal: AbortSignal.timeout(20000) }).catch((e) => (N.base && [403, 404].includes(e.status) ? { state: "old" } : { state: "error", message: e.message }));
  const texts = (l) => (Array.isArray(l) ? l.map(String).filter(Boolean) : []);
  N.drives = v.state === "ok" && !Array.isArray(v.data?.drives) ? { state: "error", message: "The answer is not understood" }
    : v.state !== "ok" ? v : { state: "ok", smartctl: v.data.smartctl, list: v.data.drives.map((d) => ({ ...d, name: String(d.name), why: texts(d.why), notes: texts(d.notes), mounts: texts(d.mounts), locations: Array.isArray(d.locations) ? d.locations : [], containers: d.containers === true })) };
}

/** The disks of the machines are moved from here; the rest is up to a person. */
const act = (N, d, look) => (d.locations.length && N.storage.length > 1 ? { act: { label: "Move what is on it…", run: () => freeSpace(N, d.locations[0]) }, also: look } : { act: look });
export function driveAct(N, id, look) {
  const d = N.drives?.list?.find((x) => x.id === id);
  return d ? act(N, d, look) : { act: { label: "Open drives", href: `${N.link}/drives` } };
}
export function driveSigns(N) {
  const look = { label: "Open drives", href: `${N.link}/drives` };
  return (N.drives?.list ?? []).filter((d) => d.health === "failing" || d.health === "worn").map((d) => ({
    key: `drive:${d.id}`, place: `drive:${d.id}`, level: d.health === "failing" ? "bad" : "warn", path: "/drives", title: `Drive ${titled(d)} is ${d.health === "failing" ? "about to fail" : "wearing out"}`,
    detail: `${said(d.why)}.${holds(d) ? ` On it: ${holds(d)}.` : ""}${machines(N, d).length ? ` Machines: ${some(machines(N, d))}.` : ""}${boxes(N, d).length ? ` Containers: ${some(boxes(N, d))}.` : ""} ${DO[d.health]}`, ...act(N, d, look) }));
}

function details(N, d) {
  const facts = [["State", state(...how(d).slice(0, 2))], ["On it", holds(d) || "Nothing that Oxhive uses"], ["Machines", some(machines(N, d))], ["Containers", some(boxes(N, d))], ["Folders", d.mounts.join(", ")], ["Kind", KIND[d.kind] ?? d.kind], ["Size", bytes(d.size)], ["Serial number", d.serial],
    ["Temperature", d.celsius != null && `${d.celsius} °C`], ["Life used", d.used != null && `${d.used}%`], ["Written", d.written != null && bytes(d.written)], ["Running for", d.hours != null && years(d.hours)],
    ["Sectors replaced", d.replaced], ["Sectors it cannot read", d.waiting], ["Errors it could not correct", d.errors], ["Read", d.read ? date(d.read) : "Never"]];
  const move = d.locations.length > 0 && N.storage.length > 1;
  const { dlg } = openDialog(titled(d), [
    d.why.length > 0 && h("ul", { class: "notes" }, d.why.map((w) => h("li", { class: d.health === "failing" && "bad" }, w))),
    DO[d.health] && h("p", {}, DO[d.health]),
    h("dl", { class: "facts" }, facts.filter(([, v]) => v || v === 0).map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v)))),
    d.notes.map((n) => h("p", { class: "muted" }, `${n}.`)),
    d.locations.length > 0 && !move && DO[d.health] && h("p", { class: "muted" }, "There is no other storage location to move it to. Add one on another drive, in Storage."),
    boxes(N, d).length > 0 && DO[d.health] && h("p", { class: "muted" }, "Containers and their volumes cannot be moved to another drive from here. Back them up on another drive, and restore them from there."),
    move && DO[d.health] && h("div", { class: "line" }, btn("Move what is on it…", () => { dlg.close(); freeSpace(N, d.locations[0]); })),
  ], "Close", () => {}, { wide: true, only: true });
}

export function drivesPage(N) {
  const out = h("div"), notes = h("ul", { class: "notes" }), system = mirrorPanel(N);
  let shown = "";
  const list = table({
    label: "Drives", id: (d) => d.id, sort: "state", name: titled, open: (d) => details(N, d),
    columns: [
      { id: "name", label: "Drive", value: (d) => d.name, sig: titled, cell: (d) => h("div", { class: "alert-text tight" }, d.name, h("small", {}, d.model ?? KIND[d.kind])) },
      { id: "state", label: "State", value: (d) => how(d)[2], sig: (d) => `${d.health} ${d.why}`, cell: (d) => h("div", { class: "alert-text" }, state(...how(d).slice(0, 2)), d.why.length > 0 && h("small", {}, said(d.why))) },
      { id: "holds", label: "On it", hide: "narrow", value: holds },
      { id: "used", label: "Life used", num: true, hide: "medium", value: (d) => d.used ?? -1, cell: (d) => (d.used == null ? "" : `${d.used}%`) },
      { id: "heat", label: "Temperature", num: true, hide: "medium", value: (d) => d.celsius ?? -1, cell: (d) => (d.celsius == null ? "" : `${d.celsius} °C`) },
      { id: "hours", label: "Running for", num: true, hide: "medium", value: (d) => d.hours ?? -1, cell: (d) => (d.hours == null ? "" : years(d.hours)) },
      { id: "size", label: "Size", num: true, hide: "narrow", value: (d) => d.size, cell: (d) => bytes(d.size) },
      { id: "more", label: "", value: () => 0, cell: (d) => btn("Details", () => details(N, N.drives.list?.find((x) => x.id === d.id) ?? d), "plain", { "aria-label": `Details of ${titled(d)}` }) },
    ],
    empty: () => h("p", {}, "The system shows no drives of its own."),
  });
  return {
    el: [head("Drives", h("p", { class: "muted" }, "The disks of this node, as they tell it themselves. One can also fail without notice: only a backup protects from that")), system.el, notes, out],
    async update() {
      const drives = system.update();
      if (!N.drives || Date.now() - (N.drivesAt ?? 0) > 20000) { N.drivesAt = Date.now(); await loadDrives(N); }
      const d = N.drives, linux = onLinux(N);
      if (d.state !== shown) {
        shown = d.state;
        out.replaceChildren(d.state === "ok" ? list.el : d.state === "waiting" ? h("p", { class: "muted" }, "Asking the drives")
          : d.state === "old" ? off("That node does not tell about its drives", "It runs an older version.", "Its machines are not affected.")
          : d.state === "absent" ? (linux ? off("Nobody looks at the drives", "The health of the drives of this node is not known, neither good nor bad. A service that only reads them can tell it, and warn before one fails.", "The machines are not affected.", [["Start it. It needs the package of Oxhive.", ON]])
            : off("The drives are not looked at on Windows", "The health of the drives of this node is not known, neither good nor bad. Look at it in the settings of the system, under Storage.", "The machines are not affected."))
          : off("The health of the drives is not known", d.message, "The machines are not affected.", linux && [["See what the service says.", "journalctl -u oxhive-node -n 50 --no-pager"]]));
      }
      const lacks = d.state === "ok" && !d.smartctl && d.list.some((x) => x.health === "unknown" && x.kind !== "virtual");
      await drives;
      if (notes.hidden = !lacks) return void (d.state === "ok" && list.set(d.list));
      if (!notes.hasChildNodes()) notes.append(h("li", {}, `To read the drives that are not NVMe, the node needs smartctl. ${WHERE} apt update && apt install smartmontools`));
      list.set(d.list);
    },
  };
}
