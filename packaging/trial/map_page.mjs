// The map of the networks, looked at in the page of a real node. It is the part `map` of networks.py, which says in its input what to do
// next, because it pulls the cables meanwhile. Each line is `STEP {…}`. The part `draw` draws upon it, and does the same with the forms.
//
//   PASSWORD=… PAGE=http://127.0.0.1:PORT node packaging/trial/map_page.mjs
import { createInterface } from "node:readline";
import { hand } from "./draw.mjs";
import { trial } from "./page.mjs";

const { PAGE, PASSWORD, WHO = "admin" } = process.env;
/** All that is said, also to who does not see the drawing: a text may be in two lines there. */
const WORDS = `const main = document.querySelector("main"); return [main.innerText, ...[...main.querySelectorAll("svg.map .piece, svg.map .fault")].map((e) => e.getAttribute("aria-label") ?? "")].join("\\n")`;

await trial("the map of a real node", { url: PAGE, size: [1440, 900] }, async (p) => {
  const d = hand(p);
  let began = 0;
  const written = async (fields = {}, submit = "Continue") => { for (const [k, v] of Object.entries(fields)) await p.write(k, v, { in: "dialog" }); await p.press(submit, { in: "dialog" }); };
  const said = () => p.js(WORDS);
  async function sees({ sees = [], hides = [], seconds = 60, shot }) {
    let text = "", left = [];
    for (const end = Date.now() + seconds * 1000; ;) {
      text = await said().catch(() => "");
      left = [...sees.filter((t) => !text.includes(t)).map((t) => `it does not say "${t}"`), ...hides.filter((t) => text.includes(t)).map((t) => `it still says "${t}"`)];
      if (!left.length || Date.now() > end) break;
      await p.sleep(500);
    }
    p.check(`it says ${[...sees, ...hides.map((t) => `no more ${t}`)].join("; ")}`, !left.length, `${left.join("; ")}\n${text}`);
    if (shot) await p.shot(`real-${shot}.png`);
  }
  const at = async (key) => { await p.go(`${PAGE}/#/networks/map${key ? `/${key}` : ""}`); await p.sleep(1500); };
  const steps = {
    async at({ key, ...what }) { await at(key); await sees(what); },
    /** Wide and narrow, light and dark. */
    async pictures({ key, name }) {
      for (const [size, width, height, phone] of [["wide", 1280, 800, false], ["narrow", 390, 844, true]]) for (const dark of [false, true]) {
        await p.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: phone ? 2 : 1, mobile: phone });
        await p.send("Emulation.setTouchEmulationEnabled", { enabled: phone, maxTouchPoints: 5 });
        await p.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: dark ? "dark" : "light" }] });
        await at(key);
        await p.sleep(2500);
        await p.shot(`real-${name}-${size}-${dark ? "dark" : "light"}.png`);
        p.check(`${name}, ${size}: nothing is wider than the window`, await p.js(`return document.documentElement.scrollWidth <= innerWidth + 1`));
      }
      await p.send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
      await p.send("Emulation.setTouchEmulationEnabled", { enabled: false });
      await p.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "light" }] });
    },
    async talk({ key, ...what }) { await at(key); await p.press("Who speaks with whom"); await sees(what); await p.press("Who speaks with whom"); },
    async see({ from, to, service, ...what }) {
      await at("see");
      await p.write("From", from);
      await p.write("To", to);
      await p.write("On", service);
      await p.press("Check");
      await sees(what);
    },
    /** By the button, and only when what it says has been read. */
    async move({ key, card, to, says }) {
      await at(key);
      await p.press("Move a card…", { seconds: 60 });
      await p.write("Card", card);
      await p.write("To the network", to);
      await p.press("Go on", { in: "dialog" });
      await p.see("A card goes from", 30);
      await p.sleep(1000);
      const text = await p.text("dialog");
      p.check("it says first what would change", says.every((t) => text.includes(t)), text);
      await p.shot("real-move.png");
      await p.press("Save");
      await p.closed(60);
    },
    // ---- Drawing ----
    async edit() { await p.go(`${PAGE}/#/networks/map/edit`); await d.ready(); await p.sleep(1500); },
    /** A piece from above, pressed, or dragged onto another one. */
    async piece({ what, on, fields, submit }) {
      if (on) { const to = await d.mid(on); await p.drag(await p.js(`const r = document.querySelector("[data-new=${what}]").getBoundingClientRect(); return [r.x + 20, r.y + 10]`), to); } else await p.click(`[data-new=${what}]`);
      await written(fields, submit);
      await p.closed();
    },
    /** One card dropped on another. */
    async group({ card, on, fields }) { const a = await d.mid(card); await p.drag(a, await d.mid(on)); await written(fields); await p.closed(); },
    async pull({ from, to, fields, says }) {
      let tip = "";
      await d.pull(from, to, { over: async () => { tip = await d.still(); } });
      if (fields) { await written(fields, "Connect"); await p.closed(); }
      if (says) p.check(`it says "${says}"`, tip.includes(says) || (await d.said()).includes(says), `${tip} | ${await d.said()}`);
    },
    /** The end of a line that is of the network goes to another one, or to nowhere. */
    async end({ a, b, to }) {
      // Over the titles of the columns there is never a piece.
      await d.mid(b); const free = await p.js(`const r = document.querySelector("svg.drawing").getBoundingClientRect(); return [r.x + r.width / 2, r.y + 6]`), from = await d.line(a, b, 0.6); await p.drag(from, to ? await d.mid(to) : free); },
    async drawn({ sees = [], hides = [], shot, seconds = 20 }) {
      let text = "", left = [];
      for (const end = Date.now() + seconds * 1000; ;) {
        text = `${await d.changes()}\n${await d.said()}\n${await said()}`;
        left = [...sees.filter((t) => !text.includes(t)), ...hides.filter((t) => text.includes(t)).map((t) => `no ${t}`)];
        if (!left.length || Date.now() > end) break;
        await p.sleep(400);
      }
      p.check(`the drawing says ${[...sees, ...hides.map((t) => `no more ${t}`)].join("; ")}`, !left.length, `${left.join("; ")}\n${text}`);
      if (shot) await p.shot(`real-${shot}.png`);
    },
    async press({ name, dialog }) { await p.press(name, { in: dialog ? "dialog" : undefined, seconds: 30 }); await p.sleep(400); },
    /** Reviews it and applies it, until it is done or it stops. */
    async apply({ says = [], ends = "Applied", seconds = 120, shot, already, submit = "Apply" }) {
      const since = Date.now();
      if (!already) await p.js(`[...document.querySelectorAll("main button")].find((b) => b.textContent.startsWith("Review and apply")).scrollIntoView({ block: "center" })`).then(() => p.click(".head button.primary"));
      await p.until("nothing is reviewed", `return document.querySelector("dialog[open] .steps") !== null`, 40);
      await p.sleep(400);
      const text = await p.text("dialog");
      p.check(`before it is applied it says ${says.join("; ") || "what it does"}`, says.every((t) => text.includes(t)), text);
      console.log(`      reviewed: ${text.replace(/\s+/g, " ").slice(0, 900)}`);
      if (shot) await p.shot(`real-${shot}-review.png`);
      await p.press(submit, { in: "dialog" });
      await p.until(`it does not end with ${ends}`, `return document.querySelector(".heard").textContent.startsWith(${JSON.stringify(ends)})`, seconds);
      console.log(`      ${await d.said()} (${((Date.now() - since) / 1000).toFixed(1)} s with the review)`);
      await p.sleep(500);
      if (shot) await p.shot(`real-${shot}.png`);
    },
    // ---- The same with the forms ----
    async form_group({ cards, fields }) { await p.go(`${PAGE}/#/networks`); await p.sleep(1500); await p.press("Group cards…", { seconds: 60 }); for (const c of cards) if (!(await p.js(`return document.querySelector("dialog input[name=card][value=${c}]").checked`))) await p.click(`dialog label|${c}`); await written(fields); await steps.form_apply(); },
    async form_network({ fields }) { await p.go(`${PAGE}/#/networks`); await p.sleep(1500); await p.press("New network…", { seconds: 60 }); await written(fields); await steps.form_apply(); },
    async form_apply() {
      await p.until("it is not reviewed", `return document.querySelector("dialog[open]")?.textContent.includes("This will be done on the node")`, 40);
      await p.press("Apply", { in: "dialog" });
      await p.closed(90);
      await p.until("nobody keeps it", `const v = await (await fetch("/api/networks")).json(); return v.data && !v.data.pending`, 60);
    },
    async form_card({ id, network }) {
      await p.go(`${PAGE}/#/vm/${id}`);
      p.done.presses++;
      await p.press("Edit…", { seconds: 30 });
      await p.press("Add card", { in: "dialog" });
      const last = (name) => `dialog .cards .card:last-child select[name=${name}]`;
      await p.fill(last("net"), "Network");
      await p.fill(last("network"), network);
      await p.press("Save", { in: "dialog" });
      await p.closed(60);
    },
    /** What a hand did since the last time. */
    async count({ what }) {
      if (what) console.log(`COUNT ${what}: ${p.done.presses} presses, ${p.done.drags} drags, ${p.done.fields} fields, ${((Date.now() - began) / 1000).toFixed(0)} s`);
      Object.assign(p.done, { presses: 0, drags: 0, fields: 0 });
      began = Date.now();
    },
    /** The drawing as it would be saved, with nothing of what is not seen. */
    async keep() {
      await at("");
      const text = await p.js(`let got = null; const make = URL.createObjectURL; URL.createObjectURL = (b) => { got = b; return make.call(URL, b); };
        button("Save or print").click(); await new Promise((r) => setTimeout(r, 300)); button("Save as SVG").click(); await new Promise((r) => setTimeout(r, 300)); URL.createObjectURL = make; return got && await got.text()`);
      p.check("it is saved as SVG", text?.startsWith("<svg") && text.includes("cams"), text?.slice(0, 300));
      p.check("without links nor what is only said to who does not see it", text && !/href|aria-|data-|class=/.test(text), text?.match(/.{60}(href|aria-|data-|class=).{60}/)?.[0]);
    },
  };
  // Without a word there are only made-up nodes (map.mjs serve), to try the steps before a real one.
  if (PASSWORD) await p.signIn(PASSWORD, WHO);
  console.log("READY");
  for await (const line of createInterface({ input: process.stdin })) {
    const [what, ...rest] = line.split(" ");
    try { await steps[what](JSON.parse(rest.join(" ") || "{}")); } catch (e) { p.check(line, false, e.message); await p.shot(`real-failed-${what}.png`); }
    console.log("DONE");
  }
  p.check("the page has no faults of its own", !p.errors.some((e) => /TypeError|ReferenceError/.test(e)), p.errors.join("; "));
});
process.exit();
