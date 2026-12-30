// The drives of the system, that are a mirror: whether the node goes on if one fails now, which one is each, and changing one.

import { api, ask, attempt, btn, bytes, date, duration, field, h, openDialog, redraw, state, tell } from "./lib.js";
import { meter } from "./widgets.js";
import { everywhere, me } from "./users.js";
import { secondStep } from "./passkeys.js";
import { off } from "./steps.js";

const HOW = { good: ["running", "Good"], filling: ["warn", "Being filled"], old: ["warn", "Old, not used"], apart: ["failed", "Used apart, not used now"], gone: ["failed", "Not there"] };
const STEP = { prepare: "Looking at the new drive and dividing it", join: "Putting it in the mirror", fill: "Copying everything to it", start: "Making the node start from it" };
const texts = (l) => (Array.isArray(l) ? l.map(String).filter(Boolean) : []), number = (n) => (Number.isFinite(n) ? n : null), text = (t) => (t == null ? "" : String(t));
const drive = (d) => ({ id: text(d.id), name: text(d.name), model: text(d.model), serial: text(d.serial), size: number(d.size) ?? 0, place: text(d.place) });
/** As it is told apart from the others with the server open: what its label says, and where it is. */
const label = (d) => [d.model || d.name || "Drive", d.serial && `serial number ${d.serial}`].filter(Boolean).join(", ");
const size = (b) => { const [n, unit] = [[1e12, "TB"], [1e9, "GB"]].find((u) => b >= u[0]) ?? [1e6, "MB"]; return `${(b / n).toFixed(1).replace(/\.0$/, "")} ${unit}`; };
const where = (d) => [size(d.size), d.place, d.name].filter(Boolean).join(", ");

/** What another node says is only taken with the shape that the page expects. */
export async function loadMirror(N) {
  if (!everywhere("administrator")) { N.mirror = { state: "hidden" }; return; }
  const v = await api(`${N.base}/drives/mirror`, { signal: AbortSignal.timeout(45000) }).catch((e) => (N.base && [403, 404].includes(e.status) ? { state: "hidden" } : { state: "error", message: e.message }));
  const m = v.data, w = m?.work, c = m?.change;
  N.mirror = v.state !== "ok" ? { state: text(v.state), message: text(v.message) } : !Array.isArray(m?.halves) ? { state: "error", message: "The answer is not understood" } : {
    state: "ok", places: number(m.places) ?? 1, size: number(m.size) ?? 0, safe: m.safe === true, least: number(m.least) ?? 0,
    halves: m.halves.map((x) => ({ ...drive(x), there: x.name != null, how: Object.hasOwn(HOW, x.how) ? x.how : "gone", start: texts(x.start), entry: x.entry, since: number(x.since), started: x.started === true })),
    others: (Array.isArray(m.others) ? m.others : []).map((x) => ({ ...drive(x), refused: text(x.refused), holds: texts(x.holds), asks: x.asks_for ? text(x.asks_for) : null, written: text(x.written), seal: text(x.seal) })),
    work: w ? { doing: text(w.doing), done: number(w.done) ?? 0, of: number(w.of) || 1, speed: number(w.speed) ?? 0, left: number(w.left), fast: w.fast === true } : null,
    change: c ? { ...drive(c), step: text(c.step), why: text(c.why), ended: number(c.ended) } : null,
    check: { last: number(m.check?.last), found: number(m.check?.found) ?? 0, paused: m.check?.paused === true },
    says: (Array.isArray(m.says) ? m.says : []).map((s) => ({ grave: text(s.grave), text: text(s.text) })) };
}

const post = (N, what, body) => api(`${N.base}/drives/mirror/${what}`, { method: "POST", body });

