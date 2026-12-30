// What the original of a new machine had: one list, with the part of each module.

import { api, attempt, btn, h } from "./lib.js";
import { can } from "./users.js";

/** By module: what its part is, and why it is or is not in the new machine. */
const PARTS = {
  protection: (p) => [h("p", {}, p.lost ? `Its own rules for backups and snapshots, which are not in this one: ${p.lost}. The general ones count until you set others.` : "Its own rules for backups and snapshots. This one has them already, because without them it could be less protected."),
    p.says.length > 0 && h("ul", {}, p.says.map((x) => h("li", {}, x)))],
};

export const hadNotes = (vm) => (!vm.had ? [] : [h("li", {}, h("p", {}, "What the original had"), ...vm.had.flatMap((p) => PARTS[p.module]?.(p) ?? []),
  can("administrator", "vm-configure", vm.id) && h("div", { class: "tools" }, btn("Do not show it again", () => attempt(api(`${vm.url}/had`, { method: "DELETE" })))))]);
