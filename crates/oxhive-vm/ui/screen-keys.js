// From the keys of the keyboard in front of the person to those of the machine, by the place that
// they have on it and not by what is printed on them: each system applies its own layout.

/** Set 1 of the PC, with 0x80 for those with a prefix, by the name that browsers give them. */
export const CODES = {
  Escape: 1, Digit1: 2, Digit2: 3, Digit3: 4, Digit4: 5, Digit5: 6, Digit6: 7, Digit7: 8, Digit8: 9, Digit9: 10, Digit0: 11, Minus: 12, Equal: 13, Backspace: 14,
  Tab: 15, KeyQ: 16, KeyW: 17, KeyE: 18, KeyR: 19, KeyT: 20, KeyY: 21, KeyU: 22, KeyI: 23, KeyO: 24, KeyP: 25, BracketLeft: 26, BracketRight: 27, Enter: 28,
  ControlLeft: 29, KeyA: 30, KeyS: 31, KeyD: 32, KeyF: 33, KeyG: 34, KeyH: 35, KeyJ: 36, KeyK: 37, KeyL: 38, Semicolon: 39, Quote: 40, Backquote: 41,
  ShiftLeft: 42, Backslash: 43, KeyZ: 44, KeyX: 45, KeyC: 46, KeyV: 47, KeyB: 48, KeyN: 49, KeyM: 50, Comma: 51, Period: 52, Slash: 53, ShiftRight: 54,
  NumpadMultiply: 55, AltLeft: 56, Space: 57, CapsLock: 58, F1: 59, F2: 60, F3: 61, F4: 62, F5: 63, F6: 64, F7: 65, F8: 66, F9: 67, F10: 68, NumLock: 69, ScrollLock: 70,
  Numpad7: 71, Numpad8: 72, Numpad9: 73, NumpadSubtract: 74, Numpad4: 75, Numpad5: 76, Numpad6: 77, NumpadAdd: 78, Numpad1: 79, Numpad2: 80, Numpad3: 81, Numpad0: 82, NumpadDecimal: 83,
  PrintScreen: 84, IntlBackslash: 86, F11: 87, F12: 88, NumpadEqual: 89, F13: 0x5d, F14: 0x5e, F15: 0x5f, KanaMode: 0x70, IntlRo: 0x73, Convert: 0x79, NonConvert: 0x7b, IntlYen: 0x7d, NumpadComma: 0x7e,
  MediaTrackPrevious: 0x90, MediaTrackNext: 0x99, NumpadEnter: 0x9c, ControlRight: 0x9d, AudioVolumeMute: 0xa0, MediaPlayPause: 0xa2, MediaStop: 0xa4, AudioVolumeDown: 0xae, AudioVolumeUp: 0xb0,
  NumpadDivide: 0xb5, AltRight: 0xb8, Pause: 0xc6, Home: 0xc7, ArrowUp: 0xc8, PageUp: 0xc9, ArrowLeft: 0xcb, ArrowRight: 0xcd, End: 0xcf, ArrowDown: 0xd0, PageDown: 0xd1,
  Insert: 0xd2, Delete: 0xd3, MetaLeft: 0xdb, MetaRight: 0xdc, ContextMenu: 0xdd,
  // Older names of some browsers.
  OSLeft: 0xdb, OSRight: 0xdc, Lang1: 0x72, Lang2: 0x71,
};

/** What the browser or the system would keep for themselves. */
export const COMBINATIONS = [
  ["Ctrl+Alt+Del", ["ControlLeft", "AltLeft", "Delete"]],
  ["Ctrl+Shift+Esc", ["ControlLeft", "ShiftLeft", "Escape"]],
  ["Alt+Tab", ["AltLeft", "Tab"]],
  ["Alt+F4", ["AltLeft", "F4"]],
  ["Ctrl+W", ["ControlLeft", "KeyW"]],
  ["Windows key", ["MetaLeft"]],
  ["Windows+R", ["MetaLeft", "KeyR"]],
  ["Windows+L", ["MetaLeft", "KeyL"]],
  ["Print Screen", ["PrintScreen"]],
  ["Ctrl+Alt+F1", ["ControlLeft", "AltLeft", "F1"]],
  ["Ctrl+Alt+F2", ["ControlLeft", "AltLeft", "F2"]],
  ["Ctrl+Alt+F3", ["ControlLeft", "AltLeft", "F3"]],
];