/** `old`: the half whose place the new one takes. Without it, the first second drive, or one for the place that is empty. */
function put(N, old, again) {
  const m = N.mirror, second = secondStep(me()), here = old && old.how === "good", list = m.others.slice().sort((a, b) => Boolean(a.refused) - Boolean(b.refused));
  const known = h("div", { class: "fields inner", hidden: true });
  let chosen = null;
  const pick = (o) => {
    chosen = o;
    known.hidden = false;
    redraw(known, [
      h("p", { class: o.holds.length > 0 && "bad" }, o.holds.length ? `It has something on it: ${o.holds.join("; ")}. All of it is erased.` : "It is empty. It is erased and divided anyway."),
      o.asks && field(o.asks === "serial" ? "The last four characters of its serial number, as its label says" : `Its size, ${o.written}`, "words", { autocomplete: "off", spellcheck: "false", maxlength: 32 }),
    ].filter(Boolean));
  };
  const rows = list.map((o) => h("label", { class: "check" }, h("input", { type: "radio", name: "drive", value: o.id, required: true, disabled: Boolean(o.refused), onchange: () => pick(o) }),
    h("span", {}, label(o), h("small", {}, ` ${where(o)}`), o.refused && h("small", {}, ` It cannot be used: ${o.refused}`))));
  const usable = list.some((o) => !o.refused);
  openDialog(!old && m.places < 2 ? "Add a second drive" : "Replace a drive of the system", [
    old && h("p", {}, here ? "The drive that goes out: " : "The drive that is replaced: ", h("strong", {}, label(old)), `, ${where(old)}.`, here ? " It is used until the new one has everything, and then it is let go and can be taken out." : ""),
    !old && m.places < 2 && h("p", {}, "The system and everything on its drive are copied to the second one while the node works. From then on either of the two can fail, and the node starts with whichever is left."),
    h("p", {}, usable ? "Choose the new drive. Look at its serial number: what it has is lost." : `There is no drive that can be used. Connect one of ${size(m.least)} or more, better of the same model as the other one, and open this again. Servers that take drives in and out while they are on find it in seconds; for the others, switch off the node first.`),
    rows.length > 0 && h("div", { class: "choices", role: "radiogroup", "aria-label": "New drive" }, rows), known, usable && second.fields,
  ].filter(Boolean), usable ? "Erase it and copy the system" : "Close", async (f) => {
    if (!usable) return;
    const proof = await second.prove(f);
    await post(N, "put", { id: chosen.id, seal: chosen.seal, words: (f.get("words") ?? "").trim(), old: here ? old.id : null, proof });
    await again();
  }, { danger: usable, only: !usable, wide: true });
}

function out(N, d, again) {
  const second = secondStep(me());
  openDialog("Stop using this drive", [
    h("p", {}, h("strong", {}, label(d)), `, ${where(d)}.`),
    h("p", {}, "The node goes on with the other one alone: if that one fails meanwhile, everything is lost. What this one has is no longer brought up to date. To change it for another one that you can connect at the same time, use Replace, which never leaves you with one."),
    second.fields,
  ], "Stop using it", async (f) => { const proof = await second.prove(f); await post(N, "out", { id: d.id, proof }); await again(); }, { danger: true });
}

function even(N, again) {
  const second = secondStep(me());
  openDialog("Make both drives the same", [
    h("p", {}, "Where they differ, one of the two is taken as good, and nobody can know which one was right. Look first at the health of both below: if one has errors, replace it instead."),
    second.fields,
  ], "Make them the same", async (f) => { const proof = await second.prove(f); await post(N, "even", { proof }); await again(); }, { danger: true });
}

/** How it is, in a line. */
function short(m) {
  if (m.halves.some((x) => x.how === "filling")) return ["warn", "Being filled: one drive has everything"];
  if (m.safe) return m.says.some((s) => s.grave !== "note") ? ["warn", "Needs a look"] : ["running", "Either drive can fail"];
  return m.places < 2 ? ["warn", "On one drive"] : ["failed", "Only one drive is left"];
}

function work(N, m, again) {
  const w = m.work;
  if (!w) return null;
  const pct = Math.floor((w.done / w.of) * 100), doing = { filling: "Copying to the new drive", comparing: "Comparing both drives", evening: "Making both drives the same" }[w.doing] ?? "Working";
  return h("div", { class: "use" }, h("span", {}, `${doing}: ${pct}%${w.speed ? `, ${bytes(w.speed)}/s` : ""}${w.left != null ? `, ${duration(w.left)} left` : ""}`), meter(pct, true),
    h("div", { class: "line" }, btn(w.fast ? "Go slowly, for the machines" : "Go as fast as it can", () => attempt(post(N, "pace", { fast: !w.fast }).then(again))),
      w.doing === "comparing" && btn("Leave it for later", () => attempt(post(N, "check", { on: false }).then(again)))),
    w.fast && h("p", { class: "muted" }, "Meanwhile the machines wait much longer for these drives."));
}

