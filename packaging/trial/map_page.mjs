// The map of the networks, looked at in the page of a real node. It is the part `map` of networks.py, which says in its input what to do
// next, because it pulls the cables meanwhile. Each line is `STEP {…}`.
//
//   PASSWORD=… PAGE=http://127.0.0.1:PORT node packaging/trial/map_page.mjs
import { createInterface } from "node:readline";
import { trial } from "./page.mjs";

const { PAGE, PASSWORD } = process.env;
/** All that is said, also to who does not see the drawing: a text may be in two lines there. */
const WORDS = `const main = document.querySelector("main"); return [main.innerText, ...[...main.querySelectorAll("svg.map .piece, svg.map .fault")].map((e) => e.getAttribute("aria-label") ?? "")].join("\\n")`;

await trial("the map of a real node", { url: PAGE }, async (p) => {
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
    /** The drawing as it would be saved, with nothing of what is not seen. */
    async keep() {
      await at("");
      const text = await p.js(`let got = null; const make = URL.createObjectURL; URL.createObjectURL = (b) => { got = b; return make.call(URL, b); };
        button("Save or print").click(); await new Promise((r) => setTimeout(r, 300)); button("Save as SVG").click(); await new Promise((r) => setTimeout(r, 300)); URL.createObjectURL = make; return got && await got.text()`);
      p.check("it is saved as SVG", text?.startsWith("<svg") && text.includes("cams"), text?.slice(0, 300));
      p.check("without links nor what is only said to who does not see it", text && !/href|aria-|data-|class=/.test(text), text?.match(/.{60}(href|aria-|data-|class=).{60}/)?.[0]);
    },
  };
  await p.signIn(PASSWORD);
  console.log("READY");
  for await (const line of createInterface({ input: process.stdin })) {
    const [what, ...rest] = line.split(" ");
    try { await steps[what](JSON.parse(rest.join(" ") || "{}")); } catch (e) { p.check(line, false, e.message); await p.shot(`real-failed-${what}.png`); }
    console.log("DONE");
  }
  p.check("the page has no faults of its own", !p.errors.some((e) => /TypeError|ReferenceError/.test(e)), p.errors.join("; "));
});
process.exit();
