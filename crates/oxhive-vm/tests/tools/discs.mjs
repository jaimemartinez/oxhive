// What a new machine proposes for each disc, by its name. An unknown one has to be asked, never taken for Linux.
// node crates/oxhive-vm/tests/tools/discs.mjs
import { readFileSync } from "node:fs";

const code = readFileSync(new URL("../../ui/discs.js", import.meta.url), "utf8");
const { guess, known, room } = await import(`data:text/javascript,${encodeURIComponent(code)}`);
const cases = {
  server: ["26100.1742.240906-0331.ge_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso", "17763.3650.221105-1748.rs5_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso", "SERVER_EVAL_x64FRE_en-us.iso",
    "en-us_windows_server_2022_x64_dvd.iso", "SW_DVD9_Win_Server_STD_CORE_2025_24H2_64Bit_English.iso", "windows-server-2025.iso", "Server2019.iso", "win2016.iso"],
  win11: ["Win11_24H2_English_x64.iso", "Win11_25H2_Spanish_x64v2.iso", "26100.1742.240906-0331.ge_release_svc_refresh_CLIENTENTERPRISEEVAL_OEMRET_x64FRE_en-us.iso",
    "26100.1742.240906-0331.ge_release_svc_refresh_CLIENT_ENTERPRISES_OEM_LTSC_EVAL_x64FRE_en-us.iso", "en-us_windows_11_business_editions_x64_dvd.iso", "SW_DVD9_Win_Pro_11_24H2_64BIT_English.iso", "windows 11.iso"],
  win10: ["Win10_22H2_English_x64v1.iso", "Win10_22H2_EnglishInternational_x64.iso", "19045.2006.220908-0225.22h2_release_svc_refresh_CLIENTENTERPRISEEVAL_OEMRET_x64FRE_en-us.iso", "Win8.1_English_x64.iso", "SW_DVD9_Win_Pro_10_22H2_64BIT_English.iso"],
  old: ["en_windows_7_professional_x64_dvd.iso", "Win7.iso", "windows-xp.iso", "windows_server_2008_r2.iso", "windows_server_2012_r2.iso"],
  ancient: ["win98.iso", "Windows 95.iso"],
  linux: ["ubuntu-26.04-live-server-amd64.iso", "ubuntu-2204-server.iso", "debian-13.0.0-amd64-netinst.iso", "Rocky-10.0-x86_64-minimal.iso", "FreeBSD-14.3-RELEASE-amd64-disc1.iso", "archlinux-2026.01.01-x86_64.iso", "openSUSE-Leap-16.0.iso", "rhel-10.0-x86_64-dvd.iso", "proxmox-ve_9.0-1.iso",
    "install80.iso", "devuan_excalibur_6.1.1_amd64_netinstall.iso", "Leap-16.0-online-installer-x86_64.install.iso", "omnios-r151060.iso"],
  "": ["virtio-win-0.1.302.iso", "virtio-win.iso", "disc.iso", "backup-2019.iso", "CLIENTENTERPRISEEVAL_x64FRE_en-us.iso", "winter-photos-11.iso", "tools-10.iso", "rescue.iso", "install.iso", "reinstall80.iso", "leapfrog.iso"],
};
let bad = 0;
for (const [wanted, names] of Object.entries(cases)) for (const name of names) {
  const got = guess(name);
  if (got !== wanted) { bad++; console.error(`${name}: ${got || "asks"}, and not ${wanted || "asks"}`); }
}
if (known("ubuntu-26.04-live-server-amd64.iso") !== "ubuntu" || known("Win11.iso")) { bad++; console.error("the name of the machine"); }
for (const [wanted, names] of [[6, ["GhostBSD-26.3-R15.1p6-XFCE.iso"]], [4, ["ubuntu-26.04.1-desktop-amd64.iso", "Fedora-Workstation-Live-44-1.7.x86_64.iso", "Fedora-KDE-Desktop-Live-44-1.7.x86_64.iso", "linuxmint-22.3-cinnamon-64bit.iso", "debian-live-13.8.0-amd64-gnome.iso"]],
  [2, ["", "ubuntu-26.04.1-live-server-amd64.iso", "debian-13.8.0-amd64-netinst.iso", "archlinux-x86_64.iso", "FreeBSD-15.2-RELEASE-amd64-disc1.iso"]]]) for (const name of names) {
  if (room(name) !== wanted) { bad++; console.error(`${name}: ${room(name)} GiB, and not ${wanted}`); }
}
console.log(`${Object.values(cases).flat().length} discs, ${bad} wrong`);
process.exitCode = bad ? 1 : 0;
