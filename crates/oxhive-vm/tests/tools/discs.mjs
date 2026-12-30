// Which system the page proposes for each disc, by its name. An unknown one has to be asked, never taken for Linux.
// node crates/oxhive-vm/tests/tools/discs.mjs
import { readFileSync } from "node:fs";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const { guess } = await import(`data:text/javascript,${encodeURIComponent(read("../../ui/discs.js"))}`);
const list = JSON.parse(read("../../src/systems.json"));
const cases = {
  "windows-server-2025": ["26100.1742.240906-0331.ge_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso", "SW_DVD9_Win_Server_STD_CORE_2025_24H2_64Bit_English.iso", "windows-server-2025.iso"],
  "windows-server-2022": ["SERVER_EVAL_x64FRE_en-us.iso", "20348.169.210806-2348.fe_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso", "en-us_windows_server_2022_x64_dvd.iso"],
  "windows-server-2019": ["17763.3650.221105-1748.rs5_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso", "Server2019.iso"],
  "windows-server-2016": ["win2016.iso", "14393.0.160715-1616.rs1_release_SERVER_EVAL_X64FRE_EN-US.ISO"],
  "windows-server-2012-r2": ["windows_server_2012_r2.iso"], "windows-server-2008-r2": ["windows_server_2008_r2.iso"],
  "windows-11": ["Win11_24H2_English_x64.iso", "Win11_25H2_Spanish_x64v2.iso", "26100.1742.240906-0331.ge_release_svc_refresh_CLIENTENTERPRISEEVAL_OEMRET_x64FRE_en-us.iso",
    "26100.1742.240906-0331.ge_release_svc_refresh_CLIENT_ENTERPRISES_OEM_LTSC_EVAL_x64FRE_en-us.iso", "en-us_windows_11_business_editions_x64_dvd.iso", "SW_DVD9_Win_Pro_11_24H2_64BIT_English.iso", "windows 11.iso"],
  "windows-10": ["Win10_22H2_English_x64v1.iso", "Win10_22H2_EnglishInternational_x64.iso", "19045.2006.220908-0225.22h2_release_svc_refresh_CLIENTENTERPRISEEVAL_OEMRET_x64FRE_en-us.iso", "SW_DVD9_Win_Pro_10_22H2_64BIT_English.iso"],
  "windows-10-32": ["Win10_22H2_English_x32v1.iso", "19045.2006.220908-0225.22h2_release_svc_refresh_CLIENTENTERPRISEEVAL_OEMRET_x86FRE_en-us.iso", "SW_DVD9_Win_Pro_10_22H2_32BIT_English.iso"],
  "windows-8.1": ["Win8.1_English_x64.iso"], "windows-8.1-32": ["Win8.1_English_x32.iso"], "windows-7": ["en_windows_7_professional_x64_dvd.iso", "Win7.iso"], "windows-7-32": ["en_windows_7_professional_x86_dvd.iso"],
  "windows-xp": ["windows-xp.iso", "winxp_sp3.iso"], "windows-98": ["win98.iso", "Windows 95.iso"],
  "ubuntu-server": ["ubuntu-26.04-live-server-amd64.iso", "ubuntu-2204-server.iso"], "ubuntu-desktop": ["ubuntu-26.04.1-desktop-amd64.iso", "kubuntu-26.04-desktop-amd64.iso"], "ubuntu-32": ["ubuntu-16.04.7-server-i386.iso", "lubuntu-18.04-alternate-i386.iso"],
  debian: ["debian-13.0.0-amd64-netinst.iso"], "debian-desktop": ["debian-live-13.8.0-amd64-gnome.iso"], "debian-32": ["debian-12.12.0-i386-netinst.iso"], devuan: ["devuan_excalibur_6.1.1_amd64_netinstall.iso"],
  rocky: ["Rocky-10.0-x86_64-minimal.iso"], almalinux: ["AlmaLinux-10.1-x86_64-minimal.iso"], rhel: ["rhel-10.0-x86_64-dvd.iso"], arch: ["archlinux-2026.01.01-x86_64.iso"], proxmox: ["proxmox-ve_9.0-1.iso"],
  opensuse: ["openSUSE-Leap-16.0.iso", "Leap-16.0-online-installer-x86_64.install.iso"], sles: ["SLE-15-SP7-Full-x86_64-GM-Media1.iso", "SLES-16.0-Online-x86_64.iso"],
  alpine: ["alpine-standard-3.23.2-x86_64.iso"], "alpine-32": ["alpine-virt-3.23.2-x86.iso"], "linux-32": ["antiX-23.2_i386-full.iso", "slackware-15.0-i586.iso"], "linux-mint": ["linuxmint-22.3-cinnamon-64bit.iso"],
  "fedora-server": ["Fedora-Server-dvd-x86_64-44-1.7.iso"], "fedora-desktop": ["Fedora-Workstation-Live-44-1.7.x86_64.iso", "Fedora-KDE-Desktop-Live-44-1.7.x86_64.iso"], "linux-desktop": ["pop-os_24.04_amd64_generic_7.iso"],
  ghostbsd: ["GhostBSD-26.3-R15.1p6-XFCE.iso"], opnsense: ["OPNsense-26.7-dvd-amd64.iso"], openbsd: ["install80.iso"], netbsd: ["NetBSD-11.1-amd64.iso"], "netbsd-32": ["NetBSD-10.1-i386.iso"],
  freebsd: ["FreeBSD-14.3-RELEASE-amd64-disc1.iso", "FreeBSD-15.2-RELEASE-amd64-bootonly.iso"], "freebsd-32": ["FreeBSD-14.3-RELEASE-i386-disc1.iso"],
  illumos: ["omnios-r151060.iso"], freedos: ["FD14LIVE.iso"], haiku: ["haiku-r1beta5-x86_64-anyboot.iso"], "haiku-32": ["haiku-r1beta5-x86-anyboot.iso"], "android-x86": ["android-x86_64-9.0-r2.iso"],
  "": ["virtio-win-0.1.302.iso", "virtio-win.iso", "disc.iso", "backup-2019.iso", "CLIENTENTERPRISEEVAL_x64FRE_en-us.iso", "winter-photos-11.iso", "tools-10.iso", "rescue.iso", "install.iso", "reinstall80.iso", "leapfrog.iso"],
};
// By what the disc itself says, because its name is the same for all the processors.
const same = [["install80.iso", ["bios"], "openbsd-32"], ["install80.iso", ["bios", "uefi"], "openbsd"], ["debian-7.0-amd64-netinst.iso", ["bios"], "debian"], ["disc.iso", ["bios"], ""]];
let bad = 0;
const check = (name, wanted, starts) => { const got = guess(name, list, starts); if (got !== wanted) { bad++; console.error(`${name}: ${got || "asks"}, and not ${wanted || "asks"}`); } };
for (const [wanted, names] of Object.entries(cases)) names.forEach((n) => check(n, wanted));
for (const [name, starts, wanted] of same) check(name, wanted, starts);
// What each one is called has to be enough for a guest agent too.
for (const [os, wanted] of [["Debian GNU/Linux 13 (trixie)", "debian"], ["Microsoft Windows 11 Pro", "windows-11"], ["Microsoft Windows Server 2025 Standard", "windows-server-2025"], ["AlmaLinux 10.1", "almalinux"]]) check(os, wanted);
console.log(`${Object.values(cases).flat().length + same.length} discs, ${bad} wrong`);
process.exitCode = bad ? 1 : 0;
