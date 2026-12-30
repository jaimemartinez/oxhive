// Two people, or the same one in two windows, who have the same dialog open and both save. Each window is a browser of its own, and
// what is saved is read from the node afterwards. It starts its own Oxhive in an empty folder, and removes it at the end.
//
//   node packaging/trial/two-windows.mjs FOLDER_WITH_THE_PROGRAMS
//
// Linux, with QEMU, Chrome and Node 22. One part turns on a machine without anything inside, with 512 MiB.
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { open, say, sleep, trial } from "./page.mjs";

const bin = resolve(process.argv[2] ?? "target/debug"), work = mkdtempSync(join(tmpdir(), "oxhive-two-")), url = "http://127.0.0.1:18482", word = randomBytes(9).toString("hex");
let node, ana, again;

/** Its first password, which is not printed. */
async function server() {
  let text = "";
  node = spawn(join(bin, "oxhive-vm"), ["--data", join(work, "data"), "serve", "--listen", "127.0.0.1:18482", "--supervisor", "127.0.0.1:1"], { stdio: ["ignore", "pipe", "pipe"] });
  for (const s of [node.stdout, node.stderr]) s.on("data", (b) => { text += b; });
  for (let i = 0; i < 300; i++) {
    const first = /Password: (\S+)/.exec(text)?.[1];
    if (first && await fetch(url).then((r) => r.ok, () => false)) return first;
    await sleep(200);
  }
  throw new Error(`The server did not start: ${text.replace(/Password: \S+/, "Password: (hidden)")}`);
}

const call = async (p, method, path, body) => {
  const r = await p.js(`const r = await fetch("/api${path}", { method: ${JSON.stringify(method)}, headers: { "x-oxhive": "1", "content-type": "application/json" }, body: ${body === undefined ? "undefined" : JSON.stringify(JSON.stringify(body))} });
    const t = await r.text(); let v = t; try { v = JSON.parse(t); } catch {} return { status: r.status, body: v };`);
  if (r.status >= 300) throw new Error(`${method} ${path}: ${r.status} ${JSON.stringify(r.body)}`);
  return r.body;
};
const page = async (p, hash) => { await p.js(`location.hash = ${JSON.stringify(hash)};`); await sleep(1000); };
const ASKS = "Somebody else changed";
/** What the last dialog says, in one line. */
const said = async (p) => p.js(`return clean([...document.querySelectorAll("dialog[open]")].at(-1)?.innerText)`);
const save = (p) => p.press("Save");
const settings = async (p, id) => { await page(p, "#/"); await p.press("web", { in: "tr|web" }); await p.see("Hardware"); await p.press("Edit"); await p.see("Settings of web"); await sleep(400); };
const vm = (p) => call(p, "GET", "/vms/100");

