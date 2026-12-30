// The mark of the system that a machine has inside, to find it at a glance. They are drawn by us on a grid of 16 x 16, with few lines, so that
// they are read as small as a letter. The names of the systems, and what their marks remind of, belong to whoever makes them.

import { icon, save, saved, svg } from "./lib.js";

const LETTERS = {
  A: "M5 11.5l3-7 3 7M6.2 9.3h3.6", C: "M10.8 5.7a3.4 3.4 0 100 4.6", D: "M5.8 4.5h1.8c2.2 0 3.4 1.5 3.4 3.5s-1.2 3.5-3.4 3.5H5.8z", G: "M10.8 5.6a3.4 3.4 0 10.6 2.7H8.6",
  I: "M8 4.5v7", K: "M6 4.5v7M10.6 4.5L6 8.7M7.6 7.4l3 4.1", M: "M4.8 11.5v-7L8 9l3.2-4.5v7", N: "M5.4 11.5v-7l5.2 7v-7", O: "M8 4.6a3.4 3.4 0 100 6.8 3.4 3.4 0 000-6.8z",
  P: "M6 11.5v-7h2.4a2.1 2.1 0 010 4.2H6", R: "M5.8 11.5v-7h2.6a2 2 0 010 4H5.8M8.6 8.5l2 3", S: "M10.4 5.6C9.8 4.7 9 4.4 8 4.4c-1.4 0-2.4.7-2.4 1.7 0 2.5 5 1.2 5 3.8 0 1-1 1.7-2.5 1.7-1.2 0-2.1-.4-2.7-1.3",
  T: "M5 4.6h6M8 4.6v6.9", V: "M5 4.5l3 7 3-7",
};
const DOT = (x, y, r) => `M${x - r} ${y}a${r} ${r} 0 10${2 * r} 0 ${r} ${r} 0 10-${2 * r} 0z`;
/** `fill` and `line` are drawn as they are; a `letter` goes on a tile. Every colour is read on white and on black. */
const MARKS = {
  windows: { name: "Windows", color: "#0f85d6", fill: "M2 2h5.6v5.6H2zM8.4 2H14v5.6H8.4zM2 8.4h5.6V14H2zM8.4 8.4H14V14H8.4z" },
  android: { name: "Android", color: "#2f9e5c", fill: `M1.8 12a6.2 6.2 0 0112.4 0z${DOT(5.4, 9.4, .8)}${DOT(10.6, 9.4, .8)}`, line: "M4.6 6.6L3.4 4.4M11.4 6.6l1.2-2.2" },
  ubuntu: { name: "Ubuntu", color: "#e2511d", line: DOT(8, 8, 3.7), fill: DOT(2.2, 8, 1.6) + DOT(10.9, 2.9, 1.6) + DOT(10.9, 13.1, 1.6) },
  debian: { name: "Debian", color: "#d8235f", line: "M9.2 9c-1.7.4-2.4-1.4-1-2.3 2-1.1 4.2.9 3.3 3.1-1.2 2.7-5.2 2.6-6.6-.2C3.3 6.2 5.6 2.4 9.3 2.5c2 .1 3.4 1 4.2 2.4" },
  devuan: { name: "Devuan", color: "#7d80a0", letter: "D" },
  fedora: { name: "Fedora", color: "#4b82cd", line: `${DOT(8, 8, 6.2)}M10.4 5.2C9 4.4 7.7 5.2 7.7 6.7v5M5.8 8.2h3.8` },
  redhat: { name: "Red Hat", color: "#e0251b", fill: "M4.6 8.6C4.9 6.4 5.4 4.6 6.2 4.2c.7-.3 1.4.3 2.2.3.9 0 1.6-.6 2.3-.2.8.5 1.2 2.6 1.4 4.3 0 .9-1.8 1.4-3.7 1.4s-3.8-.6-3.8-1.4zM3.6 8.1C2.2 8.5 1.3 9 1.3 9.7c0 1.5 3.4 3 7 3s6.4-1 6.4-2.4c0-.7-.7-1.3-1.7-1.7.1 1.6-2.2 2.3-4.7 2.3-2.7 0-4.9-1-4.7-2.8z" },
  alma: { name: "AlmaLinux", color: "#3f8fbf", letter: "A" },
  rocky: { name: "Rocky Linux", color: "#0f9a6c", letter: "R" },
  centos: { name: "CentOS", color: "#a14f8c", letter: "C" },
  oracle: { name: "Oracle Linux", color: "#cf4a37", letter: "O" },
  suse: { name: "SUSE", color: "#4b962a", letter: "S" },
  alpine: { name: "Alpine", color: "#2f86b5", line: "M1.4 12.2l4.9-7.8 4.4 7M9 8.6l1.7-2.5 3.9 6.1" },
  arch: { name: "Arch Linux", color: "#1b8fca", fill: "M8 1.5C7 4.6 4.6 9.6 1.8 14c1.6-1 3-1.7 4.3-1.9C6 10.2 6.9 8.8 8 8.8s2 1.4 1.9 3.3c1.3.2 2.7.9 4.3 1.9C11.4 9.6 9 4.6 8 1.5z" },
  gentoo: { name: "Gentoo", color: "#7f73c2", letter: "G" },
  nixos: { name: "NixOS", color: "#5c88d0", line: "M8 1.8v12.4M2.6 4.9l10.8 6.2M13.4 4.9L2.6 11.1" },
  slackware: { name: "Slackware", color: "#5f6fb5", letter: "S" },
  void: { name: "Void", color: "#4b8a63", letter: "V" },
  mint: { name: "Linux Mint", color: "#4f9a45", letter: "M" },
  kali: { name: "Kali", color: "#3a7fc4", letter: "K" },
  proxmox: { name: "Proxmox VE", color: "#d9660f", line: "M3 3.4l10 9.2M13 3.4L3 12.6" },
  truenas: { name: "TrueNAS", color: "#1d8ec0", letter: "T" },
  linux: { name: "Linux", fill: `M8 1.4c-2 0-2.9 1.5-2.9 3.3 0 1.7-.2 2.5-1.2 4C2.9 10.2 2.6 11.5 3 12.6c.5 1.4 2.7 2 5 2s4.5-.6 5-2c.4-1.1.1-2.4-.9-3.9-1-1.5-1.2-2.3-1.2-4 0-1.8-.9-3.3-2.9-3.3zM8 7.2c-1.5 0-2.7 1.9-2.7 3.7S6.5 13.3 8 13.3s2.7-.6 2.7-2.4S9.5 7.2 8 7.2z${DOT(6.9, 4.4, .7)}${DOT(9.1, 4.4, .7)}` },
  freebsd: { name: "FreeBSD", color: "#cf3f39", fill: `${DOT(8, 9, 5.3)}M2.1 2.5c1.5-.6 3.2 0 4.2.9L3 6.4C2 5.2 1.6 3.5 2.1 2.5zM13.9 2.5c-1.5-.6-3.2 0-4.2.9L13 6.4c1-1.2 1.4-2.9.9-3.9z` },
  ghostbsd: { name: "GhostBSD", color: "#4d85c0", letter: "G" },
  opnsense: { name: "OPNsense", color: "#d9660f", letter: "O" },
  pfsense: { name: "pfSense", color: "#4a72c4", letter: "P" },
  openbsd: { name: "OpenBSD", color: "#ab7f00", fill: `${DOT(8, 8.2, 4.3)}${DOT(9.8, 7, .9)}`, line: "M8 3.6V1.8M4.7 5L3.4 3.7M11.3 5l1.3-1.3M3.4 8.2H1.6M4.7 11.5l-1.3 1.3M8 12.8v1.8M11.3 11.5l1.3 1.3M14.4 6.4l-1.9 1.8 1.9 1.8" },
  netbsd: { name: "NetBSD", color: "#dd6b10", fill: "M3.2 2.6C6 1.4 9 4.4 14 2.8c-1.4 2.3-1.3 4.3-.6 6.3-4 1.5-6.3-1.3-8.7-.4z", line: "M2 2l4 12.4" },
  dragonfly: { name: "DragonFly BSD", color: "#b85a2b", line: "M8 2.5v11.5M8 5.2L1.8 3.8M8 5.2l6.2-1.4M8 7.2l-5.4 1.6M8 7.2l5.4 1.6" },
  haiku: { name: "Haiku", color: "#4a953c", fill: "M13.8 2.2C7 2.4 2.6 5.6 3 11.4c5.8.9 10.4-2.2 10.8-9.2z", line: "M2 14.2C4 10.5 6.5 8 9.5 6" },
  illumos: { name: "illumos", color: "#d2591f", letter: "I" },
  dos: { name: "DOS", line: "M2.6 4.2L6.4 8l-3.8 3.8M8.4 12h5" },
};

