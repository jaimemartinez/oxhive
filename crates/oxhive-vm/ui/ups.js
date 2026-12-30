// The battery of the node: what its UPS says, and what the node does when the current goes.

import { api, ask, btn, duration, field, h, head, openDialog, plural, redraw, select, state } from "./lib.js";
import { meter } from "./widgets.js";
import { me } from "./users.js";
import { secondStep } from "./passkeys.js";
import { off } from "./steps.js";

const NOW = { mains: ["running", "There is current"], battery: ["warn", "On battery"], unknown: ["warn", "Not known"], waiting: ["stopped", "Not asked yet"] };
const number = (n) => (Number.isFinite(n) ? n : null);

/** What another node says is only taken with the shape that the page expects. */
async function loadUps(N) {
  const v = await api(`${N.base}/ups`).catch((e) => ({ failed: N.base && e.status === 404 ? "That node runs an older version, which does not know of batteries" : e.message }));
  const w = v.watch, n = v.now, r = n?.reading;
  N.ups = v.failed ? v : { problem: v.problem ? String(v.problem) : null,
    watch: w ? { host: String(w.host), port: Number(w.port), name: String(w.name), minutes: number(w.minutes), off: w.off === true } : null,
    now: n ? { state: Object.hasOwn(NOW, n.state) ? n.state : "unknown", error: n.error ? String(n.error) : null, refused: n.refused ? String(n.refused) : null, told: number(n.told), since: number(n.on_battery_for), charge: number(r?.charge), left: number(r?.left), replace: r?.replace === true } : null };
}

const does = (w) => (!w.off ? "Only tells it. The node stays on until the battery ends" : w.minutes ? `Shuts the machines down and goes off after ${plural(w.minutes, "minute")} on battery, or before if little is left` : "Shuts the machines down and goes off when little battery is left");

export function upsPage(N) {
  const out = h("div");
  let asked = 0, drawn = "";
  const again = async () => { asked = Date.now(); await loadUps(N); draw(); };

  function change() {
    const w = N.ups.watch, second = secondStep(me());
    openDialog(w ? "Change the UPS" : "Use a UPS", [
      h("p", {}, "The node asks a server of NUT (Network UPS Tools). It may be this node, a NAS or a firewall: whatever has the cable of the UPS."),
      field("Server", "host", { value: w?.host ?? "", placeholder: "192.0.2.10, or localhost for this node", autocomplete: "off", spellcheck: "false", maxlength: 253 }),
      field("Name of the UPS there", "name", { value: w?.name ?? "ups", autocomplete: "off", spellcheck: "false", maxlength: 64, pattern: "[A-Za-z0-9._\\-]+", title: "Letters, digits, '.', '-' or '_'" }),
      field("Port", "port", { type: "number", min: 1, max: 65535, value: w?.port ?? 3493 }),
      select("When the current goes", "then", [["low", "Go off when little battery is left"], ["minutes", "Go off after some minutes, or before if little is left"], ["tell", "Only tell it"]], !w ? "low" : !w.off ? "tell" : w.minutes ? "minutes" : "low"),
      field("Minutes on battery", "minutes", { type: "number", min: 1, max: 1440, value: w?.minutes ?? 5, required: false, title: "Only if it goes off after some minutes" }),
      h("p", { class: "muted" }, "Going off takes up to 5 minutes, because the machines shut down first. The battery has to last that long when it begins."),
      second.fields,
    ], "Save", async (f) => {
      const then = f.get("then"), minutes = then === "minutes" ? Number(f.get("minutes")) || null : null;
      if (then === "minutes" && !minutes) throw new Error("Write after how many minutes it goes off");
      const watch = { host: f.get("host").trim(), port: Number(f.get("port")), name: f.get("name").trim(), minutes, off: then !== "tell" };
      const proof = await second.prove(f);
      await api(`${N.base}/ups/watch`, { method: "PUT", body: { watch, proof } });
      await again();
    });
  }
  const forget = () => ask("Stop using the UPS", "The node does not know any more when the current goes, and falls with the battery.", "Stop using it", async () => { await api(`${N.base}/ups`, { method: "DELETE" }); await again(); });

  function draw() {
    const u = N.ups, key = JSON.stringify([u, u.now?.since && Math.floor(u.now.since / 60)]);
    if (key === drawn) return;
    drawn = key;
    if (u.failed) { redraw(out, [off("It is not known how the battery is", u.failed, "The machines are not affected.")]); return; }
    const n = u.now, w = u.watch;
    if (!w) {
      redraw(out, [u.problem && h("p", { class: "bad" }, `${u.problem}. Write it again.`), h("section", { class: "panel" }, h("header", {}, h("h2", {}, "No UPS")),
        h("p", {}, "With a UPS that this node can ask, the machines are shut down before the battery ends, and somebody is told. Without it, a power cut ends them all at once."),
        h("div", { class: "line" }, btn("Use a UPS…", change, "primary")))]);
      return;
    }
    const facts = [["State", state(...NOW[n.state])], n.since !== null && ["On battery for", duration(n.since)],
      n.charge !== null && ["Battery", h("span", { class: "use" }, h("span", {}, `${n.charge}%`), meter(n.charge))], n.left !== null && ["It would last", `${duration(n.left)}, as it reckons`],
      ["When the current goes", does(w)], ["Server", `${w.name} at ${w.host}, port ${w.port}`]].filter(Boolean);
    redraw(out, [n.told !== null && !n.refused && h("p", { class: "bad" }, "The node is going off."), n.refused && h("p", { class: "bad" }, `The node could not go off: ${n.refused}.`),
      n.error && h("p", { class: "bad" }, `It does not answer now: ${n.error}.`), n.replace && h("p", { class: "bad" }, "The UPS says that its battery has to be changed."),
      h("section", { class: "panel" }, h("dl", { class: "facts" }, facts.map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v)))),
        h("div", { class: "line" }, btn("Change…", change), btn("Stop using it…", forget)))]);
  }
  return {
    el: [head("UPS", h("p", { class: "muted" }, "The battery that keeps this node on when the current goes")), out],
    async update() { if (!N.ups || Date.now() - asked > 5000) await again(); },
  };
}
