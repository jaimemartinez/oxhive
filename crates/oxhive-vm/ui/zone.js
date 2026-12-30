// The time zone of a node: looked for by a city or a country, with the hour that it is there now.

import { api, capital, field, h, openDialog } from "./lib.js";
import { wall } from "./hours.js";
import { me } from "./users.js";
import { secondStep } from "./passkeys.js";

const MOST = 6, DAY = 86400000;
const simple = (t) => t.normalize("NFD").replace(/\p{M}/gu, "").replace(/ł/g, "l").toLowerCase().replace(/[^\p{L}\p{N}]+/gu, " ").trim();

/** The likeliest first, as [zone, name]. The name says the other city that was asked for. */
export function findZones(all, text) {
  const q = simple(text), begins = (w) => simple(w).startsWith(q), word = (w) => ` ${simple(w)}`.includes(` ${q}`);
  if (!q) return [];
  return [...all, ["UTC", ["UTC", "GMT"], []]].map(([zone, cities, lands], n) => {
    const city = cities.find(begins) ?? cities.find(word), land = lands.some((l) => simple(l) === q);
    if (!city && !land && !lands.some(word) && simple(zone) !== q) return null;
    const name = cities[0], other = city && zone !== "UTC" && !begins(name) && simple(city) !== simple(name);
    return { rank: (city && begins(city) && !other) || land ? 0 : city ? 1 : 2, n, zone, name: other ? `${name} (${city})` : name };
  }).filter(Boolean).sort((a, b) => a.rank - b.rank || a.n - b.n).map((z) => [z.zone, z.name]);
}

/** Minutes until the clock there says that hour, also over the night when it changes. */
export function until(zone, hour, at = Date.now()) {
  const now = wall(zone, at), [a, b] = hour.split(":").map(Number);
  if (!now) return null;
  const straight = (a * 60 + b - now.minutes + 1440) % 1440 || 1440, then = wall(zone, at + straight * 60000);
  const right = straight + now.ahead - then.ahead;
  return right > 0 ? right : right + DAY / 60000;
}
const lasts = (m) => (m < 60 ? `${m} min` : `${Math.floor(m / 60)} h${m % 60 ? ` ${m % 60} min` : ""}`);

/** What happens with the backups that begin at an hour. */
export function follows(from, now, next, at = Date.now()) {
  const a = until(now, from, at), b = until(next, from, at);
  if (a == null || b == null) return `The backups of ${from} will follow the new time.`;
  return a === b ? `The backups of ${from} go on as they are: the next ones in ${lasts(b)}.` : `The backups of ${from} will follow the new time: the next ones in ${lasts(b)}, and not in ${lasts(a)}.`;
}

/** `now` is the zone that the node has. */
export async function zoneDialog(N, now, chosen, again) {
  const [{ default: all }, backups] = await Promise.all([import("./zones.js"), api(`${N.base}/backups`).catch(() => null)]);
  // A version without hours for the backups, or without automatic ones, has nothing to say of them.
  const from = backups?.policy?.every_hours ? backups.hours?.from : null, second = secondStep(me()), here = wall(now), list = h("div", { class: "zones", role: "radiogroup", "aria-label": "Places" }), note = h("p", { role: "status" });
  let picked = null, change = null, asked = 0;
  const same = (a, b) => a === b || [a, b].every((z) => z === "UTC" || z === "Etc/UTC");
  const body = (zone) => ({ thing: "time", points: ["time.zone"], zone });
  const pick = async (zone) => {
    const mine = ++asked;
    [picked, change] = [zone, null];
    dialog.ok.disabled = true;
    dialog.error.textContent = "";
    note.textContent = !zone ? "" : same(zone, now) ? "The node has this time zone already. It is written down that somebody chose it." : from ? follows(from, now, zone) : "";
    if (!zone) return;
    try {
      const c = await api(`${N.base}/setup/show`, { method: "POST", body: body(zone) });
      if (mine !== asked) return;
      // Only what this window says that it does.
      if (c.steps?.length !== 1 || c.steps[0].kind !== "zone" || !same(c.steps[0].after, zone)) throw new Error("This page does not understand the change. Do it from the page of that node");
      change = c;
      dialog.ok.disabled = false;
    } catch (e) { if (mine === asked) dialog.error.textContent = e.message; }
  };
  const row = ([zone, name]) => {
    const w = wall(zone), more = [zone !== name && zone, zone !== "UTC" && w?.far, w && `now ${w.text}`].filter(Boolean).join(", ");
    return h("label", { class: "check" }, h("input", { type: "radio", name: "zone", value: zone, checked: picked === zone, onchange: () => pick(zone) }), h("span", {}, name, h("small", {}, capital(more))));
  };
  const show = () => {
    const text = search.querySelector("input").value, found = findZones(all, text), first = found.slice(0, MOST);
    const named = (z) => [z, all.find((x) => x[0] === z)?.[1][0] ?? z], usual = [...new Set([chosen, now === "Etc/UTC" ? "UTC" : now, "UTC"].filter(Boolean))].map(named);
    const rows = text.trim() ? first : usual;
    list.replaceChildren(...(rows.length ? rows.map(row) : [h("p", {}, "Not found. Try a larger city nearby, or the country")]), ...(found.length > MOST ? [h("p", { class: "muted" }, `${found.length - MOST} more: write more of the name.`)] : []));
    // Whoever writes looks for another one, so the one before does not go on by itself.
    if (picked && !rows.some(([z]) => z === picked)) pick(null);
  };
  const search = field("City or country", "place", { required: false, autocomplete: "off", spellcheck: false, oninput: () => show(), onkeydown: (e) => { if (e.key === "Enter" && !change) e.preventDefault(); } });
  const dialog = openDialog("Time zone of this node", [
    h("p", {}, `Now: ${same(now, "UTC") ? "UTC" : now}${here ? `, ${here.text}` : ""}. The hours of the automatic backups follow it. The machines keep their own, and each scheduled rule the one that was chosen for it.`),
    search, h("div", { class: "group" }, h("strong", {}, "Places"), list), note,
    h("p", { class: "muted" }, "This page shows all the other hours by the clock of your computer. No machine stops."), second.fields,
  ], "Change the time zone", async (f) => {
    if (!change) throw new Error("Choose a place");
    try { await api(`${N.base}/setup/make`, { method: "POST", body: { ...body(picked), sum: change.sum, proof: await second.prove(f) } }); } finally { await again(); }
  });
  dialog.ok.disabled = true;
  show();
  search.querySelector("input").focus();
}