/** What a system calls itself, as its agent says it, as the list of systems writes it or as its disc is called. The first that is there counts. */
const CALLED = [
  ["android", /android/], ["proxmox", /proxmox/], ["truenas", /truenas|freenas/], ["opnsense", /opnsense/], ["pfsense", /pfsense/], ["ghostbsd", /ghostbsd/], ["freebsd", /freebsd/], ["openbsd", /openbsd/], ["netbsd", /netbsd/],
  ["dragonfly", /dragonfly/], ["haiku", /haiku/], ["illumos", /illumos|omnios|openindiana|smartos/], ["ubuntu", /ubuntu/], ["mint", /linux[ ._-]?mint/], ["devuan", /devuan/], ["debian", /debian/], ["fedora", /fedora/], ["alma", /alma[ ._-]?linux/],
  ["rocky", /rocky/], ["centos", /centos/], ["oracle", /oracle/], ["redhat", /red ?hat|\brhel/], ["suse", /suse|\bsles?\b/], ["alpine", /alpine/], ["arch", /arch[ ._-]?linux|^arch\b/], ["gentoo", /gentoo/], ["nixos", /nixos/],
  ["slackware", /slackware/], ["void", /\bvoid\b/], ["kali", /\bkali\b/], ["dos", /\b(free|ms-?)?dos\b/], ["windows", /windows|^win(dows)?[ ._-]?(\d|server|xp|vista)/], ["linux", /linux|gnu/],
];
/** The one of a name, or nothing. The disc with the drivers for Windows is not a system. */
export function calledSo(name) {
  const n = (name ?? "").toLowerCase();
  return /virtio/.test(n) ? undefined : CALLED.find(([, is]) => is.test(n))?.[0];
}

