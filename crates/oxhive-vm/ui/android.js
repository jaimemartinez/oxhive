// What is of Android and of no other system: how it is made, and the hands that a phone has instead of a keyboard.

import { btn, h, select } from "./lib.js";

export const isAndroid = (vm) => vm?.settings.system === "android";
/** What an ordinary home gets: its screen is drawn by the processors, and four of them keep it moving. */
export const ANDROID = { cores: 4, memory_mib: 4096, disk_gib: 16, bus: "virtio", card: "virtio", video: "virtio", pointer: "tablet", tools: true, sound: true, firmware: "uefi" };

export const shapeField = () => select("Screen", "shape", [["tablet", "Tablet, 1280 × 720"], ["phone", "Phone, 720 × 1280"], ["computer", "Computer, 1920 × 1080"]], "tablet");

export const armField = () => h("label", { class: "check" }, h("input", { type: "checkbox", name: "translator", value: "1" }), h("span", {}, "Also run applications for ARM (experimental)"));

/** What is asked for with it: it speaks the language and has the hour of whoever makes it. */
export const readAndroid = (f) => ({ shape: f.get("shape"), language: navigator.language, timezone: Intl.DateTimeFormat().resolvedOptions().timeZone, arm: Boolean(f.get("translator")) });

/** What to know before it is made. */
export const androidHints = (node, arm) => [
  `The first one on this node downloads ${node.android.name}, 1.1 GiB, from its authors, and takes up 2.3 GiB more in Images. The next ones use it.`,
  "It is LineageOS for virtual machines, made only of free parts: it has no Google Play and no Google services.",
  arm ? "Digitalis, a free translator, is put in its system: applications that only have code for ARM run on it more slowly, and some may not. It cannot be added or taken away later." : "Applications that only have code for ARM do not run on it.",
];
/** For a disc or an image that somebody brings. */
export const androidDisc = (name) => /android|lineage|bliss/i.test(name) && (/arm64|aarch64/i.test(name)
  ? "This looks like an Android for ARM, and this node would translate every instruction of it. The one in \"Install from\", Android, is made for its processor and goes many times faster."
  : "To have an Android without installing it, choose Android in \"Install from\".");

const BUTTONS = [["back", "Back", "◁", "Esc"], ["home", "Home", "○", "Alt+H"], ["recent", "Recent applications", "□", "Alt+S"], ["turn", "Turn the screen", "⟳"]];
/** The button that a key is, or nothing. */
export const buttonOf = (e) => (e.ctrlKey || e.metaKey || e.shiftKey || e.getModifierState?.("AltGraph") ? null : e.altKey ? { KeyH: "home", KeyS: "recent", KeyB: "back" }[e.code] ?? null : e.key === "Escape" ? "back" : null);
/** `press(name)` for those of Android and `turn()` for ours. */
export function phoneButtons(press, turn) {
  return h("div", { class: "phone-keys", role: "toolbar", "aria-label": "Buttons of Android", hidden: true }, BUTTONS.map(([id, label, sign, key]) =>
    btn(sign, () => (id === "turn" ? turn() : press(id)), "square", { "aria-label": label, title: key ? `${label} (${key})` : label })));
}

/** Where a point of the screen as it is seen is in its picture, which always comes from the same side. Both from 0 to 1. */
export const unturned = (x, y, turned) => [[x, y], [1 - y, x], [1 - x, 1 - y], [y, 1 - x]][turned];
/** How the picture is put so that it is seen upright: `w` and `h` are its own. */
export const upright = (w, h, turned) => ["", `translate(0px, ${w}px) rotate(-90deg)`, `translate(${w}px, ${h}px) rotate(180deg)`, `translate(${h}px, 0px) rotate(90deg)`][turned];

/** When something was done, in whole milliseconds of the clock of the page. Some browsers say it of another clock, and then it is `now`. */
export const whenOf = (e, now) => Math.floor(e.timeStamp <= now + 1 && e.timeStamp > now - 5000 ? Math.min(e.timeStamp, now) : now);
/** What the fingers did since it was last told: no two within 8 ms, but always the last one, and not more than 16. Before the last 16 it does not matter for their speed. */
export function moments() {
  let all = [], told = -8;
  return {
    add(t, fingers) {
      const last = all.at(-1);
      // With as many fingers as before, it is only a movement.
      if (last?.[1].length === fingers.length && t - (all.at(-2)?.[0] ?? told) < 8) all.pop();
      all.push([t, fingers]);
      if (all.length > 16) all.shift();
    },
    take(timed) {
      const out = timed ? all : all.slice(-1);
      if (all.length) told = all.at(-1)[0];
      all = [];
      return out;
    },
  };
}

/** A file of its downloads, asked for piece by piece: what nobody reads in time is lost, and then it is asked for again. `ask(at)` asks, and `went(part)` tells how it goes. */
export function taking(ask, went = () => {}, patience = 1500) {
  let parts = [], at = 0, tries = 0, timer, ok, no;
  const all = new Promise((a, b) => { ok = a; no = b; });
  const next = () => { clearTimeout(timer); timer = setTimeout(() => (++tries > 12 ? no(new Error("The machine does not give the file")) : next()), patience); ask(at); };
  const stop = (why) => { clearTimeout(timer); no(new Error(why)); };
  next();
  return {
    all, stop,
    piece(b) {
      const v = new DataView(b.buffer, b.byteOffset), size = Number(v.getBigUint64(1, true)), from = Number(v.getBigUint64(9, true)), data = b.slice(17);
      if (from !== at) return;
      if (size > 2 ** 31) return stop("It is larger than 2 GiB. Take it out through the network");
      if (!data.length && at < size) return stop("The file changed while it was read");
      parts.push(data);
      at += data.length;
      tries = 0;
      went(size ? at / size : 1);
      if (at < size) return next();
      clearTimeout(timer);
      ok(new Blob(parts));
    },
  };
}
