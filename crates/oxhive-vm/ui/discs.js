// What an installation disc carries, by its name. Without anything of the page, so that it can be tried alone.

/** The id of the system of a disc, or of what a guest agent says that it is: a guess that can be corrected. `list` is `GET /systems`,
 *  and `starts`, with which firmware the disc says that it starts. Empty if the name does not say it, to ask instead of supposing. */
export function guess(name, list, starts) {
  const n = name.toLowerCase().replace(/\.iso$/, "");
  // Drivers, and not a system.
  if (/virtio/.test(n)) return "";
  // The numbers of the versions of Windows are in the names of others too.
  const find = (some) => list.find((r) => r.disc && some(r) && new RegExp(r.disc).test(n))?.id, small = (r) => r.id.endsWith("-32"), windows = (r) => r.id.startsWith("windows");
  const id = find(small) ?? find((r) => !windows(r)) ?? find(windows) ?? "";
  // The discs of some have the same name for all the processors.
  return starts && !starts.includes("uefi") && !n.includes("64") && list.some((r) => r.id === `${id}-32`) ? `${id}-32` : id;
}