/** For the page of the drives. */
export function mirrorPanel(N) {
  const el = h("div");
  let drawn = "", asked = 0;
  const again = async () => { asked = Date.now(); await loadMirror(N); draw(); };

  function draw() {
    const m = N.mirror, key = JSON.stringify(m);
    if (key === drawn) return;
    drawn = key;
    if (m.state === "hidden" || m.state === "none") { redraw(el, []); return; }
    if (m.state !== "ok") {
      redraw(el, [off("It is not known how the drives of the system are", m.message, "The node goes on.", [["See what the service says.", "journalctl -u oxhive-mirror -n 50 --no-pager"]])]);
      return;
    }
    const busy = Boolean(m.change && m.change.ended === null), both = m.halves.filter((x) => x.how === "good").length > 1;
    const can = (x) => !busy && (x.how !== "good" ? x.how !== "filling" : both);
    const row = (x) => h("li", {}, h("div", { class: "alert-text grow" }, h("strong", {}, label(x)), h("small", {}, [where(x), x.started && "the node started from it", x.how === "gone" && x.since && `since ${date(x.since)}`].filter(Boolean).join(", ")),
      x.start.length > 0 && h("small", { class: "bad" }, `The node may not start from it: ${x.start.join("; ")}`), x.entry === false && h("small", {}, "The firmware of the server has no entry for it")),
      state(...HOW[x.how]),
      x.there && btn("Blink", () => attempt(post(N, "blink", { id: x.id }).then(() => tell("Its light goes on and off for half a minute. The other one goes on as always."))), "plain", { "aria-label": `Blink the light of ${label(x)}` }),
      m.places > 1 && can(x) && btn("Replace…", () => put(N, x, again), "", { "aria-label": `Replace ${label(x)}` }),
      m.places > 1 && !busy && x.how === "good" && both && btn("Stop using…", () => out(N, x, again), "plain", { "aria-label": `Stop using ${label(x)}` }));
    const empty = m.places > 1 && !busy && m.halves.length < 2;
    const c = m.change;
    redraw(el, [h("section", { class: "panel" },
      h("header", {}, h("h2", {}, "Drives of the system"), state(...short(m))),
      m.says.length > 0 && h("ul", { class: "notes" }, m.says.map((s) => h("li", { class: s.grave === "critical" && "bad" }, `${s.text}.`))),
      m.places < 2 && !busy && h("p", {}, "The system is on one drive. If it fails, the node and what is only on it are lost. With a second one, either of the two can fail and the node goes on."),
      busy && h("p", {}, h("strong", {}, `New drive: ${label(c)}. `), `${STEP[c.step] ?? "Working"}. The other one must not be taken out until this ends.`),
      c && c.ended !== null && c.step === "done" && m.safe && h("p", {}, `${label(c)} was put in on ${date(c.ended)}, and it has everything.`),
      c && c.step === "stopped" && h("p", { class: "bad" }, `The change of the drive stopped: ${c.why}. Nothing of the other one was touched.`),
      h("ul", {}, m.halves.map(row)), work(N, m, again),
      h("div", { class: "line" },
        m.places < 2 && !busy && btn("Add a second drive…", () => put(N, null, again), "primary"), empty && btn("Put another drive…", () => put(N, null, again), "primary"),
        both && !m.work && btn("Compare both now", () => attempt(post(N, "check", { on: true }).then(again))),
        both && !m.work && m.check.found > 0 && btn("Make them the same…", () => even(N, again))),
      m.places > 1 && h("p", { class: "muted" }, m.check.last ? `Compared the last time on ${date(m.check.last)}: ${m.check.found ? `${m.check.found} places were not the same` : "everything was the same"}. It is done by itself every month, little by little.` : "They are compared by themselves every month, little by little.")),
    ]);
  }
  return { el, async update() { if (!N.mirror || Date.now() - asked > (N.mirror.work || N.mirror.change?.ended === null ? 4000 : 20000)) await again(); else draw(); } };
}
