// A disk that grows is half of the work: until its system takes the new space, nobody can use it. How that is done depends on the
// system, and it is said here once the disk is larger, ready to be copied.

import { field, h, openDialog, run } from "./lib.js";
import { isWindows } from "./guest-tools.js";
import { code } from "./steps.js";

/** Whatever the disk and its file system are called there. With LVM, it is not the partition that is mounted. */
const LINUX = `part=$(findmnt -nvo SOURCE /)
sudo growpart "/dev/$(lsblk -ndo PKNAME "$part")" "$(cat "/sys/class/block/\${part##*/}/partition")"
case "$(findmnt -no FSTYPE /)" in
  xfs) sudo xfs_growfs / ;;
  btrfs) sudo btrfs filesystem resize max / ;;
  *) sudo resize2fs "$part" ;;
esac
df -h /`;
const LVM = `volume=$(findmnt -nvo SOURCE /)
part=$(lsblk -nslo NAME,TYPE "$volume" | awk '$2 == "part" { print $1; exit }')
sudo growpart "/dev/$(lsblk -ndo PKNAME "/dev/$part")" "$(cat "/sys/class/block/$part/partition")"
sudo pvresize "/dev/$part"
sudo lvextend --resizefs --extents +100%FREE "$volume"
df -h /`;
const WINDOWS = `Update-HostStorageCache
Resize-Partition -DriveLetter C -Size (Get-PartitionSupportedSize -DriveLetter C).SizeMax`;

const told = (text, lines) => [h("p", {}, text), code(lines)];
const linux = (disk, system) => (system ? [
  told("In a terminal of the machine:", LINUX),
  h("details", {}, h("summary", {}, "Its system uses LVM, as Ubuntu Server when it is installed from a disc"), told("Instead of those lines:", LVM)),
  h("details", {}, h("summary", {}, "It does not work"), h("p", {}, "If growpart is not there, install the package cloud-guest-utils, or cloud-utils-growpart in Fedora, Rocky and their family."),
    h("p", {}, "If it says NOCHANGE, there is another partition behind, as the one for swap that the installer of Debian leaves at the end. That one has to go first. A new disk is easier: add it and mount it where the space is needed.")),
] : [
  told("In a terminal of the machine, if the file system takes the whole disk:", `sudo resize2fs ${disk}`),
  h("details", {}, h("summary", {}, "It has a partition"), told("Instead of that line:", `sudo growpart "$(readlink -f ${disk})" 1\nsudo resize2fs ${disk}-part1`)),
  h("p", { class: "muted" }, "With XFS, instead of resize2fs, xfs_growfs and the folder where it is mounted."),
]);
const windows = (system) => (system ? [
  told("In a PowerShell of the machine, opened as administrator:", WINDOWS),
  h("p", { class: "muted" }, "If it does not grow, the recovery partition of Windows is behind it: Disk Management shows it."),
] : h("p", {}, "In the machine, open Disk Management, press Rescan Disks in the menu Action, and Extend Volume on the volume that is to grow."));

/** `number` is the one of the disk, and `serial` the name by which its system finds it always. */
export function growDisk(vm, disk, number, serial) {
  const on = vm.status !== "stopped";
  let size = 0;
  // One window after the other: the keyboard goes to the second, and from there back to the page.
  const next = () => size && openDialog(`Disk ${number} has ${size} GiB`, [
    h("p", {}, on ? "Its system sees them already, but does not use them yet." : `Its system will see them when it starts, but it may not use them by itself.${vm.guest ? " A cloud image does, in its first minute, and then there is nothing else to do." : ""}`),
    isWindows(vm) ? windows(number === 0) : linux(serial ? `/dev/disk/by-id/virtio-${serial}` : "/dev/sdb", number === 0)], "Close", () => {}, { wide: true, only: true });
  openDialog(`Grow disk ${number}`, field("New size", "size", { type: "number", min: disk.size_gib + 1, max: 16384, value: disk.size_gib + 10 }, "GiB", "The machine can go on running. A disk does not shrink back."), "Grow", async (f) => {
    const to = Number(f.get("size"));
    await run(`${vm.url}/disks/${number}/resize`, { method: "POST", body: { size_gib: to } });
    size = to;
  }, { onclose: next });
}
