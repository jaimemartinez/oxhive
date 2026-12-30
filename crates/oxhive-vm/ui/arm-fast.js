// A machine with Linux for ARM on a node with an Intel or AMD processor, where only the programs are translated.

import { api, field, h, openDialog, select } from "./lib.js";
import { adopt } from "./nodes.js";
import { NAME, diskFields, group, post, readDisk, sizeFields } from "./settings.js";

const SYSTEMS = { "debian-13": "Debian 13", "ubuntu-24.04": "Ubuntu 24.04" };
/** The systems that the node can make for ARM: none if it is ARM itself, or has an older Oxhive. */
export const armSystems = (node) => (node.arm?.fast ?? []).filter((s) => s in SYSTEMS);

const open = (page) => { location.hash = page; };
const host = (name) => name.replace(/_/g, "-").replace(/^[-.]+|[-.]+$/g, "") || "machine";

/** After the choice of where it is installed from. */
export function newArm(N, name) {
  const systems = armSystems(N.node), keys = h("textarea", { name: "keys", rows: 3, spellcheck: "false", placeholder: "ssh-ed25519 AAAA… one per line" });
  return openDialog("New machine with Linux for ARM", [
    h("p", {}, "The kernel is of the kind of this node and starts, reads and writes at full speed. The programs are for ARM and are translated one by one."),
    field("Name", "name", { maxlength: 63, ...NAME, value: name, autocomplete: "off" }),
    select("System", "system", systems.map((s) => [s, SYSTEMS[s]]), systems[0]),
    select("Programs for", "programs", [["arm64", "ARM of 64 bits (arm64)"], ["armhf", "ARM of 32 bits (armhf)"]], "arm64"),
    ...sizeFields(null, N.node, 32),
    h("label", { class: "check" }, h("input", { type: "checkbox", name: "compiler", value: "1", checked: true }), h("span", {}, "With C and C++ compilers of the kind of this node. They write the same programs for ARM and are not translated. They can also be brought later, with sudo oxhive-arm-compiler on")),
    group("Who comes in",
      field("User", "user", { maxlength: 32, pattern: "[a-z_][a-z0-9_\\-]*", title: "Lowercase letters, digits, hyphen or underscore", autocomplete: "off" }),
      field("Password", "password", { type: "password", maxlength: 256, required: false, autocomplete: "new-password" }, "", "Without one, only SSH keys let you in."),
      h("label", {}, h("span", {}, "SSH public keys"), keys)),
    h("details", { class: "more" }, h("summary", {}, "More settings"), h("div", { class: "fields inner" }, group("Disk", diskFields(N, 0, true)))),
    h("p", { class: "muted" }, "In our tests its drive and its network went as in any machine. Compiling C and C++ took 1.1 to 1.4 times what it takes on a machine of the kind of this node with those compilers, and 12 to 28 times without them. Python was 12 to 21 times slower, and a small web server 2 to 3."),
    h("p", { class: "muted" }, "It is downloaded from Debian or Ubuntu, so it needs a way to the Internet. The first start makes the system, which took 3 to 8 minutes in our tests: its console says how it goes. It is ready when it asks who is there."),
    h("p", { class: "muted" }, "It does not run other kernels, kernel modules for ARM, or debuggers such as gdb and strace on programs for ARM. For those, and for systems that are not Linux, use a disc for ARM: it is slower, and everything in it is ARM."),
  ], "Create and start", async (f) => {
    const ssh_keys = f.get("keys").split("\n").map((k) => k.trim()).filter(Boolean), password = f.get("password");
    if (!ssh_keys.length && !password) throw new Error("Give a password or an SSH key: nobody could enter without one");
    const called = f.get("name"), before = new Set((await api(`${N.base}/vms`)).map((v) => v.id)), disk = readDisk(f);
    await post(`${N.base}/arm/linux`, {
      name: called, system: f.get("system"), programs: f.get("programs"), compiler: Boolean(f.get("compiler")), cores: Number(f.get("cores")), memory_mib: Math.round(f.get("memory") * 1024),
      disk_gib: disk.size_gib, location: disk.location ?? null, ...(disk.encrypted && { encrypted: true }), start: true,
      guest: { hostname: host(called), user: f.get("user"), ssh_keys, ...(password && { password }) },
    });
    const now = await api(`${N.base}/vms`), vm = now.find((v) => !before.has(v.id) && v.settings.name === called);
    if (!vm) return;
    N.vms = now;
    adopt(N);
    open(`${N.link}/vm/${vm.id}`);
  }, { wide: true });
}
