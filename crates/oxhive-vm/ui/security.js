// Secure Boot and TPM: fields, the Windows 11 preset and what their changes and copies imply.

import { field, h, openDialog, run, select } from "./lib.js";

const muted = (text) => h("p", { class: "muted" }, text);
const onOff = (label, name, on, missing) => {
  const el = select(label, name, [["", "Off"], ["on", "On"]], on ? "on" : "");
  // One that is already on can always be turned off.
  if (missing && !on) el.querySelector("select").disabled = true;
  return el;
};
/** Why this node cannot provide something, once each. */
const reasons = (support) => [support.secure_boot_missing, support.tpm_missing].filter(Boolean).map(muted);

/** For the settings of a machine that has never started; afterwards they have their own dialog. */
export function securityFields(s, support, fixed) {
  if (fixed) return muted(`Secure Boot is ${s.secure_boot ? "on" : "off"} and the TPM is ${s.tpm ? "on" : "off"}. The system is already installed, so they are changed separately, in "Firmware security".`);
  return [onOff("Secure Boot", "secure_boot", s?.secure_boot, support.secure_boot_missing), onOff("TPM 2.0", "tpm", s?.tpm, support.tpm_missing), ...reasons(support)];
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

// ---- Presets ----

const PRESETS = {
  "": { cores: 2, memory: 2048, size: 32, bus: "virtio" },
  // Its installer has no VirtIO drivers and refuses less than this.
  win11: { cores: 4, memory: 8192, size: 80, bus: "sata", firmware: "uefi", secure_boot: "on", tpm: "on" },
};

export function presetField(node) {
  const el = select("System", "preset", [["", "Linux or other"], ["win11", "Windows 11"]], "");
  const note = h("div", { hidden: true });
  const choice = el.querySelector("select");
  choice.addEventListener("change", () => {
    const form = choice.form, values = { ...PRESETS[choice.value] };
    if (!node.uefi_supported) delete values.firmware;
    if (!values.secure_boot) Object.assign(values, { secure_boot: "", tpm: "" });
    for (const [name, value] of Object.entries(values)) if (!form.elements[name].disabled) form.elements[name].value = value;
    form.elements.firmware.dispatchEvent(new Event("change"));
    const { secure_boot_missing: boot, tpm_missing: tpm } = node.security;
    note.hidden = choice.value !== "win11";
    note.replaceChildren(boot || tpm ? h("p", { class: "error" }, `The Windows 11 installer will refuse this machine: this node cannot provide ${[boot && "Secure Boot", tpm && "a TPM"].filter(Boolean).join(" or ")}. The reasons are under Startup.`) : "",
      muted("Choose the Windows ISO below and press a key in the console when it asks to boot from it. Windows has no driver for the network card: when it asks for a network, shut down, change the ISO for the one with the VirtIO drivers and install the driver from there."));
  });
  return [el, note];
}

// ---- After the installation ----

export const editSecurity = (vm, node) => {
  const s = vm.settings;
  return openDialog(`Firmware security of ${s.name}`, [
    onOff("Secure Boot", "secure_boot", s.secure_boot, node.security.secure_boot_missing),
    onOff("TPM 2.0", "tpm", s.tpm, node.security.tpm_missing), ...reasons(node.security),
    h("p", {}, "If the system encrypts its disk with BitLocker or similar, it will ask for the recovery key after either change. Have it at hand, or suspend the encryption first from inside the machine."),
    muted("Changing Secure Boot resets the UEFI variables, including the boot order; with it on, a system that is not signed does not start. Turning the TPM off keeps what it stores, in case it is turned on again."),
    field(`Type ${s.name} to confirm`, "confirm", { autocomplete: "off" }),
  ], "Change", async (f) => {
    if (f.get("confirm") !== s.name) throw new Error("The name does not match");
    const read = (name) => (f.has(name) ? f.get(name) === "on" : s[name]);
    await run(`/vms/${vm.id}/security`, { method: "PUT", body: { secure_boot: read("secure_boot"), tpm: read("tpm") } });
  }, { danger: true });
};

/** Rows for the hardware panel. */
export const securityLines = (vm) => (vm.settings.firmware !== "uefi" ? [] : [
  ["Secure Boot", vm.settings.secure_boot ? "On" : "Off"],
  ["TPM 2.0", vm.tpm_lost ? h("span", { class: "error" }, "Stopped: restart the machine") : vm.settings.tpm ? "On" : "Off"]]);

// ---- Copies ----

export const copyNote = (vm) => vm.settings.tpm && h("p", {}, vm.template
  ? "Each new machine gets its own TPM, empty. If the disk of the template is encrypted with BitLocker, it cannot be unlocked without the recovery key: decrypt it before making the template."
  : "The copy gets its own TPM, empty. If the disk is encrypted with BitLocker, the copy will ask for the recovery key when it starts, and Windows Hello has to be set up again. Have the key at hand, or suspend BitLocker in the original before copying.");
export const restoreNote = (b) => b.tpm && h("p", { class: "muted" }, "The TPM is restored too, so an encrypted disk opens as before. Two machines with the same TPM pass for the same one: keep only one of them.");
export const snapshotNote = (vm) => (vm.settings.tpm ? " The TPM and the UEFI variables go back with them if the snapshot has them." : "");
