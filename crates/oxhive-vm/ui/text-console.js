// The serial port of a machine as text: what it said since it was started, and where to answer.

import { btn, h, icon } from "./lib.js";
import { createTerminal } from "./terminal.js";

/** `screen()` goes back to the screen. */
export function textConsole(at, { vm, screen }) {
  const line = h("span", { class: "muted grow", role: "status" });
  let ws = null, on = false, tries = 0, timer = 0, any = false, stopped = false, ctrl = false;
  const raw = new TextEncoder();
  const term = createTerminal({ send: (t) => {
    if (ws?.readyState !== WebSocket.OPEN) return;
    if (ctrl && t.length === 1) { const c = t.toUpperCase().charCodeAt(0); if (c >= 64 && c < 96) t = String.fromCharCode(c - 64); ctrl = false; hold.setAttribute("aria-pressed", "false"); }
    const b = raw.encode(t);
    // In pieces, and the server waits for a guest that reads slowly.
    for (let i = 0; i < b.length; i += 4096) ws.send(b.slice(i, i + 4096));
  } });
  const say = (text) => { line.textContent = text; };

  function connect() {
    clearTimeout(timer);
    if (!on || ws || stopped) return;
    const url = new URL(`/api${at}/serial`, location.href);
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    const s = ws = new WebSocket(url);
    let end = "";
    s.binaryType = "arraybuffer";
    // All that is remembered comes again.
    s.onopen = () => { term.reset(); any = false; say("Nothing was written yet. Press Enter: if the system uses this port, it answers"); };
    s.onmessage = (e) => {
      if (typeof e.data !== "string") { tries = 0; if (!any) { any = true; say("Typing goes to the machine. Ctrl+Alt leaves it"); } return term.write(new Uint8Array(e.data)); }
      let m;
      try { m = JSON.parse(e.data); } catch { return; }
      if (m.t === "end" || m.t === "none") end = String(m.why).slice(0, 300);
    };
    s.onclose = () => {
      if (ws !== s) return;
      ws = null;
      say(`${end || "The connection was cut"}. Trying again…`);
      if (on && !stopped) timer = setTimeout(connect, end ? 5000 : Math.min(5000, 250 * 2 ** tries++));
    };
  }
  const key = (label, text) => btn(label, () => { ws?.readyState === WebSocket.OPEN && ws.send(raw.encode(text)); term.focus(); });
  const hold = btn("Ctrl", () => { ctrl = !ctrl; hold.setAttribute("aria-pressed", String(ctrl)); term.focus(); }, "", { "aria-pressed": "false" });
  const strip = h("div", { class: "strip only-touch", role: "toolbar", "aria-label": "Keys for the machine" }, key("Esc", "\x1b"), key("Tab", "\t"), hold, key("←", "\x1b[D"), key("↓", "\x1b[B"), key("↑", "\x1b[A"), key("→", "\x1b[C"));
  [...strip.children].forEach((b) => b.addEventListener("pointerdown", (e) => e.preventDefault()));
  function keep() {
    const u = URL.createObjectURL(new Blob([term.text(), "\n"], { type: "text/plain" }));
    h("a", { href: u, download: `${vm()?.settings.name ?? "machine"}.txt` }).click();
    setTimeout(() => URL.revokeObjectURL(u), 10000);
  }
  const fit = btn("Fit", () => { const [c, r] = term.size; ws?.readyState === WebSocket.OPEN && ws.send(raw.encode(` stty cols ${c} rows ${r}\r`)); term.focus(); }, "", { title: "Types an order (stty) that tells the system the size of this window. For when a session is open" });
  const el = h("div", { class: "view text" }, h("div", { class: "screen" }, term.el), strip, h("footer", {}, line,
    btn([icon("search"), "Search"], () => term.find()), fit, btn([icon("save"), "Save"], keep), btn([icon("vm"), "Screen"], screen)));
  return {
    el, text: true,
    setRunning(r, why) {
      if (r === on && r) return;
      on = r;
      if (r) connect(); else { clearTimeout(timer); const s = ws; ws = null; s?.close(); say(why); }
    },
    focus: term.focus,
    stop() { stopped = true; on = false; clearTimeout(timer); const s = ws; ws = null; s?.close(); term.stop(); },
  };
}
