// The replicated location from the page, as a person does it, in a real browser. three_servers.py ("page") raises the servers,
// takes them down and calls each part in its moment:
//
//   URL=http://127.0.0.1:PORT PASSWORD=… SHOTS=FOLDER node replicated_page.mjs create | finish | watch | fallen | replace | after | waiting | stopped | decide
//
// `watch` looks at the storage page all the time, in light and in dark, and says each change of what it says, with a picture. It
// ends when there is a file SHOTS/stop. The nodes are called a, b, c and d, and the page is the one of URL's.
import { existsSync } from "node:fs";
import { open, say, sleep, trial } from "../../../../packaging/trial/page.mjs";

const { URL: url, PASSWORD, SHOTS = "." } = process.env, LOCATION = "safe";
const enter = async (p) => { if (PASSWORD) await p.signIn(PASSWORD); await p.go("/#/storage"); await p.see("Replicated between nodes", 60); };

/** What the two lists say now, and whether something of them can hardly be read. */
const READ = `
  const rows = (name) => [...document.querySelectorAll('table[aria-label="' + name + '"] tbody tr')].map((tr) => [...tr.cells].filter(seen).map((c) => clean(c.innerText)).filter(Boolean).join(" | "));
  const canvas = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
  const paint = (under, c) => { canvas.fillStyle = under; canvas.fillRect(0, 0, 1, 1); canvas.fillStyle = c; canvas.fillRect(0, 0, 1, 1); return [...canvas.getImageData(0, 0, 1, 1).data].slice(0, 3); };
  const light = (c) => { const [r, g, b] = c.map((x) => (x /= 255) <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4); return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
  const under = (e) => { const all = []; for (; e; e = e.parentElement) all.unshift(getComputedStyle(e).backgroundColor); return "rgb(" + all.reduce((u, c) => "rgb(" + paint(u, c) + ")", matchMedia("(prefers-color-scheme: dark)").matches ? "rgb(0,0,0)" : "rgb(255,255,255)").slice(4); };
  const dim = [];
  for (const e of document.querySelectorAll("table *, dialog[open] *, .notes li")) {
    if (!seen(e) || ![...e.childNodes].some((n) => n.nodeType === 3 && clean(n.textContent)) || e.closest("[disabled], [aria-disabled=true]")) continue;
    const u = under(e), a = light(paint(u, getComputedStyle(e).color)), b = light(paint(u, u)), ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    if (ratio < 4.5) dim.push(clean(e.textContent).slice(0, 40) + " " + ratio.toFixed(1));
  }
  return { nodes: rows("Nodes of the replicated locations"), disks: rows("Replicated disks"), notes: [...document.querySelectorAll(".notes li")].filter(seen).map((e) => clean(e.innerText)), dim: [...new Set(dim)] };`;
const look = (p) => p.js(READ);
const node = (v, n, location = LOCATION) => v.nodes.find((r) => r.startsWith(`${location} | ${n} |`)) ?? "";
const nodeSays = (p, n, words, seconds, location) => p.until(`${n} does not say ${words}`, async () => { const r = node(await look(p), n, location); return r.includes(words) && r; }, seconds);
/** The actions of a row, with why each one cannot be used. */
async function actions(p, n, location = LOCATION) {
  await p.press(`Actions for ${n}`, { in: `table[aria-label="Nodes of the replicated locations"] tbody tr|${location} ${n}` });
  return p.js(`return [...front().querySelectorAll("[role=menuitem]")].map((e) => ({ name: nameOf(e), off: e.disabled || e.getAttribute("aria-disabled") === "true", why: document.getElementById(e.getAttribute("aria-describedby"))?.innerText ?? "" }))`);
}
const readable = (p, v, what) => p.check(`${what}: all of it can be read`, !v.dim.length, v.dim.join("; "));

