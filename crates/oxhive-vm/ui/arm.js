// Machines for another processor than the one of their node: how it is said, and which settings
// they do not have.

import { h } from "./lib.js";

export const PROCESSORS = { x86_64: "Intel and AMD", aarch64: "ARM (aarch64)" };
const NAMES = { ...PROCESSORS, arm: "ARM of 32 bits", riscv64: "RISC-V", loongarch64: "LoongArch" };
/** Those that a disc starts on, as the node read them from it. */
export const discFor = (disc) => (disc.arch ?? []).map((a) => NAMES[a] ?? a).join(", ");
export const isArm = (s) => s.arch === "aarch64";

/** The processor for a disc, or null if only the person knows. */
export function processorOf(disc, node) {
  // One with an older Oxhive neither reads them nor has another.
  if (!node.arm) return "x86_64";
  const able = (disc?.arch ?? []).filter((a) => a in PROCESSORS);
  return able.length === 1 ? able[0] : null;
}
/** Until the node has read it. */
export const guessed = (name) => (/aarch64|arm64/i.test(name) ? "aarch64" : "x86_64");

/** What to expect of a machine for ARM on this node. */
export const armNotice = (node) => (!node.arm ? "This node has an older Oxhive, which cannot run machines for ARM." : null) ?? node.arm.missing ?? (node.arm.translated
  ? "This system is for ARM, and this node has to translate every instruction of it. In our tests such a machine was about 10 to 15 times slower than one of the node's own kind." : "");

/** Only what is not usual is said, which an older node would not understand. */
export const readArch = (f) => (f.get("arch") === "aarch64" ? { arch: "aarch64" } : {});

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