/** What each one said the last time, by what tells the machine from any other: when it is off it says nothing, and it is still the same system. */
const told = new Map(Object.entries((() => { try { return JSON.parse(saved("inside", "{}")); } catch { return {}; } })()));
function remember(key, mark) {
  if (told.get(key) === mark) return;
  told.set(key, mark);
  save("inside", JSON.stringify(Object.fromEntries([...told].slice(-2000))));
}

/** What a person chose counts first, then what the system says, and at the end the disc that it starts from. */
export function insideOf(vm) {
  const s = vm.settings, id = vm.identity ?? vm.key, chosen = calledSo(s.os), says = calledSo(vm.agent?.os);
  if (chosen && chosen !== "linux") return chosen;
  if (says) remember(id, says);
  const windows = s.system === "windows" && "windows", heard = says ?? told.get(id);
  return heard ?? (s.system === "android" ? "android" : windows || chosen || calledSo(s.iso)) ?? null;
}
export const markName = (mark) => MARKS[mark]?.name ?? "";

export function drawMark(mark) {
  const m = MARKS[mark];
  if (!m) return icon("vm");
  const path = (d, kind) => d && svg("path", { d, class: kind });
  return svg("svg", { viewBox: "0 0 16 16", class: "os", "aria-hidden": "true", ...(m.color && { color: m.color }) },
    ...[m.letter && svg("rect", { x: 1.2, y: 1.2, width: 13.6, height: 13.6, rx: 3.4, class: "tile" }), path(m.fill, "full"), path(m.line, "line"), path(LETTERS[m.letter], "letter")].filter(Boolean));
}
/** For a machine. Without knowing which system it has, a screen. */
export const osMark = (vm) => drawMark(insideOf(vm));