const STOPS = "button:not(:disabled), a[href], input:not(:disabled):not([type=hidden]), select:not(:disabled), summary, [tabindex=\"0\"]";

/** Tab goes to the machine, so without a mouse nobody could leave `el`: Ctrl and Alt alone, pressed and released, go on to what comes after it. */
export function leaves(el) {
  const down = new Set();
  let alone = false;
  el.addEventListener("keydown", (e) => {
    down.add(e.code);
    if (!e.repeat) alone = down.size === 2 && down.has("ControlLeft") && down.has("AltLeft");
  }, true);
  el.addEventListener("keyup", (e) => {
    down.delete(e.code);
    // With Cmd held, macOS never says that the others are released.
    if (/^Meta/.test(e.code)) down.clear();
    if (!alone || down.size) return;
    alone = false;
    if (document.pointerLockElement) document.exitPointerLock();
    const next = [...(document.fullscreenElement ?? document).querySelectorAll(STOPS)].find((x) => el.compareDocumentPosition(x) & el.DOCUMENT_POSITION_FOLLOWING && x.getClientRects().length);
    next ? next.focus() : el.blur();
  }, true);
  el.addEventListener("blur", () => { down.clear(); alone = false; });
}

/** Follows the keys of `el`. `send(code, down)`; `leds()` gives the lights of the machine, if known. */
export function keyboard(el, send, { leds = () => 0, taken = () => false, platform = navigator.userAgentData?.platform ?? navigator.platform ?? "" } = {}) {
  const held = new Set(), windows = /^win/i.test(platform), mac = /^mac/i.test(platform);
  let waits = null, tried = -1;
  const press = (code, down) => { down ? held.add(code) : held.delete(code); send(CODES[code], down); };
  const tap = (code) => { press(code, true); press(code, false); };
  const flush = () => { if (waits) { clearTimeout(waits.timer); waits = null; press("ControlLeft", true); } };

  /** The lights may differ if they were changed outside. Once: some systems never say them. */
  function agree(e) {
    if (mac || !/^Key/.test(e.code) || typeof e.getModifierState !== "function") return;
    const lights = leds(), on = Boolean(lights & 4);
    if (e.getModifierState("CapsLock") !== on && tried !== lights) { tried = lights; tap("CapsLock"); }
  }

  const down = (e) => {
    if (taken(e) || e.isComposing) return;
    if (!(e.code in CODES)) return;
    e.preventDefault();
    e.stopPropagation();
    // Windows says AltGr as Ctrl and Alt: the first one was not pressed by anybody.
    if (waits && e.code === "AltRight") { clearTimeout(waits.timer); waits = null; }
    flush();
    if (windows && e.code === "ControlLeft" && !e.repeat) { waits = { timer: setTimeout(flush, 12) }; return; }
    if (mac && e.code === "CapsLock") return tap("CapsLock");
    agree(e);
    press(e.code, true);
    // With Cmd held, macOS never says that the others are released.
    if (mac && e.metaKey && !/^Meta/.test(e.code)) press(e.code, false);
  };
  const up = (e) => {
    if (!(e.code in CODES)) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.code === "ControlLeft") flush();
    if (mac && e.code === "CapsLock") return tap("CapsLock");
    // Windows does not say when Print Screen goes down.
    if (e.code === "PrintScreen" && !held.has(e.code)) return tap(e.code);
    if (held.has(e.code)) press(e.code, false);
    // When both Shift keys are held, Windows only says that one of them goes up.
    if (/^Shift/.test(e.code) && !e.shiftKey) for (const c of ["ShiftLeft", "ShiftRight"]) if (held.has(c)) press(c, false);
  };
  const release = () => { if (waits) { clearTimeout(waits.timer); waits = null; } for (const c of [...held]) press(c, false); };
  el.addEventListener("keydown", down);
  el.addEventListener("keyup", up);
  el.addEventListener("blur", release);
  addEventListener("blur", release);
  return {
    release,
    combine(codes) { release(); codes.forEach((c) => press(c, true)); [...codes].reverse().forEach((c) => press(c, false)); },
    press,
    stop() { release(); removeEventListener("blur", release); },
  };
}
