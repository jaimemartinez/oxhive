// The console of a machine: its live screen or, where there is none, pictures of it now and then.

import { api, btn, h, sleep } from "./lib.js";
import { liveScreen, supported } from "./screen.js";
import { leaves } from "./screen-keys.js";
import { textConsole } from "./text-console.js";

/** `vm()` gives the machine as it is known now, or nothing. */
export function createConsole(at, vm = () => null) {
  const el = h("section", { class: "console", "aria-label": "Console" });
  const home = () => vm()?.home?.link ?? "", id = at.split("/").at(-1);
  const own = location.hash.includes("/screen/") ? undefined : () => window.open(`${location.pathname}${home()}/screen/${id}`, "", "popup,width=1040,height=720");
  let now, last = [false, ""];
  const show = (c) => { now?.stop(); now = c; el.replaceChildren(c.el); c.setRunning(...last); };
  const pictures = (why) => show(pictureConsole(at, why, text));
  const text = () => { show(textConsole(at, { vm, screen: live })); now.focus(); };
  const live = () => (supported ? show(liveScreen(at, { fallback: pictures, vm, own, text })) : pictures("This browser is too old for the live screen"));
  live();
  return {
    el,
    get now() { return now; },
    setRunning(r, why = "Powered off") {
      // After it is started again it may have a live screen.
      const again = r && !last[0] && now.pictures && supported;
      last = [r, why];
      if (again) live(); else now.setRunning(r, why);
    },
    stop() { now.stop(); },
  };
}

// ---- With pictures ----

const KEYS = {
  Enter: "ret", NumpadEnter: "kp_enter", Escape: "esc", Backspace: "backspace", Tab: "tab", Space: "spc", CapsLock: "caps_lock",
  Minus: "minus", Equal: "equal", BracketLeft: "bracket_left", BracketRight: "bracket_right", Backslash: "backslash",
  Semicolon: "semicolon", Quote: "apostrophe", Backquote: "grave_accent", Comma: "comma", Period: "dot", Slash: "slash", IntlBackslash: "less",
  ShiftLeft: "shift", ShiftRight: "shift_r", ControlLeft: "ctrl", ControlRight: "ctrl_r", AltLeft: "alt", AltRight: "alt_r", MetaLeft: "meta_l", MetaRight: "meta_r",
  ArrowUp: "up", ArrowDown: "down", ArrowLeft: "left", ArrowRight: "right", Home: "home", End: "end", PageUp: "pgup", PageDown: "pgdn",
  Insert: "insert", Delete: "delete", NumLock: "num_lock", NumpadAdd: "kp_add", NumpadSubtract: "kp_subtract", NumpadMultiply: "kp_multiply", NumpadDivide: "kp_divide", NumpadDecimal: "kp_decimal",
};
function qcode(code) {
  if (KEYS[code]) return KEYS[code];
  let m;
  if ((m = /^Key([A-Z])$/.exec(code))) return m[1].toLowerCase();
  if ((m = /^Digit(\d)$/.exec(code))) return m[1];
  if ((m = /^Numpad(\d)$/.exec(code))) return `kp_${m[1]}`;
  if (/^F([1-9]|1[0-2])$/.test(code)) return code.toLowerCase();
  return null;
}

function pictureConsole(at, reason, text) {
  const img = h("img", { tabindex: 0, alt: "Machine screen. What is typed goes to the machine. Ctrl+Alt leaves it", draggable: "false" });
  const box = h("div", { class: "screen" }, "Powered off");
  let running = false, why = "Powered off", alive = true, queue = [], sending = false;
  const held = new Set();

  // A single request in flight: keeps the key order and groups the movements.
  async function send(...events) {
    if (!running) return;
    for (const e of events) {
      if (e.type === "move" && queue.at(-1)?.type === "move") queue.pop();
      queue.push(e);
    }
    if (sending) return;
    sending = true;
    try {
      while (queue.length) await api(`${at}/input`, { method: "POST", body: queue.splice(0, 64) });
    } catch { queue = []; }
    sending = false;
  }
  const key = (e, down) => {
    const code = qcode(e.code);
    if (!code) return;
    e.preventDefault();
    down ? held.add(code) : held.delete(code);
    send({ type: "key", code, down });
  };
  img.addEventListener("keydown", (e) => key(e, true));
  img.addEventListener("keyup", (e) => key(e, false));
  leaves(img);
  // Keys are released when focus is lost, or they would stay pressed in the machine.
  img.addEventListener("blur", () => { send(...[...held].map((code) => ({ type: "key", code, down: false }))); held.clear(); });

  const position = (e) => {
    const r = img.getBoundingClientRect();
    const scale = Math.min(r.width / img.naturalWidth, r.height / img.naturalHeight);
    const axis = (p, start, size, natural) => {
      const used = natural * scale;
      return Math.round(Math.min(1, Math.max(0, (p - start - (size - used) / 2) / used)) * 32767);
    };
    return { type: "move", x: axis(e.clientX, r.left, r.width, img.naturalWidth), y: axis(e.clientY, r.top, r.height, img.naturalHeight) };
  };
  const button = (e, down) => {
    e.preventDefault();
    const name = ["left", "middle", "right"][e.button];
    if (name) send(position(e), { type: "button", button: name, down });
  };
  img.addEventListener("pointermove", (e) => img.naturalWidth && send(position(e)));
  img.addEventListener("pointerdown", (e) => { img.focus(); img.setPointerCapture(e.pointerId); button(e, true); });
  img.addEventListener("pointerup", (e) => button(e, false));
  img.addEventListener("contextmenu", (e) => e.preventDefault());
  img.addEventListener("wheel", (e) => {
    e.preventDefault();
    const b = e.deltaY < 0 ? "wheel-up" : "wheel-down";
    send({ type: "button", button: b, down: true }, { type: "button", button: b, down: false });
  }, { passive: false });

  const cad = btn("Ctrl+Alt+Del", () => {
    const k = ["ctrl", "alt", "delete"];
    send(...k.map((code) => ({ type: "key", code, down: true })), ...k.reverse().map((code) => ({ type: "key", code, down: false })));
  }, "", { disabled: true });
  const full = btn("Full screen", () => box.requestFullscreen().then(() => img.focus(), () => {}), "", { disabled: true });

  full.hidden = !document.fullscreenEnabled;

  (async () => {
    let url;
    while (alive) {
      if (running && !document.hidden && box.offsetParent) {
        try {
          const next = URL.createObjectURL(await api(`${at}/screen`, { signal: AbortSignal.timeout(15000) }));
          img.src = next;
          await img.decode().catch(() => {});
          if (url) URL.revokeObjectURL(url);
          url = next;
          if (running && !img.isConnected) box.replaceChildren(img);
        } catch { await sleep(1000); }
      }
      await sleep(250);
    }
    if (url) URL.revokeObjectURL(url);
  })();

  return {
    pictures: true,
    el: h("div", { class: "view" }, box, h("footer", {},
      h("span", { class: "muted grow", title: reason }, `Pictures, about 4 a second. ${reason}`), cad, btn("Text console", text), full)),
    setRunning(r, off = "Powered off") {
      const now = r ? "" : off;
      if (r === running && now === why) return;
      [running, why] = [r, now];
      cad.disabled = full.disabled = !r;
      queue = [];
      held.clear();
      box.replaceChildren(r ? "Connecting…" : off);
    },
    stop() { alive = false; },
  };
}
