// What an installation disc carries, by its name. Without anything of the page, so that it can be tried alone.

/** Systems that install on a machine as "Linux or BSD" proposes it. The first word found gives the name of the machine. The disc of OpenBSD is only called install80.iso, by its version. */
const FREE = /ubuntu|debian|fedora|rocky|almalinux|centos|opensuse|archlinux|alpine|nixos|freebsd|openbsd|netbsd|opnsense|pfsense|truenas|proxmox|kali|mint|gentoo|manjaro|slackware|void|suse|sles|rhel|devuan|omnios|linux|bsd|(?<![a-z])leap(?=-\d)|^install\d\d(?=\.iso$|$)/;
export const known = (disc) => FREE.exec(disc.toLowerCase())?.[0];

/** The GiB of memory that a free system asks for, by the name of its disc. The installers that bring a desktop stop halfway with the 2 of a
 *  server, or never appear, and the live system of GhostBSD does not fit in 4. */
export function room(disc) {
  const n = disc.toLowerCase();
  return n.includes("ghostbsd") ? 6 : /desktop|workstation|linuxmint|gnome|kde|plasma|cinnamon/.test(n) ? 4 : 2;
}

/** The kind of machine for a disc: a guess that can be corrected. Empty if the name does not say it, to ask instead of supposing. */
export function guess(disc) {
  const n = disc.toLowerCase().replace(/\.iso$/, "");
  if (known(n)) return "linux";
  // Drivers, and not a system.
  if (/virtio/.test(n)) return "";
  if (/win.*server|server.{0,3}20\d\d|20\d\d.{0,3}server|server_?eval|win(dows)?[ ._-]?20(16|19|22|25)/.test(n)) return /server.{0,6}20(00|03|08|12)|20(03|08|12).{0,3}server/.test(n) ? "old" : "server";
  if (/win(dows)?[ ._-]?(xp|vista|2000|2003|2008|7)(?!\d)/.test(n)) return "old";
  if (/win(dows)?[ ._-]?(95|98|me|nt)(?![a-z\d])/.test(n)) return "ancient";
  if (/(^|[^a-z])win(dows)?(?![a-z])[ ._-]?([a-z]+[ ._-]){0,3}11(?!\d)/.test(n)) return "win11";
  if (/(^|[^a-z])win(dows)?(?![a-z])[ ._-]?([a-z]+[ ._-]){0,3}(10|8)(?!\d)/.test(n)) return "win10";
  // Those for evaluation say it with the number of their build, which goes first.
  if (/client.{0,40}eval/.test(n)) { const build = Number(/^\d{5}(?=\.)/.exec(n)?.[0]); return build >= 22000 ? "win11" : build ? "win10" : ""; }
  return "";
}
