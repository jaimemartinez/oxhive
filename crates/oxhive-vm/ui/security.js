// Secure Boot and TPM: fields, the Windows 11 preset and what their changes and copies imply.

import { isArm } from "./arm.js";
import { field, h, openDialog, run, select } from "./lib.js";
import { ofMachine } from "./together.js";

const muted = (text) => h("p", { class: "muted" }, text);
const onOff = (label, name, on, missing) => {
  const el = select(label, name, [["", "Off"], ["on", "On"]], on ? "on" : "");
  // One that is already on can always be turned off.
  if (missing && !on) el.querySelector("select").disabled = true;
  return el;
};
/** Why this node cannot provide something, once each. */
const reasons = (support) => [support.secure_boot_missing, support.tpm_missing].filter(Boolean).map((text) => h("p", { class: "muted", "data-pc": "" }, text));

/** For the settings of a machine that has never started; afterwards they have their own dialog. */
export function securityFields(s, support, fixed) {
  if (fixed) return h("p", { class: "muted", "data-pc": "" }, `Secure Boot is ${s.secure_boot ? "on" : "off"} and the TPM is ${s.tpm ? "on" : "off"}. The system is already installed, so they are changed separately, in "Firmware security".`);
  return [onOff("Secure Boot", "secure_boot", s?.secure_boot, support.secure_boot_missing), onOff("TPM 2.0", "tpm", s?.tpm, support.tpm_missing), ...reasons(support)];
}

/** With less, in MiB, the firmware of Secure Boot ends the machine before it shows anything. */
const LEAST = 128, NEEDS = `Secure Boot needs at least ${LEAST} MiB of memory (${LEAST / 1024} GiB)`;
export const shortForSecure = (s) => s.secure_boot && s.memory_mib < LEAST && `${NEEDS}: with less, its firmware stops the machine before it starts.`;
/** The memory field says it as it is written. One that was already so (`s`) can still be saved. */
export function needMemory(form, s) {
  const check = () => {
    const memory = form.querySelector("[name=memory]");
    const now = { memory_mib: Math.round(Number(memory.value) * 1024), ...readSecurity(new FormData(form), s) };
    memory.setCustomValidity((!(s && shortForSecure(s) && s.memory_mib === now.memory_mib) && shortForSecure(now)) || "");
  };
  form.addEventListener("input", check);
  form.addEventListener("change", check);
  check();
}

/** What the form says, or what there was if it had no such fields or they do not apply. */
export function readSecurity(f, s) {
  if (!f.has("security")) return { secure_boot: Boolean(s?.secure_boot), tpm: Boolean(s?.tpm) };
  const uefi = f.get("firmware") === "uefi";
  return { secure_boot: uefi && f.get("secure_boot") === "on", tpm: uefi && f.get("tpm") === "on" };
}
export const securityMark = (fixed) => !fixed && h("input", { type: "hidden", name: "security", value: "1" });

/** Follows the firmware: with the legacy BIOS there is neither. */
export function followFirmware(content) {
  const find = (name) => content.flat(Infinity).filter((x) => x instanceof Element).map((x) => x.querySelector(`[name=${name}]`)).find(Boolean);
  const firmware = find("firmware"), both = ["secure_boot", "tpm"].map(find).filter(Boolean);
  const sync = () => both.forEach((x) => { x.closest("label").hidden = firmware.value !== "uefi"; });
  firmware.addEventListener("change", sync);
  sync();
  return content;
}

// ---- After the installation ----

export const editSecurity = (vm, node) => {
  const s = vm.settings, keep = ofMachine(vm);
  return openDialog(`Firmware security of ${s.name}`, [
    onOff("Secure Boot", "secure_boot", s.secure_boot, node.security.secure_boot_missing),
    onOff("TPM 2.0", "tpm", s.tpm, node.security.tpm_missing), ...reasons(node.security),
    ...(vm.old_keys ? [select("Certificates of 2023", "certificates_2023", [["", "Leave it with those of 2011"], ["on", "Add them"]], ""), muted(OLD_KEYS)] : []),
    h("p", {}, "If the system encrypts its disk with BitLocker or similar, it will ask for the recovery key after any of these changes. Have it at hand, or suspend the encryption first from inside the machine."),
    muted("Changing Secure Boot resets the UEFI variables, including the boot order; with it on, a system that is not signed does not start. Turning the TPM off keeps what it stores, in case it is turned on again."),
    field(`Type ${s.name} to confirm`, "confirm", { autocomplete: "off" }),
  ], "Change", async (f) => {
    if (f.get("confirm") !== s.name) throw new Error("The name does not match");
    const read = (name) => (f.has(name) ? f.get(name) === "on" : s[name]);
    await keep((q) => run(`${vm.url}/security${q}`, { method: "PUT", body: { secure_boot: read("secure_boot"), tpm: read("tpm"), ...(f.get("certificates_2023") === "on" && { certificates_2023: true }) } }));
  }, { danger: true });
};

const OLD_KEYS = "This machine trusts only the certificates of Microsoft of 2011. What it has goes on starting, but a disc or an update signed since they expired in 2026 may not. Adding those of 2023 keeps the old ones.";
const levels = { full: "Full", partial: "Partial", none: "None" };
/** How the QEMU of a running machine is confined, and why not more. */
export const confinementLines = (vm) => (vm.confinement ? [["Confinement", [
  h("span", { class: vm.confinement.level === "full" ? "" : "error" }, levels[vm.confinement.level]),
  vm.confinement.cores_apart && h("small", {}, "No other machine runs on its cores at the same time"),
  vm.confinement.missing.map((m) => h("small", {}, m))]]] : []);

/** Rows for the hardware panel. */
export const securityLines = (vm) => (vm.settings.firmware !== "uefi" || isArm(vm.settings) ? [] : [
  ["Secure Boot", vm.settings.secure_boot ? ["On", shortForSecure(vm.settings) && h("small", { class: "error" }, shortForSecure(vm.settings)), vm.old_keys && h("small", {}, "With the certificates of 2011 only: see Firmware security")].filter(Boolean) : "Off"],
  ["TPM 2.0", vm.tpm_lost ? h("span", { class: "error" }, "Stopped: restart the machine") : vm.settings.tpm ? "On" : "Off"]]);

// ---- Copies ----

export const copyNote = (vm) => vm.settings.tpm && h("p", {}, vm.template
  ? "Each new machine gets its own TPM, empty. If the disk of the template is encrypted with BitLocker, it cannot be unlocked without the recovery key: decrypt it before making the template."
  : "The copy gets its own TPM, empty. If the disk is encrypted with BitLocker, the copy will ask for the recovery key when it starts, and Windows Hello has to be set up again. Have the key at hand, or suspend BitLocker in the original before copying.");
export const restoreNote = (b) => b.tpm && h("p", { class: "muted" }, "The TPM is restored too, so an encrypted disk opens as before. Two machines with the same TPM pass for the same one: keep only one of them.");
export const snapshotNote = (vm) => (vm.settings.tpm ? " The TPM and the UEFI variables go back with them if the snapshot has them." : "");