try {
  const first = await server();
  const both = (name, body) => trial(name, { url, size: [1280, 1000] }, async (p) => {
    await p.signIn(first);
    await sleep(1000);
    await body(p);
    for (const [who, x] of [["the first window", p], ["the second window", ana], ["the same person's second window", again]]) if (x) p.check(`${who} has no faults of its own`, !x.errors.some((e) => /TypeError|ReferenceError/.test(e)), x.errors.join("; "));
  });

  await both("two changes that do not touch each other", async (p) => {
    await call(p, "POST", "/vms", { settings: { name: "web", cores: 1, memory_mib: 512 }, disks: [{ size_gib: 1 }] });
    await call(p, "POST", "/users", { name: "ana", password: word, access: { role: "administrator", vms: null } });
    ana = await open({ url, size: [1280, 1000] });
    await ana.signIn(word, "ana");
    await settings(p); await settings(ana);
    await p.write("Note", "Ask Marta before touching it");
    await ana.write("Memory", "0.75");
    await save(ana); await ana.closed();
    // Long enough for the first page to be told of it with its dialog open.
    await sleep(6000);
    p.check("what was being written is still there", await p.value("Note") === "Ask Marta before touching it", String(await p.value("Note")));
    p.check("the dialog shows what it showed", await p.value("Memory") === "0.5", String(await p.value("Memory")));
    await p.shot("two-open.png");
    await save(p); await p.closed();
    const s = (await vm(p)).settings;
    p.check("both changes are in the machine", s.note === "Ask Marta before touching it" && s.memory_mib === 768, JSON.stringify([s.note, s.memory_mib]));
    await p.see("Saved. Somebody else had changed the settings of web too, and it stays.", 5);
    const told = await p.text("#alerts");
    p.check("it says what the other changed, and who", /Memory: 768 MiB \(ana/.test(told), told);
    await p.shot("two-both.png");
  });

  await both("two changes of the same thing", async (p) => {
    await settings(p); await settings(ana);
    await ana.write("Processor", "3"); await save(ana); await ana.closed();
    await p.write("Processor", "4"); await p.write("Tags", "shop"); await save(p);
    await p.see(ASKS);
    const text = await said(p);
    say("       it asks:", text);
    p.check("it says what it was, and what each one put", /It was: 1 core .*Keep theirs ?3 cores \(ana.*Put mine ?4 cores/.test(text), text);
    p.check("nothing is saved yet", (await vm(p)).settings.cores === 3);
    await p.shot("two-asks.png");
    await p.press("Cancel");
    await sleep(500);
    const back = await said(p);
    p.check("whoever leaves it is back in the settings, told that nothing was saved", back.startsWith("Settings of web") && /Nothing was saved: somebody else changed the settings of web too/.test(back), back);
    p.check("with all that was written", await p.value("Processor") === "4" && await p.value("Tags") === "shop", JSON.stringify([await p.value("Processor"), await p.value("Tags")]));
    p.check("and the machine is as the other left it", (await vm(p)).settings.cores === 3 && !(await vm(p)).settings.tags?.length);

    await save(p); await p.see(ASKS); await p.press("Keep theirs"); await save(p); await p.closed();
    let s = (await vm(p)).settings;
    p.check("with theirs, the rest of what was written is saved", s.cores === 3 && s.tags.join() === "shop", JSON.stringify([s.cores, s.tags]));

    await settings(p); await settings(ana);
    await ana.write("Processor", "2"); await save(ana); await ana.closed();
    await p.write("Processor", "5"); await save(p); await p.see(ASKS); await p.press("Put mine"); await save(p); await p.closed();
    s = (await vm(p)).settings;
    p.check("with mine, mine is saved and nothing else is lost", s.cores === 5 && s.tags.join() === "shop" && s.memory_mib === 768 && s.note, JSON.stringify(s));
  });

  await both("one more change while it is being asked", async (p) => {
    await settings(p); await settings(ana);
    await ana.write("Processor", "2"); await save(ana); await ana.closed();
    await p.write("Processor", "4"); await save(p); await p.see(ASKS);
    await settings(ana);
    await ana.write("Processor", "6"); await save(ana); await ana.closed();
    await p.press("Put mine"); await save(p);
    await p.until("it does not ask again with the new one", `return /Keep theirs ?6 cores/.test(clean([...document.querySelectorAll("dialog[open]")].at(-1)?.innerText))`);
    p.check("the change that was not shown is not lost in silence", (await vm(p)).settings.cores === 6);
    await p.press("Put mine"); await save(p); await p.closed();
    p.check("and then it is saved", (await vm(p)).settings.cores === 4);
  });

  await both("the same person in two windows, with a rule", async (p) => {
    again = await open({ url, size: [1280, 1000] });
    await again.signIn(first);
    await call(p, "POST", "/actions", { name: "Nights", on: { machines: [100] }, when: { kind: "between", days: [1, 2, 3, 4, 5], from: "08:00", to: "20:00" }, zone: "UTC", cut_minutes: null });
    const rule = async (x) => { await page(x, "#/scheduled"); await x.press("Actions for Nights"); await x.press("Change…"); await x.see("Change Nights"); await sleep(400); };
    const now = async () => { return (await call(p, "GET", "/actions")).rules.find((x) => /Nights|Days/.test(x.name)); };
    await rule(p); await rule(again);
    await again.write("If a system does not shut down", "Cut its power"); await save(again); await again.closed();
    await p.write("Name", "Days"); await save(p); await p.closed();
    const r = await now();
    p.check("both changes are in the rule", r.name === "Days" && r.cut_minutes === 10, JSON.stringify([r.name, r.cut_minutes]));
    await p.see("you, in another window or with a token", 5);
    p.check("it says that it was the same person", true);
  });

  // What is asked for waits for its next start: without a system inside, nobody would take more memory while it runs.
  await both("a machine that is running", async (p) => {
    await call(p, "POST", "/vms/100/power/start");
    for (let i = 0; (await vm(p)).status !== "running"; i++) { if (i > 60) throw new Error("the machine did not start"); await sleep(1000); }
    await settings(p); await settings(ana);
    await ana.write("Note", "Moved to the new rack"); await ana.write("Memory", "0.5"); await save(ana); await ana.closed(60);
    await sleep(3000);
    await p.write("Boot first from", "Installation disc"); await save(p); await p.closed(60);
    const m = await vm(p);
    p.check("what counts at once stays", m.settings.note === "Moved to the new rack", m.settings.note);
    const next = m.next ?? m.settings;
    p.check("and what waits for its next start has both", next.memory_mib === 512 && next.boot === "cdrom", JSON.stringify([m.settings.memory_mib, m.next?.memory_mib, m.next?.boot]));
    await call(p, "POST", "/vms/100/power/stop");
    for (let i = 0; (await vm(p)).status !== "stopped"; i++) { if (i > 60) throw new Error("the machine did not stop"); await sleep(1000); }
  });

  await both("what is saved whole", async (p) => {
    const rule = async (x) => { await page(x, "#/backups"); await x.press("Change", { in: ".rules > div:first-child" }); await x.see("For every machine without a rule of its own."); await sleep(400); };
    const now = async () => (await call(p, "GET", "/backups")).policy;
    await rule(p); await rule(ana);
    await ana.write("Back up", "Every 12 hours"); await ana.write("Keep the newest", "9"); await save(ana); await ana.closed();
    await p.write("Back up", "Every week"); await p.write("Keep the newest", "3"); await save(p);
    await p.see("Somebody changed it in the meantime: look at it again. Nothing was saved. What you wrote is still here, and if you save again it goes in the place of theirs.");
    p.check("theirs is not lost in silence", (await now()).every_hours === 12, JSON.stringify(await now()));
    p.check("what was written is still there", await p.value("Back up") === "Every week" && await p.value("Keep the newest") === "3");
    await p.shot("two-whole.png");
    await save(p); await p.closed();
    p.check("saving again, now knowing it, puts mine", (await now()).every_hours === 168, JSON.stringify(await now()));
  });
} catch (e) { say("FAILED", e.stack); process.exitCode = 1; } finally {
  for (const p of [ana, again]) await p?.close();
  if (node) node.kill();
  // A machine goes on without the server that started it. All that runs with this folder is of this trial.
  if (process.platform === "linux") spawnSync("pkill", ["-f", work]);
  await sleep(1500);
  rmSync(work, { recursive: true, force: true });
}
process.exit(process.exitCode ?? 0);
