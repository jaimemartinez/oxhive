// Machines for another processor than the one of their node: how it is said, and which settings
// they do not have.

import { h } from "./lib.js";

export const PROCESSORS = { x86_64: "Intel and AMD", aarch64: "ARM (aarch64)", arm: "ARM of 32 bits" };
const NAMES = { ...PROCESSORS, riscv64: "RISC-V", loongarch64: "LoongArch" };
/** Those that a disc starts on, as the node read them from it. */
export const discFor = (disc) => (disc.arch ?? []).map((a) => NAMES[a] ?? a).join(", ");
export const isArm = (s) => (s.arch ?? "x86_64") !== "x86_64";
/** Those that a machine of this node may have. One with an older Oxhive does not know that of 32 bits. */
export const processorsOf = (node) => Object.entries(PROCESSORS).filter(([a]) => a !== "arm" || node.arm?.small);

/** The processor for a disc, or null if only the person knows. */
export function processorOf(disc, node) {
  // One with an older Oxhive neither reads them nor has another.
  if (!node.arm) return "x86_64";
  const able = (disc?.arch ?? []).filter((a) => processorsOf(node).some(([p]) => p === a));
  return able.length === 1 ? able[0] : null;
}
/** The processor of a node, which runs machines for it as they are. */
export const ownOf = (node) => node?.processor?.own ?? "x86_64";
/** Until the node has read it. */
export const guessed = (name, node) => (/aarch64|arm64/i.test(name) ? "aarch64" : /armhf|armv7/i.test(name) && node?.arm?.small ? "arm" : /x86[_-]64|amd64/i.test(name) ? "x86_64" : ownOf(node));

/** Whether it runs one for that processor as it is. */
const owns = (node, arch) => ownOf(node) === arch || arch === "arm" && node?.arm?.small?.translated === false;

/** What to expect of a machine for that processor on this node, and who does it better. */
export function processorNotice(node, arch, others = []) {
  const said = isArm({ arch }) ? armNotice(node, arch) : ownOf(node) === arch ? "" : node.processor.missing
    ?? "This system is for Intel and AMD, and this node, which is ARM, has to translate every instruction of it: it is many times slower than on a node of its own kind.";
  const better = said && others.filter((o) => o.node !== node && owns(o.node, arch)).map((o) => o.name);
  return better?.length ? `${said} ${better.join(" and ")} ${better.length > 1 ? "have" : "has"} that processor and would run it at full speed.` : said;
}

/** What to expect of a machine for ARM on this node. */
export const armNotice = (node, arch = "aarch64") => (!node.arm || arch === "arm" && !node.arm.small ? "This node has an older Oxhive, which cannot run these machines for ARM." : null)
  ?? (arch === "arm" ? node.arm.small : node.arm).missing ?? ((arch === "arm" ? node.arm.small : node.arm).translated
  ? "This system is for ARM, and this node has to translate every instruction of it. In our tests such a machine was about 10 to 15 times slower than one of the node's own kind." : "");

/** What not to do with a machine that this node translates: QEMU gives no guarantee that its guest stays in. An older node does not say it. */
export const trustNotice = (node, arch) => (node.processor && (owns(node, arch) ? node.processor.translates : true)
  ? `This node translates such a machine, and QEMU does not promise to hold in what runs that way. Do not run in it something that you do not trust${node.confinement === "off" ? "." : ": the confinement of Oxhive still holds its program, but it is one wall less."}` : "");

/** Only what is not usual is said, which an older node would not understand. */
export const readArch = (f) => (isArm({ arch: f.get("arch") ?? undefined }) ? { arch: f.get("arch") } : {});

const FIXED = { firmware: "uefi", bus: "virtio", card: "virtio", secure_boot: "", tpm: "" };
/** Leaves only what a machine for that processor can have. Fields that are not there are not needed. */
export function fitTo(form, arm) {
  for (const [name, value] of Object.entries(FIXED)) {
    const el = form.elements[name];
    if (!el?.closest) continue;
    if (arm) {
      if (![...el.options].some((o) => o.value === value)) el.append(h("option", { value }, "UEFI"));
      el.value = value;
    }
    el.closest("label").hidden = arm || (name === "secure_boot" || name === "tpm") && form.elements.firmware.value !== "uefi";
  }
  // A group that is left with nothing goes too.
  const bus = form.elements.bus?.closest?.("fieldset");
  if (bus) bus.hidden = [...bus.querySelectorAll("label")].every((l) => l.hidden);
  form.querySelectorAll("[data-pc]").forEach((el) => { el.hidden = arm; });
}
