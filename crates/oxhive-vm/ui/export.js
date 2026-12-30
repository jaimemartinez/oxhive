// Taking a machine or its disks to another platform: what stays behind is said first, and then the
// file goes straight to the browser.

import { api, attempt, btn, bytes, h, openDialog, pct, redraw, run, select } from "./lib.js";
import { meter } from "./widgets.js";
import { can } from "./users.js";
import { go } from "./machines.js";
import { diskNumber } from "./change.js";

const FORMATS = [["ova", "The machine, as OVA"], ["qcow2", "Its disks, as qcow2"], ["raw", "Its disks, as raw images"]];
const ABOUT = {
  ova: "One file with the machine and its disks, for VMware, VirtualBox and others. It can be imported here again too.",
  qcow2: "For Proxmox VE, libvirt and anything else with QEMU. Only what is used takes space.",
  raw: "Byte by byte, for any tool. Each file is as large as its disk, even if it is empty.",
};
const MANY = " With several disks they come in one tar file, with their SHA-256 sums.";

const cancel = (vm) => attempt(api(`${vm.url}/export/cancel`, { method: "POST" }));
const fileOf = (vm) => `/api${vm.url}/export/file`;
/** Machines exported from this page, whose file is fetched as soon as it is ready. */
const mine = new Set();

export async function exportVm(vm) {
  const { left_behind: left } = await api(`${vm.url}/export`);
  const format = select("What", "format", FORMATS, "ova");
  const disk = select("Which", "disk", [["", "All its disks"], ...vm.disks.map((d, i) => [String(i), `Disk ${diskNumber(vm, i)}, ${d.size_gib} GiB`])], "");
  const speed = select("Compression", "speed", [["", "Smaller, starts later"], ["yes", "None, starts at once"]], "");
  const about = h("p", { class: "muted" }), behind = h("ul", { class: "notes" }), title = h("h3", {}, "What stays behind");
  const sync = () => {
    const f = format.querySelector("select").value, ova = f === "ova", list = ova ? left.ova : left.disks;
    disk.hidden = ova || vm.disks.length < 2;
    speed.hidden = !ova;
    about.textContent = ABOUT[f] + (ova && !speed.querySelector("select").value ? " To compress them, its disks are read whole once before the download starts." : "") + (!ova && vm.disks.length > 1 && !disk.querySelector("select").value ? MANY : "");
    title.hidden = !list.length;
    behind.replaceChildren(...list.map((t) => h("li", {}, `${t}.`)));
  };
  openDialog(`Export ${vm.settings.name}`, [format, disk, speed, about, title, behind,
    h("p", { class: "muted" }, vm.status === "stopped" ? "It cannot be started until its file has been downloaded or the export is cancelled." : "It goes on running. What its system overwrites meanwhile takes space in the data folder of the node until the download ends.")],
  "Export", async (f) => {
    const kind = f.get("format"), ova = kind === "ova";
    // Its failures, and its sum at the end, are told as those of any other task.
    const task = run(`${vm.url}/export`, { method: "POST", body: { format: kind, disk: ova || !f.get("disk") ? null : Number(f.get("disk")), uncompressed: ova && f.get("speed") === "yes" } });
    mine.add(vm.key);
    task.catch(() => {}).finally(() => mine.delete(vm.key));
    await Promise.race([task, new Promise((r) => setTimeout(r, 1500))]);
    attempt(task);
    // Its page shows how it goes, and fetches the file.
    if (mine.has(vm.key)) go(vm.href);
  }, { wide: true });
  for (const x of [format, disk, speed]) x.addEventListener("change", sync);
  sync();
}

/** For the menu of a machine. */
export const exportAction = (vm) => (vm.export ? { label: "Cancel export", icon: "stop", run: () => cancel(vm) }
  : { label: "Export…", icon: "save", why: !vm.disks.length ? "It has no disks" : vm.disks.some((d) => d.encrypted) ? "Its disks are encrypted, and that cannot be done with them yet" : vm.backup ? "Wait for its backup" : vm.clone ? "Wait for its copy" : vm.disk_move ? "Wait until its disk is moved" : vm.suspended && "It is suspended, and its memory would stay here: resume it first", run: () => attempt(exportVm(vm)) });

export function exportPanel() {
  const el = h("section", { class: "panel", hidden: true });
  let last = "";
  return { el, update(vm) {
    const x = vm.export, key = JSON.stringify(x);
    if (key === last) return;
    const focused = el.contains(document.activeElement);
    last = key;
    el.hidden = !x;
    if (!x) return;
    const allowed = can("administrator", "vm-export", vm.id), share = x.total ? Math.min(100, (x.done / x.total) * 100) : 0;
    if (x.stage === "ready" && allowed && mine.delete(vm.key)) h("a", { href: fileOf(vm), download: "" }).click();
    const text = x.stage === "ready" ? `${x.name} is ready, ${bytes(x.size)}` : x.stage === "sending" ? `Downloading ${x.name}, ${pct(share)} of ${bytes(x.size)}` : x.total ? `Reading its disks, ${pct(share)}` : "Preparing";
    redraw(el, [h("header", {}, h("h2", {}, "Export"), allowed && btn("Cancel", () => cancel(vm), "plain")),
      h("p", { class: "use" }, h("span", {}, text), x.stage !== "ready" && x.total > 0 && meter(share, true)),
      ...(x.stage === "ready" ? [...(allowed ? [h("p", { class: "fetch" }, h("a", { class: "btn primary", href: fileOf(vm), download: "" }, "Download"))] : []), h("p", { class: "muted" }, "If nobody downloads it in 10 minutes, the export is cancelled. A download that was cut can be started again.")] : [])]);
    if (focused && !el.contains(document.activeElement)) el.querySelector("a, button")?.focus();
  } };
}
