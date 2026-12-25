// What the chapter "The first machine" does in the page and on the screen of the machine. first-machine.py calls it.
import { execFileSync } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { say, sleep, trial } from "../page.mjs";

const { URL: url, ADMIN: admin, GUEST: guest, ISO: iso } = process.env, folder = mkdtempSync(join(tmpdir(), "screen-"));
const login = JSON.parse(process.env.LOGIN), agent = JSON.parse(process.env.AGENT);
const options = { url, size: [1400, 1000] };
const machine = async (p) => { await p.signIn(admin); await p.press("web", { in: "tr|web" }); await p.see("Hardware"); };

/** What the screen of the machine says. With `focus`, only the button that is chosen: the installer paints it green, or red if it erases. */
async function read(p, focus = false) {
  const [x, y, width, height, scale] = await p.js(`const e = document.querySelector("canvas[aria-label^='Machine screen']"), r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height, 2.4]`);
  const { data } = await p.send("Page.captureScreenshot", { format: "png", captureBeyondViewport: true, clip: { x, y, width, height, scale } });
  // Black on white and larger, which is what the reader of letters expects.
  await p.js(`globalThis.shot = ${JSON.stringify(data)}`);
  const png = await p.js(`const b = await createImageBitmap(new Blob([Uint8Array.from(atob(shot), (c) => c.charCodeAt(0))])), c = new OffscreenCanvas(b.width, b.height), g = c.getContext("2d");
    g.drawImage(b, 0, 0);
    const all = g.getImageData(0, 0, b.width, b.height), d = all.data;
    let box = [0, 0, b.width - 1, b.height - 1];
    if (${focus}) {
      box = [1e9, 1e9, -1, -1];
      const near = (i, r, v, a) => Math.abs(d[i] - r) + Math.abs(d[i + 1] - v) + Math.abs(d[i + 2] - a) < 40;
      for (let i = 0; i < d.length; i += 4) if (near(i, 14, 132, 32) || near(i, 199, 22, 43)) { const n = i / 4, x = n % b.width, y = (n - x) / b.width; box = [Math.min(box[0], x), Math.min(box[1], y), Math.max(box[2], x), Math.max(box[3], y)]; }
      if (box[2] < 0) return "";
    }
    for (let i = 0; i < d.length; i += 4) { const v = 255 - Math.min(255, Math.max(0, (Math.min(d[i], d[i + 1], d[i + 2]) - 40) * 1.6)); d[i] = d[i + 1] = d[i + 2] = v; }
    g.putImageData(all, 0, 0);
    const w = box[2] - box[0] + 1, h = box[3] - box[1] + 1, out = new OffscreenCanvas(w + 40, h + 40), o = out.getContext("2d");
    o.fillStyle = "white"; o.fillRect(0, 0, w + 40, h + 40); o.drawImage(c, box[0], box[1], w, h, 20, 20, w, h);
    const bytes = new Uint8Array(await (await out.convertToBlob()).arrayBuffer());
    let text = ""; for (let i = 0; i < bytes.length; i += 32768) text += String.fromCharCode(...bytes.subarray(i, i + 32768));
    return btoa(text);`);
  if (!png) return "";
  const file = join(folder, "s.png");
  writeFileSync(file, Buffer.from(png, "base64"));
  return execFileSync("tesseract", [file, "-", "--psm", focus ? "7" : "6"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
}
async function shows(p, what, seconds) {
  let last = "";
  for (const end = Date.now() + seconds * 1000; Date.now() < end; await sleep(1500)) if (what.test(last = await read(p))) return last;
  throw new Error(`After ${seconds} s the screen does not show ${what}. It shows:\n${last}`);
}
/** With Tab until that button is the chosen one, and Enter. */
async function choose(p, button) {
  let last;
  for (let n = 0; n < 25; n++) {
    await sleep(500);
    if (button.test(last = await read(p, true))) { await p.key("Enter"); await sleep(1500); return; }
    await p.key("Tab");
  }
  throw new Error(`${button} is never the chosen one; the last was "${last}". The screen shows:\n${await read(p)}`);
}
const keep = async (p, name) => p.shot(`${name}.png`, "canvas[aria-label^='Machine screen']", 1280 / 657);
const focusScreen = (p) => p.click("canvas[aria-label^='Machine screen']");
/** Types a command in the machine and gives the screen when it ends. */
async function command(p, text, seconds = 300) {
  await p.type(`${text}\n`);
  await sleep(1500);
  const asked = new Set(), end = Date.now() + seconds * 1000;
  for (;;) {
    const s = await read(p), last = s.split("\n").filter((l) => l.trim()).at(-1) ?? "";
    if (/password for ana/i.test(last) && !asked.has("password")) { asked.add("password"); await p.type(`${guest}\n`); } else if (/continue\?/i.test(last) && !asked.has("go")) { asked.add("go"); await p.key("Enter"); } else if (/^ana@web\S{0,6}\s*$/.test(last.trim())) return s;
    if (Date.now() > end) throw new Error(`After ${seconds} s "${text}" has not ended:\n${s}`);
    await sleep(1500);
  }
}

// What each question of the installer is, and the answer of the chapter. The table of the chapter has them in this order.
const questions = [
  ["Language", /Willkommen|Bienvenue|Use UP, DOWN and ENTER/i, async (p) => { await keep(p, "language"); await p.key("Enter"); }],
  ["Installer update available", /Installer update available/i, (p) => choose(p, /without/i)],
  ["Keyboard configuration", /Keyboard configuration/i, (p) => choose(p, /Done/i)],
  ["Type of installation", /type of install/i, (p, s) => { p.check("Ubuntu Server is already chosen", /\((X|x|%|\*|Q|O)?.{0,3}\)?\s*Ubuntu Server/.test(s), s); return choose(p, /Done/i); }],
  ["Network configuration", /Network configuration/i, async (p) => { p.check("the card got 10.0.2.15", await shows(p, /10\.0\.2\.15/, 90)); await choose(p, /Done/i); }],
  ["Proxy configuration", /Proxy configuration/i, (p) => choose(p, /Done/i)],
  ["Ubuntu archive mirror", /archive mirror/i, async (p) => { await shows(p, /passed tests/i, 300); await choose(p, /Done/i); }],
  ["Guided storage configuration", /Guided storage/i, async (p, s) => { p.check("the only disk is /dev/vda, of 20 GiB", /vda.*20/.test(s), s); await keep(p, "disk"); await choose(p, /Done/i); }],
  ["Confirm", /Confirm destructive/i, (p) => choose(p, /Continue/i)],
  ["Storage configuration", /Storage configuration/i, (p) => choose(p, /Done/i)],
  ["Profile configuration", /Profile configuration/i, async (p) => { await p.type("Ana Rivas"); for (const t of ["web", "ana", guest, guest]) { await p.key("Tab"); await p.type(t); } await keep(p, "you"); await choose(p, /Done/i); }],
  ["Upgrade to Ubuntu Pro", /Ubuntu Pro/i, async (p, s) => { p.check("it offers to skip it", /Skip for now/i.test(s), s); await choose(p, /Continue/i); }],
  ["SSH configuration", /SSH configuration/i, async (p) => { await p.key(" "); await sleep(800); await keep(p, "ssh"); await choose(p, /Done/i); }],
  ["Featured server snaps", /server snaps/i, (p) => choose(p, /Done/i)],
];

const cases = {
  async install() {
    await trial("the first machine, until it has a system and a port", options, async (p) => {
      await p.signIn(admin);
      await p.press("New machine");
      await p.send("Page.setInterceptFileChooserDialog", { enabled: true });
      await p.press("Choose…");
      const other = join(folder, "disk.vmdk");
      writeFileSync(other, "x");
      await p.press("Create and start");
      await p.see("Choose the file of the disc first");
      await p.file(".iso", other);
      await p.see("disk.vmdk is not an ISO file");
      // The connection is cut in the middle, and the file is chosen again.
      await p.send("Network.enable");
      await p.file(".iso", iso);
      await sleep(1200);
      await p.send("Network.emulateNetworkConditions", { offline: true, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
      const cut = await p.until("the cut is not said", `return clean(front().innerText).match(/\\S+: the upload was interrupted/)?.[0]`, 30).catch((e) => e.message);
      p.check("a cut of the connection is said", /the upload was interrupted/.test(cut), cut);
      await p.send("Network.emulateNetworkConditions", { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
      const began = Date.now();
      await p.file(".iso", iso);
      await p.until("the name is not filled in", `return control("Name")?.value.startsWith("ubuntu")`, 30);
      p.check("the rest is filled in", (await p.value("System")) === "Linux or BSD" && (await p.value("Processor")) === "2" && (await p.value("Memory")) === "2" && (await p.value("Disk")) === "32");
      await p.write("Disk", "16384");
      p.check("a disk that does not fit is said", /Only [\d.]+ .iB are free where the disk goes\. It takes up space as it is written to, and the machine is paused if none is left\./.test(await p.text("dialog")));
      await p.write("Memory", "999");
      p.check("and memory that the node does not have", /The node has [\d.]+ GiB of memory: with more than that it will not start\./.test(await p.text("dialog")));
      await p.write("Memory", "2");
      await p.write("Name", "web");
      await p.write("Disk", "20");
      await p.shot("new.png", "dialog");
      await p.press("Create and start");
      await p.closed(900);
      say(`       uploaded and created in ${Math.round((Date.now() - began) / 1000)} s`);
      await p.see("Boots from");
      p.check("it boots from Disk, with the disc in the drive", new RegExp(`Boots from\\s+Disk`).test(await p.text()) && (await p.text()).includes(basename(iso)));
      p.check("Guest does not answer yet", /Guest[\s\S]*Not answering/.test(await p.text()));
      await p.shot("boot.png");

      const done = new Set();
      await focusScreen(p);
      for (const end = Date.now() + 7200e3; ;) {
        const s = await read(p), q = questions.find(([name, what]) => what.test(s));
        if (/Reboot Now/i.test(s)) break;
        if (/(crash|error) (report|occurred)|install fail/i.test(s) || Date.now() > end) throw new Error(`The installer does not end:\n${s}`);
        if (!q || done.has(q[0])) { await sleep(4000); continue; }
        say("       it asks:", q[0]);
        if (q[0] !== "Storage configuration" || !/Confirm/.test(s)) await q[2](p, s);
        done.add(q[0]);
        await sleep(2500);
      }
      const asked = [...done], order = questions.map(([name]) => name).filter((n) => done.has(n));
      p.check("every question of the table was asked", questions.every(([n]) => done.has(n) || n === "Installer update available"), `missing: ${questions.map(([n]) => n).filter((n) => !done.has(n))}`);
      say("       in this order:", asked.join(", "), asked.join() === order.join() ? "" : "(not the one of the table)");
      say(`       installed ${Math.round((Date.now() - began) / 60000)} minutes after choosing the file`);
      await keep(p, "reboot");
      await choose(p, /Reboot/i);

      // What it says on its way, if it stops to ask for something.
      let seen = await shows(p, /remove the installation medium|web login/i, 600);
      say("       after Reboot Now:\n", seen.split("\n").slice(-12).join("\n"));
      await keep(p, "after-reboot");
      const stopped = /remove the installation medium/i.test(seen);
      say(stopped ? "       it waits for the disc to be taken out" : "       it restarted without asking for anything");
      if (stopped) { await p.key("Enter"); await sleep(3000); seen = await shows(p, /web login/i, 600); }
      await keep(p, "login");

      await p.press("Change or eject…");
      await p.write("In the drive", "No disc");
      await p.press("Save");
      await p.closed(20).catch(async (e) => {
        say("       the disc:", e.message);
        await p.press("Take it out anyway");
        await p.press("Save");
        await p.closed(20);
      });
      await p.until("the disc is still there", `return /Disc in the drive\\s+None/.test(document.body.innerText)`);
      p.check("the disc is out", true);

      // The start may go on writing over the question for a moment.
      await focusScreen(p);
      await sleep(15000);
      await p.key("Enter");
      await shows(p, /login:/i, 60);
      await p.type("ana\n");
      await shows(p, /Password/i, 60);
      await p.type(`${guest}\n`);
      await shows(p, /ana@web/i, 120);
      await p.type("clear\n");
      for (const c of login) say(`       $ ${c}\n${(await command(p, c)).split("\n").slice(-6).join("\n")}`);
      const s = await read(p);
      p.check("it says its name and its address", /10\.0\.2\.15/.test(s) && /^web/m.test(s), s);
      await keep(p, "inside");
      for (const c of agent) say(`       $ ${c}\n${(await command(p, c, 600)).split("\n").slice(-8).join("\n")}`);
      const told = Date.now();
      await p.until("Guest does not change", `const t = document.body.innerText; return /Guest[\\s\\S]*10\\.0\\.2\\.15/.test(t) && !/Not answering/.test(t)`, 120);
      say(`       Guest knows it ${Math.round((Date.now() - told) / 1000)} s later:`, (await p.js(`return [...document.querySelectorAll("h2")].find((e) => clean(e.textContent) === "Guest").closest("section, .panel").innerText`)).replace(/\s+/g, " "));
      await p.shot("guest.png");

      await p.press("Edit");
      await p.write("Published ports", "2222:22");
      await sleep(1500);
      say("       before saving it says:", (await p.text("dialog")).replace(/\s+/g, " ").slice(-400));
      await p.shot("ports.png", "dialog");
      await p.press("Save");
      await p.closed();
      await p.until("the port is not published", `return /Port 2222\\s+to 22 in the machine/.test(document.body.innerText)`, 30);
      p.check("the port is published with the machine on", !/next start/i.test(await p.text()));
      p.check("the page has no faults of its own", !p.errors.some((e) => /TypeError|ReferenceError/.test(e)), p.errors.join("; "));
    });
  },

  async "second port"() {
    await trial("another port, and one that is taken", options, async (p) => {
      await machine(p);
      await p.press("Edit");
      await p.write("Published ports", "2222:22, 8000:8000");
      await p.press("Save");
      await p.closed();
      await p.press("Overview");
      await p.press("New machine");
      p.check("the disc is offered without uploading it again", (await p.value("Install from")) === basename(iso), await p.value("Install from"));
      await p.write("Name", "second");
      await p.write("Memory", "1");
      await p.write("Disk", "5");
      await p.press("More settings");
      await p.write("Published ports", "2222:22");
      await p.press("Create and start");
      await p.see("Host port 2222 is in use", 60);
      p.check("a port that is taken is said", true);
    });
  },

  async off() {
    await trial("after the service and the package came back, and off", options, async (p) => {
      await machine(p);
      await p.until("Guest does not answer again", `return /Guest[\\s\\S]*10\\.0\\.2\\.15/.test(document.body.innerText)`, 90);
      await p.press("Shut down");
      await p.see("Asked for by admin", 180);
      say("       in the place of the screen:", (await p.text(".rest")).replace(/\s+/g, " "));
      await p.shot("off.png");
      await p.press("Start");
      await p.see("Boots from");
      await p.until("it does not start", `return !!document.querySelector("canvas[aria-label^='Machine screen']")`, 60);
      await sleep(5000);
      await p.press("Actions for web");
      await p.press("Force stop…");
      await p.see("anything unsaved is lost");
      await p.press("Force stop", { in: "dialog" });
      await p.see("Stopped by force", 60);
      p.check("it is stopped by force", true);
    });
  },
};
await cases[process.argv[2]]();
