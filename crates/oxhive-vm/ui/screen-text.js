// Typing a text as somebody would do it on the keyboard that the machine believes to have. The
// machine only gets keys, so what each one means depends on the layout that is set inside.

const PLACES = ["Backquote", ..."1234567890".split("").map((d) => `Digit${d}`), "Minus", "Equal", ..."QWERTYUIOP".split("").map((c) => `Key${c}`), "BracketLeft", "BracketRight",
  ..."ASDFGHJKL".split("").map((c) => `Key${c}`), "Semicolon", "Quote", "Backslash", "IntlBackslash", ..."ZXCVBNM".split("").map((c) => `Key${c}`), "Comma", "Period", "Slash", "IntlRo"];

// Marks that wait for a letter, written here as the mark that Unicode combines.
const GRAVE = "\u0300", ACUTE = "\u0301", ROOF = "\u0302", TILDE = "\u0303", DOTS = "\u0308";
/** A mark on its own is written with the space bar. */
const ALONE = { "`": GRAVE, "´": ACUTE, "^": ROOF, "~": TILDE, "¨": DOTS };

// Each one: without anything, with Shift, and with AltGr as pairs of place and character.
const LAYOUTS = {
  us: ["English (US)", "`1234567890-=qwertyuiop[]asdfghjkl;'\\\\zxcvbnm,./", "~!@#$%^&*()_+QWERTYUIOP{}ASDFGHJKL:\"||ZXCVBNM<>?", {}],
  gb: ["English (UK)", "`1234567890-=qwertyuiop[]asdfghjkl;'#\\zxcvbnm,./", "¬!\"£$%^&*()_+QWERTYUIOP{}ASDFGHJKL:@~|ZXCVBNM<>?", { Digit4: "€" }],
  es: ["Spanish", `º1234567890'¡qwertyuiop${GRAVE}+asdfghjklñ${ACUTE}ç<zxcvbnm,.-`, `ª!"·$%&/()=?¿QWERTYUIOP${ROOF}*ASDFGHJKLÑ${DOTS}Ç>ZXCVBNM;:_`,
    { Backquote: "\\", Digit1: "|", Digit2: "@", Digit3: "#", Digit4: "~", Digit6: "¬", KeyE: "€", BracketLeft: "[", BracketRight: "]", Quote: "{", Backslash: "}" }],
  latam: ["Spanish (Latin America)", `|1234567890'¿qwertyuiop${ACUTE}+asdfghjklñ{}<zxcvbnm,.-`, `°!"#$%&/()=?¡QWERTYUIOP${DOTS}*ASDFGHJKLÑ[]>ZXCVBNM;:_`,
    { Backquote: "¬", KeyQ: "@", Minus: "\\", BracketRight: "~", Quote: ROOF, Backslash: GRAVE }],
  de: ["German", `${ROOF}1234567890ß${ACUTE}qwertzuiopü+asdfghjklöä#<yxcvbnm,.-`, `°!"§$%&/()=?${GRAVE}QWERTZUIOPÜ*ASDFGHJKLÖÄ'>YXCVBNM;:_`,
    { Digit2: "²", Digit3: "³", Digit7: "{", Digit8: "[", Digit9: "]", Digit0: "}", Minus: "\\", KeyQ: "@", KeyE: "€", BracketRight: "~", IntlBackslash: "|", KeyM: "µ" }],
  fr: ["French", `²&é"'(-è_çà)=azertyuiop${ROOF}$qsdfghjklmù*<wxcvbn,;:!`, `\x001234567890°+AZERTYUIOP${DOTS}£QSDFGHJKLM%µ>WXCVBN?./§`,
    { Digit2: "~", Digit3: "#", Digit4: "{", Digit5: "[", Digit6: "|", Digit7: "`", Digit8: "\\", Digit9: "^", Digit0: "@", Minus: "]", Equal: "}", KeyE: "€" }],
  it: ["Italian", "\\1234567890'ìqwertyuiopè+asdfghjklòàù<zxcvbnm,.-", "|!\"£$%&/()=?^QWERTYUIOPé*ASDFGHJKLç°§>ZXCVBNM;:_", { BracketLeft: "[", BracketRight: "]", Semicolon: "@", Quote: "#", KeyE: "€" }],
  pt: ["Portuguese", `\\1234567890'«qwertyuiop+${ACUTE}asdfghjklçº${TILDE}<zxcvbnm,.-`, `|!"#$%&/()=?»QWERTYUIOP*${GRAVE}ASDFGHJKLÇª${ROOF}>ZXCVBNM;:_`,
    { Digit2: "@", Digit3: "£", Digit4: "§", Digit7: "{", Digit8: "[", Digit9: "]", Digit0: "}", BracketLeft: DOTS, KeyE: "€" }],
  br: ["Portuguese (Brazil)", `'1234567890-=qwertyuiop${ACUTE}[asdfghjklç${TILDE}]\\zxcvbnm,.;/`, `"!@#$%${DOTS}&*()_+QWERTYUIOP${GRAVE}{ASDFGHJKLÇ${ROOF}}|ZXCVBNM<>:?`, {}],
};
export const layouts = Object.entries(LAYOUTS).map(([id, l]) => [id, l[0]]);

