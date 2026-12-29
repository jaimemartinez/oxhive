// Where a finger falls in a screen that is turned, and what a key writes in a machine that takes characters.
// node crates/oxhive-vm/tests/tools/phone.mjs
import { readFileSync } from "node:fs";
const load = async (name, cut = "") => import(`data:text/javascript;base64,${Buffer.from(readFileSync(new URL(`../../ui/${name}`, import.meta.url), "utf8").replace(cut, "")).toString("base64")}`);
const { buttonOf, taking, unturned, upright } = await load("android.js", /^import .*$/m), { writes } = await load("screen-text.js");
let done = 0, bad = 0;
const check = (what, got, want) => { done++; if (JSON.stringify(got) !== JSON.stringify(want)) { bad++; console.log(`${what}: ${JSON.stringify(got)}, and not ${JSON.stringify(want)}`); } };

/** Puts a point of the picture where the page shows it, following the transform as a browser would. */
function shown(x, y, w, h, turned) {
  let p = [x * w, y * h];
  const m = /^(?:translate\((.+)px, (.+)px\) rotate\((.+)deg\))?$/.exec(upright(w, h, turned));
  if (m[1] !== undefined) {
    const a = (Number(m[3]) * Math.PI) / 180;
    p = [p[0] * Math.cos(a) - p[1] * Math.sin(a) + Number(m[1]), p[0] * Math.sin(a) + p[1] * Math.cos(a) + Number(m[2])];
  }
  const [sw, sh] = turned % 2 ? [h, w] : [w, h];
  return [p[0] / sw, p[1] / sh];
}
for (const turned of [0, 1, 2, 3]) for (const [x, y] of [[0.1, 0.2], [0.9, 0.3], [0, 1]]) {
  check(`turned ${turned}`, unturned(...shown(x, y, 1280, 720, turned), turned).map((v) => Math.round(v * 1e6) / 1e6), [x, y]);
}

const key = (k, code = "", more = {}) => ({ key: k, code, getModifierState: () => Boolean(more.AltGraph), ...more });
const type = (id, ...keys) => { const w = writes(); return keys.map((k) => w(k, id)); };
check("letters", type("us", key("a"), key("Ñ"), key("€"), key("😀")), ["a", "Ñ", "€", "😀"]);
check("an accent", type("es", key("Dead", "Quote"), key("a"), key("a")), ["", "á", "a"]);
check("dots", type("es", key("Dead", "Quote", { shiftKey: true }), key("u")), ["", "ü"]);
check("alone", type("es", key("Dead", "Quote"), key(" ")), ["", "´"]);
check("with what does not take it", type("es", key("Dead", "Quote"), key("x")), ["", "´x"]);
check("with AltGr", type("pt", key("Dead", "BracketLeft", { AltGraph: true, ctrlKey: true, altKey: true }), key("e")), ["", "ë"]);
check("those that do not write", type("es", key("Enter"), key("a", "KeyA", { ctrlKey: true }), key("Shift"), key("v", "KeyV", { metaKey: true })), [null, null, null, null]);
check("a letter after a key that does not write", type("es", key("Dead", "Quote"), key("Shift"), key("A")), ["", null, "Á"]);
check("the buttons that are keys", [key("Escape", "Escape"), key("h", "KeyH", { altKey: true }), key("ß", "KeyS", { altKey: true }), key("Escape", "Escape", { shiftKey: true }), key("h", "KeyH"), key("h", "KeyH", { altKey: true, AltGraph: true })].map(buttonOf), ["back", "home", "recent", null, null, null]);

/** As the machine gives a piece: how long the file is, where it begins, and what it has. */
const piece = (size, at, text) => { const b = new Uint8Array(17 + text.length), v = new DataView(b.buffer); b[0] = 8; v.setBigUint64(1, BigInt(size), true); v.setBigUint64(9, BigInt(at), true); b.set(new TextEncoder().encode(text), 17); return b; };
const asked = [], one = taking((at) => { asked.push(at); if (asked.length === 2) return; queueMicrotask(() => { one.piece(piece(6, at, "abcdef".slice(at, at + 4))); one.piece(piece(6, at, "zzzz".slice(at, 4))); }); }, () => {}, 30);
check("a file that comes in pieces, one of them lost", await (await one.all).text(), "abcdef");
check("what was asked", asked, [0, 4, 4]);
const none = taking(() => {}, () => {}, 2);
check("one that never comes", await none.all.catch((e) => e.message), "The machine does not give the file");
const empty = taking(() => queueMicrotask(() => empty.piece(piece(0, 0, ""))));
check("an empty one", (await empty.all).size, 0);
console.log(`${done} things of a phone, ${bad} wrong`);
process.exitCode = bad ? 1 : 0;
