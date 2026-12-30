// The live screen of a machine: what is seen, the pointer, the keyboard and the fingers. The
// connection and the drawing are in screen-worker.js. What the machine sends is only ever shown.

import { btn, bytes, fail, h, icon, openDialog, save, saved, select } from "./lib.js";
import { showMenu } from "./widgets.js";
import { COMBINATIONS, keyboard, leaves } from "./screen-keys.js";
import { lacks, menuDone, menuWaiting, isWindows, sizeHelper, toolsDisc } from "./guest-tools.js";
import { guess, layouts, strokes, writes } from "./screen-text.js";
import { buttonOf, isAndroid, moments, phoneButtons, taking, unturned, upright, whenOf } from "./android.js";

export const supported = typeof OffscreenCanvas !== "undefined" && typeof DecompressionStream !== "undefined" && "transferControlToOffscreen" in HTMLCanvasElement.prototype;
const touch = matchMedia("(pointer: coarse)");
const REST = 30000;

/** `fallback(why)` is called when there is no live screen. `vm()` gives the machine, or nothing. */
export function liveScreen(at, { fallback, vm, own, text }) {
  const canvas = h("canvas", { tabindex: 0, "aria-label": "Machine screen. What is typed goes to the machine. Ctrl+Alt leaves it", role: "application" });
  const veil = h("p", { class: "veil", role: "status" }, "Connecting…");
  const phone = h("textarea", { class: "sr", tabindex: -1, "aria-label": "Text for the machine", autocapitalize: "off", autocomplete: "off", autocorrect: "off", spellcheck: "false", enterkeyhint: "enter" });
  const pan = h("div", { class: "pan" }, canvas);
  const box = h("div", { class: "screen live" }, pan, veil, phone);
  const line = h("span", { class: "muted grow", role: "status" });
  /** Its own hands answer: until then it is used as any other machine. */
  const isPhone = () => st.turned !== null && st.turned !== undefined, turned = () => st.turned ?? 0;
  const phoneBar = phoneButtons((name) => { say({ t: "button", name }); canvas.focus({ preventScroll: true }); }, () => say({ t: "turn", to: (turned() + 1) % 4 }));
  const bar = h("footer", {}, line), without = h("p", { class: "muted lacks", hidden: true });
  const strip = h("div", { class: "strip", hidden: true, role: "toolbar", "aria-label": "Keys for the machine" });
  const layoutKey = `screen.layout${at}`, fitKey = "screen.fit", followKey = "screen.follow";

  const worker = new Worker("/screen-worker.js", { type: "module" });
  const off = canvas.transferControlToOffscreen();
  const url = new URL(`/api${at}/console`, location.href);
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  worker.postMessage({ t: "canvas", canvas: off, url: url.href }, [off]);

  let size = null, on = false, open = false, stopped = false, st = {}, visible = false, resting, layout = saved(layoutKey);
  let zoom = 1, shift = { x: 0, y: 0 }, pointerUrl, exact = false, ended = "";
  const stats = { pictures: 0, bytes: 0, since: performance.now() };
  const say = (m) => worker.postMessage({ t: "say", m });
  const raw = (...b) => { const a = new Uint8Array(b); worker.postMessage(a.buffer, [a.buffer]); };
  const mine = () => open && st.control === st.you;
  const live = () => on && visible && !document.hidden;

  // ---- What is shown ----

  const fits = () => saved(fitKey, "fit") === "fit";
  function place() {
    if (!size) return;
    const W = box.clientWidth, H = box.clientHeight, d = devicePixelRatio || 1, t = turned();
    // As it is seen, which in a phone that is turned is not as it comes.
    const [sw, sh] = t % 2 ? [size.h, size.w] : [size.w, size.h];
    let k = fits() ? Math.min(W / sw, H / sh) : 1 / d;
    // Very close to its own points it is better sharp than one hair larger.
    const near = Math.round(k * d);
    if (near >= 1 && Math.abs(k * d - near) < 0.03) k = near / d;
    k *= zoom;
    const w = sw * k, hh = sh * k;
    box.style.setProperty("--ratio", sw / sh);
    const most = (a, b) => Math.max(0, (a - b) / 2);
    shift.x = Math.min(most(w, W), Math.max(-most(w, W), shift.x));
    shift.y = Math.min(most(hh, H), Math.max(-most(hh, H), shift.y));
    const round = (v) => Math.round(v * d) / d;
    Object.assign(canvas.style, { width: `${size.w * k}px`, height: `${size.h * k}px`, transform: `translate(${round((W - w) / 2 + shift.x)}px, ${round((H - hh) / 2 + shift.y)}px) ${upright(size.w * k, size.h * k, t)}` });
    const whole = Math.abs(k * d - Math.round(k * d)) < 0.001;
    canvas.classList.toggle("sharp", whole);
    larger.textContent = zoom > 1 ? "Whole" : "Larger";
  }
  /** On an upright phone the whole screen is too small to read: this fills the height, from the left. */
  const larger = btn("Larger", () => {
    const tall = canvas.getBoundingClientRect().height || 1;
    zoom = zoom > 1 ? 1 : Math.min(6, Math.max(2, box.clientHeight / tall));
    shift = { x: zoom > 1 ? 1e6 : 0, y: 0 };
    place();
  }, "touch larger");
  /** With its keyboard, a phone has room for little more than the screen and its keys. */
  const room = () => { if (phoneOn && document.activeElement === phone) setTimeout(() => (document.documentElement.classList.contains("low") ? strip : bar).scrollIntoView({ block: "end" }), 50); };
  let asked = "", later, checks, deaf = false;
  /** By itself only where a desktop answers: the text screen of Linux keeps its rows, and a smaller window would hide the last ones. */
  const follows = () => { const v = saved(followKey, "auto"); return v === "on" || v !== "off" && st.tools === true; };
  /** The machine takes the size of the place where it is seen, if its card can. */
  function follow() {
    clearTimeout(later);
    // An Android has the size with which it was made.
    if (!mine() || isAndroid(vm()) || st.resizes === false || !follows() || zoom !== 1 || touch.matches && !document.fullscreenElement) return;
    later = setTimeout(() => {
      const d = devicePixelRatio || 1, w = Math.floor(box.clientWidth * d) & ~7, hh = Math.floor(box.clientHeight * d) & ~1;
      if (w < 320 || hh < 200 || `${w} ${hh}` === asked) return;
      asked = `${w} ${hh}`;
      say({ t: "size", w: Math.min(w, 8192), h: Math.min(hh, 8192) });
      clearTimeout(checks);
      checks = setTimeout(() => { deaf = Boolean(size) && (Math.abs(size.w - w) > 8 || Math.abs(size.h - hh) > 8); notes(); }, 8000);
    }, 250);
  }
  const seen = new ResizeObserver(() => { place(); follow(); });
  seen.observe(box);
  const near = new IntersectionObserver((e) => { visible = e.at(-1).isIntersecting; look(); });
  near.observe(box);

  /** Nothing is asked of the node while nobody sees it. */
  function look() {
    clearTimeout(resting);
    if (stopped) return;
    if (live()) { worker.postMessage({ t: "on" }); say({ t: "show", on: true }); }
    else {
      say({ t: "show", on: false });
      if (!on) worker.postMessage({ t: "off" });
      else resting = setTimeout(() => worker.postMessage({ t: "off" }), REST);
    }
  }
  document.addEventListener("visibilitychange", look);
  // In some, the clock of the page stops while the device sleeps.
  document.addEventListener("visibilitychange", tellClock);

  function veiled(text) {
    veil.textContent = text;
    veil.hidden = !text;
    box.classList.toggle("dim", Boolean(text) && Boolean(size));
  }

  // Until the firmware draws, QEMU shows a sign of its own of 640 x 480 and a key would be lost.
  let wantsMenu = false;
  function openMenu() {
    if (!wantsMenu || !size || vm()?.settings.firmware === "uefi" && size.w === 640 && size.h === 480) return;
    wantsMenu = false;
    setTimeout(() => { if (!stopped) keys.combine(["Escape"]); }, 300);
  }

  function tell() {
    if (file) return onFile();
    const others = (st.people ?? []).filter((p) => p.id !== st.you), who = (id) => st.people?.find((p) => p.id === id)?.user ?? "Somebody";
    const users = [...new Set(others.map((p) => p.user))].join(", ");
    const parts = [];
    if (!open) parts.push(size ? "Not connected" : "");
    else if (mine() && st.asking && st.asking !== st.you) {
      parts.push(`${who(st.asking)} asks for the keyboard `, btn("Give it", () => say({ t: "answer", yes: true }), "plain"), btn("Keep it", () => say({ t: "answer", yes: false }), "plain"));
    } else if (mine() && menuWaiting(vm())) {
      parts.push("Its firmware waits a few seconds ", btn("Open the boot menu", () => { menuDone(vm()); wantsMenu = true; openMenu(); canvas.focus(); tell(); }, "primary"));
      setTimeout(tell, 2000);
    } else if (!mine()) {
      parts.push(`${who(st.control)} has the keyboard. You are only looking `, st.asking === st.you ? "(asked for it)" : btn("Ask for it", () => say({ t: "ask" }), "plain", { disabled: Boolean(st.asking) }));
    } else {
      parts.push(st.relative ? "Click the screen to use its mouse. Esc gives it back" : touch.matches ? phoneOn || isPhone() ? "" : "Tap to click, hold for the other button, two fingers to scroll or enlarge" : document.activeElement === canvas ? "Typing goes to the machine. Ctrl+Alt leaves it" : "Click the screen to type in the machine");
      if (users) parts.push(`. ${users} ${others.length > 1 ? "are" : "is"} looking too`);
    }
    line.replaceChildren(...parts);
    canvas.classList.toggle("only", !mine());
    // Without the keyboard, Tab goes past it.
    canvas.tabIndex = mine() ? 0 : -1;
    [keysButton, textButton, clipButton].forEach((b) => { b.disabled = !mine(); });
    clipButton.hidden = !st.tools;
    phoneBar.hidden = !isPhone();
    // There two fingers are of the machine.
    larger.hidden = isPhone();
    if (isPhone()) { canvas.style.cursor = "default"; zoom = 1; guess().then((l) => { layout ??= l; }); }
    phoneBar.querySelectorAll("button").forEach((b) => { b.disabled = !mine(); });
  }

  worker.onerror = () => { stop(); fallback("The live screen does not work in this browser"); };
  worker.onmessage = ({ data: d }) => {
    if (d.t === "said") said(d.m);
    else if (d.t === "open") { open = true; asked = ""; ended = ""; if (exact) say({ t: "exact", on: true }); if (audio) say({ t: "sound", on: true }); say({ t: "show", on: live() }); if (!size) veiled("Waiting for the first picture…"); tell(); }
    else if (d.t === "closed") {
      open = false;
      coming?.stop("The connection was cut before the file was whole");
      if (file) { file = null; fail(new Error("The connection was cut before the file was whole. Send it again")); }
      keys.release();
      if (on) veiled((vm()?.migration ? "It is moving to another node…" : ended) || (size ? "The connection was cut. Trying again…" : "Connecting…"));
      tell();
    } else if (d.t === "size") {
      size = d; deaf = false; place(); openMenu(); veiled("");
      el.dispatchEvent(new CustomEvent("size", { detail: d }));
    } else if (d.t === "drawn") { stats.pictures++; stats.bytes += d.bytes; if (!veil.hidden) veiled(""); el.dispatchEvent(new CustomEvent("drawn", { detail: d })); }
    else if (d.t === "pointer") pointer(d);
    else if (d.t === "sound") play(d.sides);
    else if (d.t === "photo") download(d.blob);
    else if (d.t === "piece") coming?.piece(d.b);
  };
  function said(m) {
    if (m.t === "state") {
      const was = mine() && follows(), before = turned();
      st = { you: m.you, control: m.control, asking: m.asking, relative: Boolean(m.relative), leds: Number(m.leds) || 0, resizes: m.resizes, tools: m.tools, files: Boolean(m.files), copied: Number(m.copied) || 0, turned: Number.isInteger(m.turned) ? m.turned & 3 : null, timed: Boolean(m.timed), people: Array.isArray(m.people) ? m.people.slice(0, 32).map((p) => ({ id: p.id, user: String(p.user).slice(0, 80) })) : [] };
      if (!st.relative && document.pointerLockElement === canvas) document.exitPointerLock();
      if (mine() && follows() && !was) follow();
      if (turned() !== before) place();
      tellClock();
      tell();
      notes();
      if (st.copied && st.copied !== seenCopy) { seenCopy = st.copied; theirs = true; known = null; if ((sharing() || Date.now() - copying < 2000) && document.activeElement === canvas && document.hasFocus()) take(); }
    } else if (m.t === "text") taken(String(m.text));
    else if (m.t === "file") filed(m);
    else if (m.t === "files") { if (m.gone) coming?.stop("That file is not there any more"); else listed(Array.isArray(m.list) ? m.list : []); }
    else if (m.t === "none") {
      if (m.pictures) { stop(); fallback(String(m.why).slice(0, 300)); } else ended = String(m.why).slice(0, 300);
    } else if (m.t === "end") ended = String(m.why).slice(0, 300);
    else el.dispatchEvent(new CustomEvent("said", { detail: m }));
  }

  // ---- Pointer ----

  /** The browser draws it, so that it follows the hand whatever the network does. */
  function pointer(d) {
    if (pointerUrl) URL.revokeObjectURL(pointerUrl);
    pointerUrl = null;
    // An Android has no pointer, and whoever has a mouse wants to see it.
    if (isPhone()) canvas.style.cursor = "default";
    else if (d.hidden) canvas.style.cursor = "none";
    else if (!d.blob) canvas.style.cursor = "";
    else {
      pointerUrl = URL.createObjectURL(d.blob);
      canvas.style.cursor = `url(${pointerUrl}) ${d.x | 0} ${d.y | 0}, default`;
    }
  }
  /** From 0 to 65535 on each side: of the picture, or `seen` of what is seen. */
  const where = (e, seen) => {
    const r = canvas.getBoundingClientRect(), to = (v, a, n) => Math.min(1, Math.max(0, (v - a) / n));
    const at = [to(e.clientX, r.left, r.width), to(e.clientY, r.top, r.height)];
    return (seen ? at : unturned(...at, turned())).map((v) => Math.round(v * 65535));
  };
  // The guest counts the middle button before the right one.
  const bits = (b) => (b & 1) | (b & 4 ? 2 : 0) | (b & 2 ? 4 : 0);
  let rolled = { x: 0, y: 0 };
  const move = (buttons, x, y) => { if (mine() && !st.relative) raw(2, buttons, x, x >> 8, y, y >> 8); };
  const push = (buttons, dx, dy) => { if (mine() && st.relative) raw(3, buttons, dx, dx >> 8, dy, dy >> 8); };
  let left = { x: 0, y: 0 };
  function mouse(e) {
    if (st.relative) {
      if (document.pointerLockElement !== canvas) return;
      left.x += e.movementX; left.y += e.movementY;
      const dx = Math.trunc(left.x), dy = Math.trunc(left.y);
      left.x -= dx; left.y -= dy;
      push(bits(e.buttons), dx, dy);
    } else move(bits(e.buttons), ...where(e));
  }

  // On an Android a finger is a finger, all that there are, and so is the mouse: some of its applications do nothing with one.
  // The other button is Back, as in the programs that show a phone on a computer.
  const touching = new Map();
  // What is on the way here and from here may come late and together, so each moment says when it was.
  let owes = 0;
  const way = moments(), hour = (t) => [9, t, t >> 8, t >> 16, t >> 24];
  function tellFingers() {
    cancelAnimationFrame(owes);
    owes = 0;
    for (const [t, all] of way.take(st.timed)) raw(...(st.timed ? hour(t) : [7]), all.length, ...all.flatMap(([n, x, y]) => [n, x, x >> 8, y, y >> 8]));
  }
  function tellClock() { if (open && isPhone() && st.timed) raw(...hour(Math.floor(performance.now()))); }
  const moved = (e) => way.add(whenOf(e, performance.now()), [...touching.values()]);
  const directly = (e) => {
    if (!isPhone() && !touching.size) return;
    const known = touching.get(e.pointerId);
    if (e.type === "pointerdown" && mine()) {
      e.preventDefault();
      e.stopImmediatePropagation();
      if (!phoneOn) canvas.focus({ preventScroll: true });
      if (e.pointerType !== "touch" && e.button) { if (e.button === 2) say({ t: "button", name: "back" }); return; }
      canvas.setPointerCapture(e.pointerId);
      const used = new Set([...touching.values()].map((f) => f[0]));
      let n = 0;
      while (used.has(n)) n++;
      if (n > 9) return;
      touching.set(e.pointerId, [n, ...where(e, true)]);
      moved(e);
      tellFingers();
      return;
    }
    e.stopImmediatePropagation();
    if (!known) return;
    if (e.type === "pointermove") {
      // The browser joins those that came while it did something else.
      const joined = touching.size === 1 ? e.getCoalescedEvents?.() ?? [] : [];
      for (const one of joined.length ? joined : [e]) {
        touching.set(e.pointerId, [known[0], ...where(one, true)]);
        moved(one);
      }
      // Once for each picture that this screen can show.
      owes ||= requestAnimationFrame(tellFingers);
      return;
    }
    if (e.pointerType !== "touch" && e.type === "pointerup" && e.button) return;
    if (owes) tellFingers();
    touching.delete(e.pointerId);
    moved(e);
    tellFingers();
    if (phoneOn) phone.focus({ preventScroll: true });
  };
  for (const t of ["pointerdown", "pointermove", "pointerup", "pointercancel"]) canvas.addEventListener(t, directly);
  canvas.addEventListener("pointermove", (e) => { if (e.pointerType !== "touch") mouse(e); });
  canvas.addEventListener("pointerdown", (e) => {
    if (e.pointerType === "touch") return;
    e.preventDefault();
    canvas.focus({ preventScroll: true });
    if (st.relative) { if (document.pointerLockElement !== canvas) { canvas.requestPointerLock()?.catch?.(() => {}); return; } }
    else canvas.setPointerCapture(e.pointerId);
    mouse(e);
  });
  canvas.addEventListener("pointerup", (e) => { if (e.pointerType !== "touch") mouse(e); });
  for (const t of ["contextmenu", "dragstart", "selectstart"]) canvas.addEventListener(t, (e) => e.preventDefault());
  // The side buttons would leave the page.
  canvas.addEventListener("mousedown", (e) => { if (e.button > 2) e.preventDefault(); });
  canvas.addEventListener("mouseup", (e) => { if (e.button > 2) e.preventDefault(); });
  function roll(dx, dy, buttons, x, y) {
    rolled.x += dx; rolled.y += dy;
    for (let n = 0; Math.abs(rolled.y) >= 50 && n < 8; n++) { const b = rolled.y < 0 ? 8 : 16; rolled.y -= Math.sign(rolled.y) * Math.min(100, Math.abs(rolled.y)); st.relative ? push(buttons | b, 0, 0) : move(buttons | b, x, y); }
    for (let n = 0; Math.abs(rolled.x) >= 50 && n < 8; n++) { const b = rolled.x < 0 ? 32 : 64; rolled.x -= Math.sign(rolled.x) * Math.min(100, Math.abs(rolled.x)); st.relative ? push(buttons | b, 0, 0) : move(buttons | b, x, y); }
  }
  let wheeled = [0, 0], wheeling = 0;
  canvas.addEventListener("wheel", (e) => {
    if (!mine()) return;
    e.preventDefault();
    const unit = e.deltaMode === 1 ? 33 : e.deltaMode === 2 ? 300 : 1;
    if (isPhone()) {
      // Shift makes it go sideways, which some browsers do by themselves.
      const side = e.shiftKey && !e.deltaX;
      wheeled[0] += (side ? e.deltaY : e.deltaX) * unit;
      wheeled[1] += (side ? 0 : e.deltaY) * unit;
      const at = where(e, true);
      wheeling ||= requestAnimationFrame(() => {
        // 100 are a notch, and Android counts them to the right and up.
        const parts = (v) => Math.max(-32767, Math.min(32767, Math.round(v * 2.56))), r = parts(wheeled[0]), u = -parts(wheeled[1]);
        wheeling = 0;
        wheeled = [0, 0];
        raw(8, at[0], at[0] >> 8, at[1], at[1] >> 8, r, r >> 8, u, u >> 8);
      });
      return;
    }
    roll(e.deltaX * unit, e.deltaY * unit, bits(e.buttons), ...where(e));
  }, { passive: false });

  // ---- Fingers: tap, hold for the other button, hold and drag, two to scroll or to zoom ----

  const fingers = new Map();
  let gesture = null;
  const middle = () => { const [a, b] = [...fingers.values()]; return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, far: Math.hypot(a.x - b.x, a.y - b.y) }; };
  canvas.addEventListener("pointerdown", (e) => {
    if (e.pointerType !== "touch") return;
    e.preventDefault();
    canvas.setPointerCapture(e.pointerId);
    fingers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (fingers.size === 1) {
      const p = where(e);
      gesture = { kind: "tap", x: e.clientX, y: e.clientY, p, timer: setTimeout(() => {
        if (gesture?.kind !== "tap") return;
        gesture.kind = "held";
        navigator.vibrate?.(15);
      }, 450) };
      move(0, ...p);
    } else if (fingers.size === 2) {
      clearTimeout(gesture?.timer);
      if (gesture?.kind === "drag") move(0, ...gesture.p);
      gesture = { kind: "two", from: middle(), zoom, shift: { ...shift }, last: middle(), mode: "" };
    }
  });
  canvas.addEventListener("pointermove", (e) => {
    const f = fingers.get(e.pointerId);
    if (!f || !gesture) return;
    [f.x, f.y] = [e.clientX, e.clientY];
    if (gesture.kind === "two" && fingers.size === 2) {
      const m = middle(), g = gesture;
      if (!g.mode) {
        if (Math.abs(m.far - g.from.far) > 24) g.mode = "zoom";
        else if (Math.hypot(m.x - g.from.x, m.y - g.from.y) > 12) g.mode = zoom > 1 ? "zoom" : "roll";
      }
      if (g.mode === "roll") {
        const r = canvas.getBoundingClientRect(), to = (v) => Math.round(Math.min(1, Math.max(0, v)) * 65535);
        roll((g.last.x - m.x) * 3, (g.last.y - m.y) * 3, 0, to((m.x - r.left) / r.width), to((m.y - r.top) / r.height));
      } else if (g.mode === "zoom") {
        const b = box.getBoundingClientRect(), cx = b.left + b.width / 2, cy = b.top + b.height / 2;
        zoom = Math.min(6, Math.max(1, g.zoom * m.far / Math.max(1, g.from.far)));
        const k = zoom / g.zoom;
        // What was between the fingers stays between them.
        shift = { x: m.x - cx - (g.from.x - cx - g.shift.x) * k, y: m.y - cy - (g.from.y - cy - g.shift.y) * k };
        place();
      }
      g.last = m;
      return;
    }
    if (gesture.kind === "tap" || gesture.kind === "held") {
      if (Math.hypot(e.clientX - gesture.x, e.clientY - gesture.y) < 10) return;
      clearTimeout(gesture.timer);
      // Close up, one finger moves the view; otherwise it drags in the machine.
      if (zoom > 1 && gesture.kind === "tap") gesture = { ...gesture, kind: "view", shift: { ...shift } };
      else { gesture.kind = "drag"; move(1, ...gesture.p); }
    }
    if (gesture.kind === "view") { shift = { x: gesture.shift.x + e.clientX - gesture.x, y: gesture.shift.y + e.clientY - gesture.y }; place(); }
    if (gesture.kind === "drag") { gesture.p = where(e); move(1, ...gesture.p); }
  });
  const lift = (e) => {
    if (!fingers.delete(e.pointerId) || !gesture) return;
    const g = gesture;
    if (g.kind === "two") { if (!fingers.size) gesture = null; return; }
    clearTimeout(g.timer);
    gesture = null;
    if (e.type === "pointercancel") { move(0, ...g.p); return; }
    if (g.kind === "tap") { move(1, ...g.p); move(0, ...g.p); if (phoneOn) phone.focus({ preventScroll: true }); }
    else if (g.kind === "held") { move(4, ...g.p); move(0, ...g.p); }
    else if (g.kind === "drag") move(0, ...g.p);
  };
  canvas.addEventListener("pointerup", lift);
  canvas.addEventListener("pointercancel", lift);

  // ---- Keyboard ----

  leaves(canvas);
  // A button that is being pressed there has to stay until it is.
  for (const e of ["focus", "blur"]) canvas.addEventListener(e, () => { if (!line.querySelector("button")) tell(); });
  // An Android gets what is written and not the keys: it does not know which keyboard is in front of the person.
  const written = writes(), swallowed = new Set();
  let theirs = false, copying = 0;
  const away = () => { theirs = false; };
  addEventListener("blur", away);
  document.addEventListener("paste", pasted);
  function pasted(e) {
    if (!isPhone() || !mine() || document.activeElement !== canvas) return;
    const text = e.clipboardData?.getData("text/plain");
    e.preventDefault();
    if (!text) return note("There is no text in your clipboard");
    if (text === known) return say({ t: "button", name: "paste" });
    if (put(text) === false) return;
    // It asks for the text before it can paste it.
    setTimeout(() => say({ t: "button", name: "paste" }), 250);
  }
  canvas.addEventListener("keydown", (e) => {
    if (!isPhone() || !mine() || e.isComposing) return;
    const button = buttonOf(e);
    if (button) {
      e.preventDefault();
      e.stopImmediatePropagation();
      swallowed.add(e.code);
      if (!e.repeat) say({ t: "button", name: button });
      return;
    }
    // It is only for our own keys: pressed in the machine too, it gets there by another way and in the middle of them.
    if (e.code === "AltLeft") { e.preventDefault(); e.stopImmediatePropagation(); swallowed.add(e.code); return; }
    const control = (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey;
    // The browser says then what there is to paste, without asking. What was copied in the machine since the person came is pasted by the machine.
    if (control && e.code === "KeyV" && !theirs) { e.stopImmediatePropagation(); swallowed.add(e.code); return; }
    // And what is copied there comes here as well: it was asked for with that key.
    if (control && (e.code === "KeyC" || e.code === "KeyX")) copying = Date.now();
    const c = written(e, layout ?? "us");
    if (c === null) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    swallowed.add(e.code);
    if (c) say({ t: "write", text: c });
  });
  canvas.addEventListener("keyup", (e) => { if (swallowed.delete(e.code)) { e.preventDefault(); e.stopImmediatePropagation(); } });
  const keys = keyboard(canvas, (code, down) => { if (mine()) raw(1, code, down ? 1 : 0); }, { leds: () => st.leds });
  /** Between one key and the next, or slow guests lose some. */
  const pause = (ms) => new Promise((r) => setTimeout(r, ms));
  let typing = null;
  async function type(list) {
    keys.release();
    const turn = typing = {};
    for (const k of list) {
      if (typing !== turn || !mine()) return false;
      k.forEach((c) => keys.press(c, true));
      [...k].reverse().forEach((c) => keys.press(c, false));
      await pause(12);
    }
    typing = null;
    return true;
  }
  /** In pieces that one message can have. */
  const writeAll = (text) => { const all = [...text]; while (all.length) say({ t: "write", text: all.splice(0, 60).join("") }); };
  async function typeDialog() {
    if (isPhone()) {
      const area = h("textarea", { name: "text", rows: 5, spellcheck: "false" });
      openDialog("Type a text", [h("p", {}, "It is written where the cursor of the machine is. Not kept anywhere, nor written in the audit log."), h("label", {}, h("span", {}, "Text"), area)], "Type it", async (f) => {
        if (f.get("text").length > 20000) throw new Error("Nothing was typed: it is too long. Copy it with the clipboard");
        if (!mine()) throw new Error("You do not have the keyboard of the machine");
        writeAll(f.get("text").replaceAll("\r\n", "\n"));
      });
      return area.focus();
    }
    layout ??= await guess();
    const area = h("textarea", { name: "text", rows: 5, spellcheck: "false", autocapitalize: "off", autocomplete: "off" }), hide = h("input", { type: "checkbox", onchange: () => area.classList.toggle("hide", hide.checked) });
    openDialog("Type a text", [
      h("p", {}, "It is typed key by key in the machine. Not kept anywhere, nor written in the audit log."),
      h("label", {}, h("span", {}, "Text"), area), h("label", { class: "check" }, hide, "Hide what I write"),
      select("Keyboard set in the machine", "layout", layouts, layout),
    ], "Type it", async (f) => {
      const { out, cannot } = strokes(f.get("text"), f.get("layout"), isWindows(vm()));
      if (cannot.length) throw new Error(`Nothing was typed: that keyboard does not have ${cannot.slice(0, 10).join(" ")}`);
      if (out.length > 20000) throw new Error("Nothing was typed: it is too long. Copy it as a file, or through the network");
      if (!mine()) throw new Error("You do not have the keyboard of the machine");
      layout = f.get("layout");
      save(layoutKey, layout);
      type(out).then((ok) => { if (!ok) fail(new Error("The text was not typed to its end")); });
    });
    area.focus();
  }
  const below = (b, items) => { const r = b.getBoundingClientRect(); showMenu(r.left, r.bottom + 4, items, b); };
  const keysButton = btn([icon("keys"), "Keys"], () => below(keysButton, COMBINATIONS.map(([label, codes]) => ({ label, icon: "keys", run: () => { keys.combine(codes); canvas.focus(); } }))), "", { "aria-haspopup": "menu", disabled: true });
  const textButton = btn([icon("edit"), "Type text"], typeDialog, "", { disabled: true });

  // ---- Clipboard: only when it is asked, or if it was allowed for this machine ----

  const shareKey = `screen.share${at}`, sharing = () => saved(shareKey) === "on" && Boolean(st.tools) && mine();
  let seenCopy = 0, known = null;
  const note = (text) => { line.textContent = text; setTimeout(tell, 4000); };
  function put(text) {
    if (!text) return note("There is no text in your clipboard");
    if (new Blob([text]).size > 2 ** 20) { fail(new Error("It is longer than 1 MiB. Copy it as a file, or through the network")); return false; }
    known = text;
    say({ t: "put", text });
    note("It is in the clipboard of the machine. Paste it there");
  }
  async function give() {
    let text;
    try { text = await navigator.clipboard.readText(); } catch {
      const area = h("textarea", { name: "text", rows: 5, spellcheck: "false" });
      openDialog("Copy to the machine", [h("p", {}, "This browser does not let the page read your clipboard. Paste the text here."), area], "Copy to the machine", async (f) => put(f.get("text")));
      return area.focus();
    }
    put(text);
    canvas.focus();
  }
  const take = () => say({ t: "fetch" });
  async function taken(text) {
    if (text === known) return;
    try { await navigator.clipboard.writeText(text); known = text; note("Copied from the machine"); } catch {
      const area = h("textarea", { rows: 5, readonly: true, spellcheck: "false" });
      area.value = text;
      openDialog("Copied in the machine", [h("p", {}, "This browser does not let the page change your clipboard by itself."), area], "Select it", async () => { area.select(); document.execCommand("copy"); });
      area.select();
    }
  }
  canvas.addEventListener("focus", async () => {
    if (!sharing()) return;
    // Where the browser would ask each time, it is better by hand.
    const may = await navigator.permissions?.query({ name: "clipboard-read" }).catch(() => null);
    if (may?.state !== "granted") return;
    const text = await navigator.clipboard.readText().catch(() => "");
    if (text && text !== known) put(text);
  });
  const clipButton = btn([icon("copy"), "Clipboard"], () => below(clipButton, [
    { label: "Copy mine to the machine", icon: "copy", run: give },
    { label: "Copy the one of the machine", icon: "copy", why: !st.copied && "No text was copied inside since this was opened", run: take },
    null,
    { label: "Share it while I use this machine", on: saved(shareKey) === "on", run: async () => {
      const on = saved(shareKey) !== "on";
      save(shareKey, on ? "on" : "");
      // The browser asks for its permission now, that it was wanted.
      if (on) { known = await navigator.clipboard?.readText().catch(() => null) ?? null; if (known) { const t = known; known = null; put(t); } }
    } },
  ]), "", { "aria-haspopup": "menu", hidden: true });

  /** What is lost with this system, once it has had time to start. */
  function notes() {
    const v = vm(), list = v && open && v.status === "running" && Date.now() / 1000 - (v.started ?? 0) > 120 ? lacks(v, { ...st, deaf }) : [];
    without.hidden = !list.length;
    if (list.length) without.replaceChildren(`Here ${list.join("; ")}. `, ...(!isWindows(v) ? [] : st.tools === false ? [btn("Get its tools", () => toolsDisc(v), "plain")] : deaf && st.files && v.settings.screen?.card === "virtio" ? [btn("Repair it", () => sizeHelper(sendFile), "plain")] : []));
  }
  const noting = setInterval(notes, 10000);

  // ---- Sound, off until it is asked for ----

  let audio = null, next = 0;
  function play([left, right]) {
    if (!audio) return;
    const now = audio.currentTime;
    // What piled up is not worth being late for the rest.
    if (next > now + 0.4) return;
    if (next < now + 0.01) next = now + 0.06;
    const b = audio.createBuffer(2, left.length, 48000), src = audio.createBufferSource();
    b.copyToChannel(left, 0);
    b.copyToChannel(right, 1);
    src.buffer = b;
    src.connect(audio.destination);
    // The clock of a machine may run faster than ours: a little faster too, before it adds up.
    const speed = 1 + Math.min(0.06, Math.max(0, next - now - 0.1) * 0.5);
    src.playbackRate.value = speed;
    src.start(next);
    next += b.duration / speed;
  }
  function hear(on) {
    if (on === Boolean(audio)) return;
    if (on) { audio = new AudioContext({ sampleRate: 48000, latencyHint: "interactive" }); audio.resume(); } else { audio.close(); audio = null; }
    say({ t: "sound", on });
    note(on ? "The sound of the machine is on" : "The sound of the machine is off");
  }

  // ---- Files, through the tools of the machine ----

  let file = null;
  const picker = h("input", { type: "file", hidden: true, onchange: () => { if (picker.files[0]) sendFile(picker.files[0]); picker.value = ""; } });
  function sendFile(f) {
    if (!mine()) return note("You do not have the keyboard of the machine");
    if (!st.files) return fail(new Error(st.tools === undefined || st.tools === null ? "This machine has no port for its tools: turn on \"Clipboard and size\" in its settings" : "The tools of its system do not answer inside, so it cannot take files"));
    if (file) return note("Another file is on its way");
    file = { f, sent: 0, gone: 0, reading: false };
    say({ t: "file", name: f.name, size: f.size });
    onFile();
  }
  const stopFile = btn("Cancel", () => { say({ t: "file-stop" }); file = null; note("The file was not sent"); }, "plain");
  function onFile() {
    if (!file) return;
    const { f, gone } = file;
    // The last byte of an application is not the end of it.
    if (isPhone() && gone >= f.size && /\.apk$/i.test(f.name)) line.replaceChildren(`Installing ${f.name}…`);
    else line.replaceChildren(`Sending ${f.name}, ${Math.floor((gone / Math.max(1, f.size)) * 100)}% `, stopFile);
  }
  async function pump() {
    const x = file;
    if (!x?.wanted || x.reading) return;
    x.reading = true;
    try {
      // Never far ahead of what the machine takes.
      while (file === x && x.sent < x.f.size && x.sent - x.gone < 4 * 65536) {
        const part = new Uint8Array(await x.f.slice(x.sent, x.sent + 65536).arrayBuffer());
        if (file !== x) return;
        const m = new Uint8Array(part.length + 1);
        m[0] = 6;
        m.set(part, 1);
        x.sent += part.length;
        worker.postMessage(m.buffer, [m.buffer]);
      }
    } catch { say({ t: "file-stop" }); file = null; fail(new Error("The file could not be read")); } finally { x.reading = false; }
  }
  function filed(m) {
    if (!file) return;
    if (m.why) { const name = file.f.name; file = null; tell(); return fail(new Error(`${name} was not sent. ${String(m.why).slice(0, 200)}`)); }
    file.wanted ||= Boolean(m.wanted);
    file.gone = Number(m.gone) || 0;
    if (m.saved) { const name = file.f.name; file = null; return note(isPhone() ? /\.apk$/i.test(name) ? `${name} is installed` : `${name} is in its downloads` : `${name} is in the machine, on its desktop or in its downloads`); }
    onFile();
    pump();
  }
  // ---- And out of an Android, one that the person chooses: it can give none by itself ----

  let coming = null;
  function listed(list) {
    if (!list.length) return note("There is nothing in its downloads");
    openDialog("Take a file out", [
      h("p", {}, "These are in the downloads of the machine, the last ones first. It is kept in the downloads of this computer. If you do not trust the machine, do not open it."),
      select("File", "name", list.map((f) => [String(f.name), `${f.name}, ${bytes(Number(f.size) || 0)}`])),
    ], "Take it out", async (f) => {
      if (coming) throw new Error("Another file is on its way");
      const name = f.get("name");
      coming = taking((at) => say({ t: "piece", name, at }), (part) => { line.textContent = `Taking ${name}, ${Math.floor(part * 100)}%`; });
      coming.all.then((blob) => { download(blob, name); note(`${name} is in your downloads`); }, fail).finally(() => { coming = null; });
    });
  }
  box.addEventListener("dragover", (e) => { if (e.dataTransfer.types.includes("Files")) { e.preventDefault(); box.classList.add("over"); } });
  box.addEventListener("dragleave", () => box.classList.remove("over"));
  box.addEventListener("drop", (e) => { e.preventDefault(); box.classList.remove("over"); if (e.dataTransfer.files[0]) sendFile(e.dataTransfer.files[0]); });

  // ---- The keyboard of a phone ----

  let phoneOn = false, latched = new Set();
  const strokesNow = (list) => { const with_ = [...latched]; latched.clear(); paint(); type(list.map((k, i) => (i ? k : [...with_, ...k]))); };
  phone.addEventListener("beforeinput", async (e) => {
    e.preventDefault();
    layout ??= await guess();
    if (/^delete/.test(e.inputType)) strokesNow([[/Forward/.test(e.inputType) ? "Delete" : "Backspace"]]);
    else if (e.inputType === "insertLineBreak" || e.inputType === "insertParagraph") strokesNow([["Enter"]]);
    else if (e.data && isPhone()) writeAll(e.data);
    else if (e.data) {
      const { out, cannot } = strokes(e.data, layout, isWindows(vm()));
      if (out.length) strokesNow(out);
      if (cannot.length) line.textContent = `The keyboard of the machine does not have ${cannot.join(" ")}`;
    }
    // Something to delete, or some keyboards say nothing.
    phone.value = "  ";
  });
  const softKey = (label, code, hold) => {
    const b = btn(label, () => {
      if (hold) { latched.has(code) ? latched.delete(code) : latched.add(code); paint(); } else strokesNow([[code]]);
      if (phoneOn) phone.focus({ preventScroll: true });
    }, "", hold ? { "aria-pressed": "false" } : {});
    b.addEventListener("pointerdown", (e) => e.preventDefault());
    b.dataset.code = hold ? code : "";
    return b;
  };
  function paint() { for (const b of strip.children) if (b.dataset.code) b.setAttribute("aria-pressed", String(latched.has(b.dataset.code))); }
  strip.append(softKey("Esc", "Escape"), softKey("Tab", "Tab"), softKey("Ctrl", "ControlLeft", true), softKey("Alt", "AltLeft", true), softKey("Shift", "ShiftLeft", true), softKey("Win", "MetaLeft", true),
    softKey("←", "ArrowLeft"), softKey("↓", "ArrowDown"), softKey("↑", "ArrowUp"), softKey("→", "ArrowRight"), softKey("Del", "Delete"), softKey("Home", "Home"), softKey("End", "End"), softKey("PgUp", "PageUp"), softKey("PgDn", "PageDown"));
  /** What is typed on a phone depends on the keyboard that the machine believes to have, and that is a guess. */
  const layoutButton = btn("", () => openDialog("Keyboard of the machine", [
    h("p", {}, "The one that is set inside. With another one, some characters come out as others."),
    select("Keyboard", "layout", layouts, layout),
  ], "Use it", (f) => { layout = f.get("layout"); save(layoutKey, layout); sayLayout(); }));
  async function sayLayout() {
    layout ??= await guess();
    layoutButton.textContent = layout.toUpperCase();
    layoutButton.setAttribute("aria-label", `Keyboard of the machine: ${layouts.find(([id]) => id === layout)?.[1]}`);
  }
  const phoneButton = btn("Keyboard", () => {
    phoneOn = !phoneOn;
    strip.hidden = !phoneOn;
    el.classList.toggle("typing", phoneOn);
    if (phoneOn && !isPhone()) { strip.prepend(layoutButton); sayLayout(); }
    tell();
    phoneButton.setAttribute("aria-pressed", String(phoneOn));
    phone.value = "  ";
    phoneOn ? phone.focus({ preventScroll: true }) : phone.blur();
  }, "touch", { "aria-pressed": "false" });

  // ---- Around it ----

  const full = async () => {
    try {
      await el.requestFullscreen();
      // With it Alt+Tab, Ctrl+W and the Windows key get to the machine, where the browser allows it.
      await navigator.keyboard?.lock?.();
    } catch { /* it stays as it was */ }
    canvas.focus();
  };
  const fullButton = btn([icon("full"), "Full screen"], () => (document.fullscreenElement ? document.exitFullscreen() : full()));
  const onFull = () => { fullButton.lastChild.textContent = document.fullscreenElement === el ? "Leave full screen" : "Full screen"; if (!document.fullscreenElement) navigator.keyboard?.unlock?.(); place(); follow(); };
  document.addEventListener("fullscreenchange", onFull);
  function download(blob, name = `${vm()?.settings.name ?? "machine"}-${new Date().toISOString().slice(0, 19).replace(/[T:]/g, "-")}.png`) {
    if (!blob) return fail(new Error("The picture could not be saved"));
    const u = URL.createObjectURL(blob);
    h("a", { href: u, download: name }).click();
    setTimeout(() => URL.revokeObjectURL(u), 10000);
  }
  async function small() {
    const video = h("video", { muted: true, playsinline: true });
    video.srcObject = canvas.captureStream();
    await video.play();
    await video.requestPictureInPicture();
    video.addEventListener("leavepictureinpicture", () => video.srcObject.getTracks().forEach((t) => t.stop()));
  }
  const pick = (key, value) => () => { save(key, value); zoom = 1; place(); asked = ""; follow(); };
  const more = btn(icon("more"), () => {
    below(more, [
      { label: "Fit in its place", on: fits(), run: pick(fitKey, "fit") },
      { label: "Point by point", on: !fits(), run: pick(fitKey, "own") },
      null,
      !isAndroid(vm()) && { label: "The machine takes this size", on: follows() && st.resizes !== false, why: st.resizes === false && "The video card of this machine, or its driver, does not change size when it is asked to", run: pick(followKey, follows() ? "off" : "on") },
      { label: "Always exact, even if it is slower", on: exact, run: () => { exact = !exact; say({ t: "exact", on: exact }); } },
      null,
      { label: "Sound", on: Boolean(audio), why: !vm()?.settings.screen?.sound && "It has no sound card (Hardware, Edit)", run: () => hear(!audio) },
      { label: "Send a file…", icon: "plus", why: !mine() ? "You do not have its keyboard" : !st.files && "The tools of its system do not answer inside", run: () => picker.click() },
      isPhone() && { label: "Take a file out…", icon: "save", why: !mine() && "You do not have its keyboard", run: () => say({ t: "files" }) },
      { label: "Text console", icon: "log", run: text },
      own && { label: "Open in its own window", icon: "vm", run: own },
      document.pictureInPictureEnabled && { label: "Small, over other windows", icon: "camera", why: !size && "There is no picture yet", run: () => small().catch(fail) },
      { label: "Save a picture of it", icon: "camera", why: !size && "There is no picture yet", run: () => worker.postMessage({ t: "photo" }) },
    ].filter((x) => x !== false && x !== undefined));
  }, "square", { "aria-label": "More about the screen", title: "More about the screen", "aria-haspopup": "menu" });
  [textButton, clipButton, fullButton].forEach((b) => b.classList.add("slim"));
  fullButton.classList.add("full");
  // Safari of an iPhone only has it for videos.
  fullButton.hidden = !document.fullscreenEnabled;
  bar.append(phoneButton, keysButton, textButton, clipButton, fullButton, more, larger);

  function stop() {
    if (stopped) return;
    keys.stop();
    stopped = true;
    on = false;
    clearTimeout(resting); clearTimeout(later); clearInterval(noting);
    worker.terminate();
    audio?.close();
    coming?.stop("The screen was closed");
    removeEventListener("blur", away);
    document.removeEventListener("paste", pasted);
    seen.disconnect(); near.disconnect();
    document.removeEventListener("visibilitychange", look);
    document.removeEventListener("visibilitychange", tellClock);
    document.removeEventListener("fullscreenchange", onFull);
    globalThis.visualViewport?.removeEventListener("resize", room);
    if (pointerUrl) URL.revokeObjectURL(pointerUrl);
  }
  const el = h("div", { class: "view" }, box, phoneBar, strip, bar, without, picker);
  globalThis.visualViewport?.addEventListener("resize", room);
  tell();
  return {
    el, stats, say, stop, keys,
    get state() { return st; },
    setRunning(r, why) {
      if (stopped || r === on && r) return;
      on = r;
      if (!r) { size = null; ended = ""; veiled(why); } else veiled("Connecting…");
      look();
    },
  };
}
