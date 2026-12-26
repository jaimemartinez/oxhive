// The hour in another place. The page shows its hours by the clock of the computer where it is open, and what a node does at an hour of its own is said with both.

const two = (n) => String(n).padStart(2, "0");

/** The clock on the wall there, as minutes of its day and as what it is ahead of UTC. Null if this browser does not know that zone. */
export function wall(zone, at = Date.now()) {
  try {
    const p = Object.fromEntries(new Intl.DateTimeFormat("en", { timeZone: zone, hourCycle: "h23", year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric" }).formatToParts(at).map((x) => [x.type, Number(x.value)]));
    const ahead = Date.UTC(p.year, p.month - 1, p.day, p.hour, p.minute) / 60000 - Math.floor(at / 60000), far = Math.abs(ahead), sign = ahead < 0 ? "\u2212" : "+";
    return { minutes: p.hour * 60 + p.minute, text: `${two(p.hour)}:${two(p.minute)}`, ahead, far: `UTC${ahead ? `${sign}${Math.floor(far / 60)}${far % 60 ? `:${two(far % 60)}` : ""}` : ""}` };
  } catch { return null; }
}

const day = (zone, at) => new Date(at).toLocaleDateString("en", { timeZone: zone, weekday: "short", day: "numeric", month: "short" });

/** If the clock there does not say the same as the one here at that moment. Not known is not the same. */
export const apart = (zone, seconds = Date.now() / 1000) => wall(zone, seconds * 1000)?.ahead !== wall(undefined, seconds * 1000).ahead;

/** "Sat, Dec 26, 02:00 on the node (09:00 here)", with the day here if it is another, and without the place if both clocks say the same. */
export function bothHours(seconds, zone, place = "on the node") {
  const at = seconds * 1000, there = wall(zone, at), here = wall(undefined, at), mine = day(undefined, at);
  if (!there) return `${mine}, ${here.text} here`;
  const its = day(zone, at);
  return there.ahead === here.ahead ? `${its}, ${there.text}` : `${its}, ${there.text} ${place} (${its === mine ? "" : `${mine}, `}${here.text} here)`;
}