const PARTS = {
  // Three nodes keep copies, the fourth is left out, and a machine is made on it.
  create: () => trial("creating the location and a machine on it", { url }, async (p) => {
    await enter(p);
    await p.press("New replicated location");
    await p.see("Nodes that can fail", 30);
    await p.write("Name", LOCATION);
    await p.write("d", "Not used");
    await p.write("Space on each node", 24);
    p.check("it offers that any node can fail", (await p.value("Nodes that can fail"))?.startsWith("Any node, with 3 copies"), await p.value("Nodes that can fail"));
    readable(p, await look(p), "the dialog");
    await p.shot("create-light.png");
    await p.press("Create");
    await p.closed(180);
    for (const n of ["a", "b", "c"]) await nodeSays(p, n, n === "a" ? "This node" : "Connected", 60);
    p.check("the one that was left out is not in it", !node(await look(p), "d"));
    if (!PASSWORD) return;
    await p.go("/#/");
    await p.press("New machine", { seconds: 30 });
    await p.write("Install from", "Nothing for now");
    await p.write("Name", "from-the-page");
    await p.write("Disk", 2);
    await p.press("More settings");
    await p.write("Location", LOCATION);
    p.check("the list says how the disk is kept", (await p.value("Location"))?.startsWith(`${LOCATION}, 3 copies, any one node can fail`), await p.value("Location"));
    await p.press("Create");
    await p.closed(120);
    await p.go("/#/storage");
    await p.until("its disk is not in the list", async () => (await look(p)).disks.some((r) => r.startsWith("from-the-page, disk 0 | Complete")), 60);
  }),

  // The location "half" is only on a, as when the power goes in the middle.
  finish: () => trial("finishing a location that was left halfway", { url, dark: true }, async (p) => {
    await enter(p);
    for (const n of ["b", "c"]) {
      await nodeSays(p, n, "Not reachable", 60, "half");
      const all = await actions(p, n, "half");
      p.check(`it offers to finish adding ${n}`, all.some((x) => x.name.startsWith("Finish adding") && !x.off), JSON.stringify(all));
      await p.press("Finish adding");
      await p.see(`Finish adding ${n} to half`, 30);
      if (n === "b") await p.shot("finish-dark.png");
      await p.press("Finish");
      await p.closed(120);
      await nodeSays(p, n, "Connected", 60, "half");
    }
  }),

  async watch() {
    const pages = await Promise.all([false, true].map((dark) => open({ url, dark })));
    try {
      await Promise.all(pages.map(enter));
      say("watching");
      const last = ["", ""], dim = new Set();
      for (let n = 0; !existsSync(`${SHOTS}/stop`); await sleep(1000)) {
        for (const [i, p] of pages.entries()) {
          const at = Date.now() / 1000, v = await look(p).catch((e) => ({ nodes: [], disks: [], notes: [`the page cannot be read: ${e.message}`], dim: [] }));
          console.log(`WATCH ${JSON.stringify({ at, dark: Boolean(i), nodes: v.nodes, disks: v.disks, notes: v.notes })}`);
          v.dim.forEach((d) => dim.add(`${i ? "dark" : "light"}: ${d}`));
          // Without the numbers, that change all the time.
          const words = JSON.stringify([v.nodes, v.disks, v.notes]).replace(/[\d.]+/g, "");
          if (words !== last[i]) { last[i] = words; await p.shot(`watch-${String(++n).padStart(3, "0")}-${i ? "dark" : "light"}.png`); }
        }
      }
      for (const d of dim) say("FAILED", "it can hardly be read,", d);
      const errors = pages.flatMap((p) => p.errors).filter((e) => !/ 50\d|ERR_|Failed to load resource/.test(e));
      for (const e of errors) say("FAILED", "the page had an error:", e);
      if (dim.size || errors.length) process.exitCode = 1;
    } finally { await Promise.all(pages.map((p) => p.close())); }
  },

  // c has no power.
  fallen: () => trial("what the page says of a node that fell", { url }, async (p) => {
    await enter(p);
    await nodeSays(p, "c", "Not reachable", 60);
    const v = await look(p);
    p.check("no disk is said to be complete", v.disks.length > 0 && !v.disks.some((r) => r.includes("| Complete")), v.disks.join("; "));
    const working = await actions(p, "b"), fallen = (await p.key("Escape"), await actions(p, "c"));
    p.check("one that works is not replaced, and it says why", working.some((x) => x.name.startsWith("Replace") && x.off && x.why === "It is working"), JSON.stringify(working));
    p.check("the one that fell can be", fallen.some((x) => x.name.startsWith("Replace") && !x.off), JSON.stringify(fallen));
    await p.shot("fallen-light.png");
    if (!PASSWORD) return;
    await p.key("Escape");
    await p.go("/#/");
    await p.until("the first page does not say it", `return /c does not answer/.test(document.body.innerText) && /(safe has nodes that do not answer|Disks in safe are)/.test(document.body.innerText)`, 60);
    await p.shot("fallen-overview.png");
  }),

  replace: () => trial("replacing the node that fell", { url, dark: true }, async (p) => {
    await enter(p);
    await nodeSays(p, "c", "Not reachable", 60);
    await actions(p, "c");
    await p.press("Replace");
    await p.see("can never come back to this location", 30);
    await p.write("New node", "d, copies on");
    readable(p, await look(p), "the dialog");
    await p.shot("replace-dark.png");
    await p.press("Replace");
    await p.closed(180);
    await nodeSays(p, "d", "Connected", 60);
    p.check("the old one is not in the list any more", !node(await look(p), "c"));
  }),

  after: () => trial("the location with its new node", { url, dark: true }, async (p) => {
    await enter(p);
    await p.until("not every disk is complete", async () => { const v = await look(p); return v.disks.length && v.disks.every((r) => r.includes("| Complete")); }, 60);
    for (const n of ["b", "d"]) await nodeSays(p, n, "Connected", 30);
    await p.shot("after-dark.png");
  }),
};