// With AltGr, Windows waits for a letter where Linux writes the mark at once.
const WAITS = { es: ["Digit4"], fr: ["Digit2", "Digit7"] };

const made = {};
function keysOf(id, windows) {
  const as = `${id} ${windows}`, waits = windows && WAITS[id] || [];
  if (made[as]) return made[as];
  const [, plain, shift, other] = LAYOUTS[id], keys = new Map([[" ", ["Space"]], ["\n", ["Enter"]], ["\t", ["Tab"]]]);
  // The easiest way to each character wins.
  const put = (c, k) => { if (c && c !== "\0" && !keys.has(c)) keys.set(c, k); };
  [...plain].forEach((c, i) => put(c, [PLACES[i]]));
  [...shift].forEach((c, i) => put(c, ["ShiftLeft", PLACES[i]]));
  Object.entries(other).forEach(([p, c]) => put(waits.includes(p) ? ALONE[c] : c, ["AltRight", p]));
  return made[as] = keys;
}

/** Lists of keys to press together, one after the other; and the characters that cannot be typed. */
export function strokes(text, id, windows = false) {
  const keys = keysOf(id, windows), out = [], cannot = new Set();
  for (const c of text.normalize("NFC").replace(/\r\n?/g, "\n")) {
    if (keys.has(c)) { out.push(keys.get(c)); continue; }
    const [base, mark, ...more] = c.normalize("NFD"), alone = ALONE[c];
    if (alone && keys.has(alone)) out.push(keys.get(alone), ["Space"]);
    else if (mark && !more.length && keys.has(mark) && keys.has(base)) out.push(keys.get(mark), keys.get(base));
    else cannot.add(c);
  }
  return { out, cannot: [...cannot] };
}

/** For a machine that takes characters and not keys: what a key of the browser writes, "" if it waits for the next one, or null if it is not
 *  of those that write. */
export function writes() {
  let mark = "";
  return (e, id) => {
    const other = e.getModifierState?.("AltGraph");
    if (!other && (e.ctrlKey || e.altKey) || e.metaKey) return null;
    if (e.key === "Dead") {
      const at = PLACES.indexOf(e.code), [, plain, shift, more] = LAYOUTS[id], c = other ? more[e.code] : [...(e.shiftKey ? shift : plain)][at];
      mark = c && /^\p{M}$/u.test(c) ? c : "";
      return "";
    }
    if ([...e.key].length !== 1) return null;
    const was = mark, alone = Object.keys(ALONE).find((k) => ALONE[k] === was);
    mark = "";
    if (!was) return e.key;
    if (e.key === " ") return alone;
    const both = (e.key + was).normalize("NFC");
    return [...both].length === 1 ? both : alone + e.key;
  };
}

/** The layout in front of the person is the best guess of the one inside. */
export async function guess() {
  const said = (navigator.language ?? "en").toLowerCase();
  const byLanguage = said === "en-gb" ? "gb" : said === "pt-br" ? "br" : said.startsWith("es") && !["es", "es-es"].includes(said) ? "latam" : ["es", "de", "fr", "it", "pt"].find((l) => said.startsWith(l)) ?? "us";
  try {
    const map = await navigator.keyboard.getLayoutMap(), like = (id) => [...LAYOUTS[id][1]].filter((c, i) => map.get(PLACES[i])?.normalize("NFC") === c).length;
    const best = Object.keys(LAYOUTS).sort((a, b) => like(b) - like(a) || (b === byLanguage) - (a === byLanguage))[0];
    return best;
  } catch { return byLanguage; }
}