const DISK = "work, disk 0", TIME = /[A-Z][a-z]{2} \d{1,2}, \d{4}, \d{1,2}:\d\d\s[AP]M/g;
const disk = (v) => v.disks.find((r) => r.startsWith(`${DISK} |`)) ?? "";
const diskSays = (p, words, seconds) => p.until(`the disk does not say ${words}`, async () => { const r = disk(await look(p)); return r.includes(words) && r; }, seconds);

Object.assign(PARTS, {
  // a, the one that remembers, is away, and the machine is off.
  waiting: () => trial("two servers forgot, and the one that remembers is away", { url }, async (p) => {
    await enter(p);
    const says = await diskSays(p, "a does not answer", 60);
    p.check("it is not said to be complete", !says.includes("| Complete"), says);
    await p.shot("waiting-light.png");
  }),

  // a came back when the machine was already working without it.
  stopped: () => trial("the disk is stopped, and waits for a person", { url }, async (p) => {
    await enter(p);
    const says = await diskSays(p, "| Stopped", 60);
    say(`       ${says}`);
    readable(p, await look(p), "the page");
    await p.shot("stopped-light.png");
    if (!PASSWORD) return;
    await p.go("/#/");
    await p.see("A disk in safe is stopped and waits for you", 60);
    await p.shot("stopped-overview.png");
  }),

  decide: () => trial("going on without what was forgotten", { url, dark: true }, async (p) => {
    await enter(p);
    await diskSays(p, "| Stopped", 60);
    const menu = async () => {
      await p.press(`Actions for ${DISK}`, { in: `table[aria-label="Replicated disks"] tbody tr|${DISK}` });
      await p.press("Go on with what there is");
      await p.see(`Go on with ${DISK}`, 15);
    };
    await menu();
    const says = (await p.text("dialog[open]")).replace(/\s+/g, " ");
    say(`       ${says}`);
    p.check("it says who has the newer data", says.includes("a holds newer data"));
    p.check("it says from when it is, and since when the disk goes on without it, in the time of the reader", (says.match(TIME) ?? []).length === 2 && !says.includes("UTC"));
    p.check("it says what is given up, and that it cannot be undone", says.includes("what only a has is given up for good") && says.includes("cannot be undone"));
    p.check("it says that the data is still in a, and not to delete it", says.includes("is still in a: do not delete this disk nor replace that node"));
    p.check("it says the other way", says.includes("restore a backup as another machine"));
    readable(p, await look(p), "the dialog");
    await p.shot("decide-dark.png");
    await p.press("Cancel");
    await p.closed();
    await sleep(3000);
    await diskSays(p, "| Stopped", 5);
    await menu();
    await p.press("Go on", { in: "dialog[open]" });
    await p.closed(60);
    await p.until("it is still stopped", async () => { const r = disk(await look(p)); return r && !r.includes("| Stopped"); }, 90);
    await p.shot("decided-dark.png");
  }),
});

const part = PARTS[process.argv[2]];
if (!part) throw new Error(`The parts are ${Object.keys(PARTS).join(", ")}`);
await part();
