// Thirty tasks that people come to the page for, done one after another in a real browser, and what each one costs: presses, fields that
// are written, pages that are gone through, and seconds. Only for tasks.py, which gives it two servers, by its input as JSON.
// `tasks.json` says the most that each one may cost. One that needs more has got worse, and fails.
import { spawnSync } from "node:child_process";
import { createHmac } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { open, say, sleep } from "./page.mjs";

const how = JSON.parse(readFileSync(0, "utf8")), limits = existsSync(how.limits) ? JSON.parse(readFileSync(how.limits, "utf8")) : {};
const SHOTS = resolve(process.env.SHOTS ?? "."), ONLY = process.env.TASKS?.split(",");
/** A command in a server, and in the system of the machine "web" that runs in the first one. */
const node = (at, command) => { const r = spawnSync(how.shell[at][0], [...how.shell[at].slice(1), command], { encoding: "utf8", timeout: 120000 }); return `${r.stdout ?? ""}`.trim(); };
const quote = (t) => `'${t.replaceAll("'", `'\\''`)}'`, inside = (command) => node("a", `${how.guest} ${quote(command)}`);
const until = async (what, f, seconds = 60) => { for (const end = Date.now() + seconds * 1000; ;) { const v = await f(); if (v) return v; if (Date.now() > end) throw new Error(`After ${seconds} s, ${what}`); await sleep(1000); } };

/** The same page, but counting. What is done with `s.p` is not counted: it prepares something, or looks at how it went. */
function counting(p) {
  const n = { presses: 0, fields: 0, pages: 0 }, seen = new Set();
  let at = "";
  const look = async () => { const now = (await p.js("return location.hash.split('?')[0]")) || "#/"; if (now !== at) { at = now; seen.add(now); n.pages = seen.size - 1; } };
  const s = {
    p, n,
    async begin(hash = "#/") { await p.js(`document.querySelectorAll("dialog[open]").forEach((d) => d.close()); location.hash = ${JSON.stringify(hash)}`); await sleep(700); Object.assign(n, { presses: 0, fields: 0, pages: 0 }); seen.clear(); at = ""; await look(); },
    async press(name, o) { await p.press(name, o); n.presses++; await sleep(250); await look(); },
    async click(css, o) { await p.click(css, o); n.presses++; await sleep(250); await look(); },
    async write(label, value, o) { await p.write(label, value, o); n.fields++; },
    async file(accept, path) { await p.file(accept, path); n.presses++; },
    see: p.see, gone: p.gone, closed: p.closed,
    check(what, good) { if (!good) throw new Error(`not so: ${what}`); },
  };
  return s;
}
const actions = (name) => `Actions for ${name}`;
const settings = (p, id) => p.js(`return (await (await fetch("/api/vms/${id}")).json())`);
const idOf = (p, name) => p.js(`return (await (await fetch("/api/vms")).json()).find((v) => v.settings.name === ${JSON.stringify(name)})?.id`);
const call = (p, method, path, body) => p.js(`const r = await fetch("/api${path}", { method: "${method}", headers: { "x-oxhive": "1", "content-type": "application/json" }, body: ${body === undefined ? "undefined" : JSON.stringify(JSON.stringify(body))} }); const t = await r.text(); if (!r.ok) throw new Error(t); return t && JSON.parse(t)`);
const running = (p, name, seconds = 90) => until(`${name} does not run`, async () => (await call(p, "GET", "/vms")).find((v) => v.settings.name === name)?.status === "running", seconds);
/** The code that an application of a telephone shows for that key. */
function code(secret) {
  const bits = [...secret.replace(/[\s=]/g, "")].map((c) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0")).join(""), key = Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)));
  const t = Buffer.alloc(8);
  t.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000)));
  const h = createHmac("sha1", key).update(t).digest(), o = h[19] & 15;
  return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, "0");
}

/** What the page says, once it says that, or what it says when nobody would wait longer. */
async function said(s, what, seconds = 60) {
  for (const end = Date.now() + seconds * 1000; ;) { const t = await s.p.text("main"); if (what.test(t) || Date.now() > end) return t; await sleep(1000); }
}

/** The machine "web" as its owner has it: on, and answering. What a task left otherwise is not of the next one. */
let gone = false;
async function alive(p) {
  const status = async () => (await call(p, "GET", "/vms")).find((v) => v.id === 100)?.status;
  if (inside("echo yes") === "yes") { gone = false; return; }
  if (gone) return;
  gone = true;
  await call(p, "POST", `/vms/100/power/${await status() === "stopped" ? "start" : "reset"}`);
  await until("the machine of the trial does not come back", () => inside("echo yes") === "yes", 480).then(() => { gone = false; }, (e) => say(e.message));
}
/** What New machine should have found by itself in the name of the disc. When it does not, a stranger has to write it. */
async function named(s, name) {
  await s.p.sleep(500);
  if (await s.p.js(`return !!button("Dismiss", "#alerts")`)) { s.stranger = `it says "${(await s.p.text("#alerts")).split("\n")[0]}"`; await s.p.press("Dismiss", { in: "#alerts", seconds: 3 }).catch(() => {}); }
  if (!await s.p.value("Name")) await s.write("Name", name);
  await s.press("Create and start");
  if (await s.p.until("", `return !document.querySelector("dialog[open]") || !!control("Made for")`, 60) && await s.p.js(`return !!document.querySelector("dialog[open]")`)) { await s.write("Made for", "Intel and AMD"); await s.press("Create and start"); }
}

const word = () => `for-this-${Math.random().toString(36).slice(2, 12)}`, tasks = [], task = (id, title, run) => tasks.push({ id, title, run });

/** Its disc has nothing in it, so it would go round in its firmware with a whole processor until the end of the trial. */
const quiet = async (p, name) => { const v = (await call(p, "GET", "/vms")).find((x) => x.settings.name === name); if (v?.status !== "stopped") await call(p, "POST", `/vms/${v.id}/power/stop`); };

task("enter", "Enter for the first time", async (s) => {
  await s.write("User", "admin", { seconds: 40 });
  await s.write("Password", how.passwords.a);
  await s.press("Log in");
  await s.see("New machine", 40);
});
task("linux", "Create a machine with Linux", async (s) => {
  await s.press("New machine");
  await s.see("Install from");
  await s.file(".iso", join(how.files, "debian-13.2.0-amd64-netinst.iso"));
  await named(s, "debian");
  await s.closed(60);
  await running(s.p, "debian");
  await quiet(s.p, "debian");
});
task("windows", "Create a machine with Windows 11", async (s) => {
  await s.press("New machine");
  await s.write("Install from", "A disc on this computer…");
  await s.file(".iso", join(how.files, "Win11_25H2_English_x64.iso"));
  await named(s, "windows-11");
  await s.closed(60);
  const v = await until("it is not there", async () => (await call(s.p, "GET", "/vms")).find((x) => x.settings.name === "windows-11"));
  await running(s.p, "windows-11");
  await quiet(s.p, "windows-11");
  s.check("it has what its installer asks for", v.settings.tpm && v.settings.secure_boot && v.settings.memory_mib >= 4096 && v.settings.cores >= 2);
});
task("text", "Open the screen of a machine and put a text in it", async (s) => {
  await s.press("web", { in: "table" });
  await s.press("Type text", { seconds: 60 });
  await s.write("Text", "ana\n");
  await s.press("Type it");
  await until("the text did not arrive", () => inside("ps -o comm= -t tty1").includes("login"), 30);
});
task("memory", "Give a machine more memory while it runs", async (s) => {
  const before = Number(inside("awk '/MemTotal/ {print $2}' /proc/meminfo")), boot = inside("cat /proc/sys/kernel/random/boot_id");
  await s.press("web", { in: "table" });
  await s.press("Edit…", { in: "section|Firmware" });
  await s.write("Memory", "1.5");
  await s.press("Save");
  await s.closed(60);
  await until("its system does not have it", () => Number(inside("awk '/MemTotal/ {print $2}' /proc/meminfo")) > before + 400000, 60);
  s.check("it did not restart", inside("cat /proc/sys/kernel/random/boot_id") === boot);
});
task("disk", "Make a disk bigger, until its system uses it", async (s) => {
  const size = () => Number(inside("df --output=size -BM / | tail -1 | tr -dc 0-9")), before = size();
  await s.press("web", { in: "table" });
  await s.press(actions("disk 0"));
  await s.press("Grow…");
  await s.write("New size", "12");
  await s.press("Grow");
  await until("the disk is not larger", () => inside("lsblk -bdno SIZE /dev/vda") === String(12 * 2 ** 30), 60);
  // What the page says that has to be written inside, as it is.
  await s.p.sleep(1500);
  const said = await s.p.js(`return [...document.querySelectorAll("dialog[open] .code pre")].filter((e) => !e.closest("details:not([open])")).map((e) => e.textContent)`);
  for (const line of said) { inside(line); s.n.fields++; }
  if (said.length) { await s.press("Close"); await until("its system does not use it", () => size() > before + 5000, 30); } else s.stranger = "it says to grow the partition from inside, and not how";
});
task("snapshot", "Take a snapshot before an update, and go back", async (s) => {
  await s.press("web", { in: "table" });
  await s.press("Take…");
  await s.write("Name", "before-update");
  await s.press("Take");
  await s.closed(60);
  inside("touch /root/spoiled && sync");
  await s.press("Shut down");
  // A menu says what could be done when it was opened: whoever looks waits until the page says that it is off.
  await until("it does not shut down", async () => (await settings(s.p, 100)).status === "stopped", 300);
  await said(s, /^Stopped$/m);
  await s.press("Actions for", { in: "li|before-update" });
  await s.press("Restore…");
  await s.press("Restore");
  await s.closed(60);
  await s.press("Start");
  await until("its system does not come back", () => inside("echo yes") === "yes", 480);
  s.check("what was done since then is gone", inside("ls /root/spoiled 2>/dev/null; echo end") === "end");
});
task("schedule", "Make backups by themselves every night", async (s) => {
  await s.press("Backups", { in: "nav" });
  await s.press("Change…", { in: ".rules > div|Automatic" }).catch(() => s.press("Change…"));
  await s.write("Begin", "Only between two hours");
  await s.press("Save");
  await s.closed();
  s.check("they are on", (await call(s.p, "GET", "/backups")).policy.every_hours === 24);
});
task("file", "Get one file back from a backup", async (s) => {
  await call(s.p, "POST", "/vms/100/backups", {});
  await until("there is no backup", async () => (await call(s.p, "GET", "/backups")).items.some((b) => b.vm === 100 && b.verified), 300);
  await s.begin();
  await s.press("web", { in: "table" });
  await s.press("Actions for", { in: "section|Backups" });
  await s.press("Browse files");
  await s.press("etc", { in: "table", seconds: 60 });
  await s.write("Find in this folder", "hostname");
  await s.see("1 of", 30);
  const text = await s.p.js(`const a = button("Download", "tr|hostname"); return (await (await fetch(a.href)).text()).trim()`);
  await s.press("Download", { in: "tr|hostname" });
  s.check(`it is that one (${text})`, text === "web");
});
task("restore", "Bring a whole machine back from its backup", async (s) => {
  await s.press("Backups", { in: "nav" });
  await s.press("Actions for", { in: "tr|web" });
  await s.press("Restore…");
  await s.press("Restore");
  await s.closed(400);
  await until("there is no other machine", async () => (await call(s.p, "GET", "/vms")).filter((v) => /^web/.test(v.settings.name)).length === 2, 200);
});
task("slow", "Know why a machine is slow", async (s) => {
  // One that has just started is busy with that, and the page keeps quiet.
  await until("the machine is still starting", () => Number(inside("cut -d. -f1 /proc/uptime")) > 125, 480);
  inside("nohup sh -c 'for i in 1 2 3; do timeout 90 sh -c \"while :; do :; done\" & done' >/dev/null 2>&1 &");
  await sleep(20000);
  await s.press("web", { in: "table" });
  const text = await said(s, /all of its processor/i);
  await s.p.shot("task-slow-said.png");
  if (!/all of its processor/i.test(text)) s.stranger = "there are the figures of what it uses, and nothing says that this is why";
});
task("nonet", "Know why a machine has no network", async (s) => {
  inside("nohup sh -c 'sleep 2; d=$(ip -o route show default | sed \"s/.* dev \\([^ ]*\\).*/\\1/\"); ip link set $d down' >/dev/null 2>&1 &");
  await sleep(35000);
  await s.press("web", { in: "table" });
  const text = await said(s, /has no address/i);
  await s.p.shot("task-nonet-said.png");
  if (!/has no address/i.test(text)) s.stranger = "its addresses are gone from the page, and nothing says why";
});
task("full", "Know what fills the drive", async (s) => {
  await s.press("Storage", { in: "nav" });
  await s.press(actions("Data folder"), { in: "table" }).catch(() => s.press("Actions for", { in: "table" }));
  await s.press("Free space…");
  await s.see("Release");
  s.check("the machines are there with what they have", (await s.p.text("dialog[open]")).includes("web"));
});
task("port", "Open a port of a machine", async (s) => {
  inside("nohup python3 -m http.server 80 --directory /etc/apt >/dev/null 2>&1 &");
  await s.press("web", { in: "table" });
  await s.press("Open a port…");
  await s.write("Port in the machine", "80");
  await s.p.sleep(1500);
  await s.p.shot("task-port-said.png");
  await s.press("Open");
  await s.closed(60);
  // One that is confined opens only what it started with: the page says so, and offers it.
  if ((await said(s, /Restart now…|^Port 8000$/m)).includes("Restart now…")) {
    const boot = inside("cat /proc/sys/kernel/random/boot_id");
    await s.press("Restart now…");
    await s.press("Restart", { in: "dialog" });
    await until("it does not come back", () => { const now = inside("cat /proc/sys/kernel/random/boot_id"); return now && now !== boot; }, 480);
    inside("nohup python3 -m http.server 80 --directory /etc/apt >/dev/null 2>&1 &");
  }
  await until("the port is not open", () => node("a", "curl -s -m 5 http://127.0.0.1:8000/").includes("apt.conf.d"), 90);
});
task("office", "Put a machine in the network of the office", async (s) => {
  await s.press("Networks", { in: "nav" });
  // They come off. Once they are on, the window of the new network opens by itself.
  await s.press("Turn on…", { seconds: 40 });
  await s.press("Turn on");
  await s.see("Its machines get their address", 60);
  await s.write("Name", "office");
  await s.write("Reaches", "A physical network");
  await s.write("Interface", "ox1");
  await s.write("Addresses", "10.213.80.0/24");
  await s.press("Continue");
  await s.press("Apply", { seconds: 40 });
  await s.closed(60);
  await s.press("Overview", { in: "nav" });
  await s.press("debian", { in: "table" });
  await s.press("Edit…", { in: "section|Firmware" });
  await s.write("Connection", "Network");
  await s.press("Save");
  await s.closed(60);
  const v = (await call(s.p, "GET", "/vms")).find((x) => x.settings.name === "debian");
  s.check("it is in it", JSON.stringify([v.settings.networks, v.next]).includes("office"));
});
task("colleague", "Let a colleague use two machines and nothing else", async (s) => {
  s.word = word();
  await s.press("Users", { in: "nav" });
  await s.press("New user");
  await s.write("Name", "eva");
  await s.write("Password", s.word);
  await s.write("Role", "Operator");
  await s.write("Applies to", "Only these machines");
  await s.click("dialog label|web (100)");
  await s.click("dialog label|debian");
  await s.press("Create", { in: "dialog" });
  await s.closed();
  const eva = await open({ url: how.a, anyCertificate: true });
  try {
    await eva.signIn(s.word, "eva");
    await eva.see("debian", 30);
    s.check("they see those two and no other", (await call(eva, "GET", "/vms")).length === 2);
  } finally { await eva.close(); }
});
task("pair", "Add another node", async (s) => {
  const other = await open({ url: how.b, anyCertificate: true });
  try {
    await other.signIn(how.passwords.b);
    const o = counting(other);
    await o.begin();
    await o.press("Nodes", { in: "nav" });
    await s.press("Nodes", { in: "nav" });
    const line = (p) => p.js(`return document.querySelector("dialog[open] .code pre").textContent`);
    await o.press("Pair with a node…");
    await s.press("Pair with a node…");
    const [ofB, ofA] = [await line(other), await line(s.p)];
    await other.shot("task-pair-line.png");
    for (const [x, text, name] of [[s, ofB, "b"], [o, ofA, "a"]]) {
      await x.press("Copy", { in: "dialog" });
      await x.write("Its line", text);
      // Here they are written by the trial: by their names in it, and the address by which each one reaches the other.
      await x.p.write("Name", name);
      await x.p.write("Address", name === "b" ? how.address : how.address.replace(".11:", ".10:"));
      if (x === o) await x.press("Let the other one manage this node", { in: "dialog" });
      await x.p.shot(`task-pair-${name}.png`, "dialog[open]");
      await x.press("Pair", { in: "dialog" });
      await x.closed();
    }
    for (const k of ["presses", "fields", "pages"]) s.n[k] += o.n[k];
    await s.p.until("the other one is not managed from here", `return (await (await fetch("/api/nodes")).json()).nodes.length === 1`, 60);
  } finally { await other.close(); }
});
task("move", "Move a machine that runs to another node", async (s) => {
  await call(s.p, "POST", "/vms", { id: 120, settings: { name: "db", cores: 1, memory_mib: 256, networks: [{ mode: "user" }] }, disks: [{ size_gib: 1 }] });
  await until("it is not there", async () => (await call(s.p, "GET", "/vms")).some((v) => v.id === 120), 30);
  await call(s.p, "POST", "/vms/120/power/start");
  await running(s.p, "db");
  await s.begin();
  await s.press(actions("db"));
  await s.press("Migrate…");
  await s.press("Migrate", { in: "dialog", seconds: 60 });
  await s.closed(60);
  await until("it does not arrive", () => node("b", "pgrep -fc 'oxhive-120( |$)'") > 0 && node("a", "pgrep -fc 'qemu.*oxhive-120( |$)'") < 1, 180);
});
task("empty", "Empty a node, to change its memory", async (s) => {
  const b = (await call(s.p, "GET", "/nodes")).nodes.find((n) => n.name === "b").fingerprint;
  await until("the machine is still on its way", async () => { const l = await call(s.p, "GET", `/at/${b}/vms`); return l.length > 0 && l.every((v) => !v.migration); }, 60);
  await s.begin();
  await s.press("Nodes", { in: "nav" });
  await s.press("Actions for b");
  await s.p.shot("task-empty-menu.png");
  await s.press("Move its machines away…");
  await s.see("Goes on running", 60);
  await s.p.shot("task-empty-said.png", "dialog[open]");
  await s.p.until("not all are looked at", `return !document.querySelector("dialog[open]").innerText.includes("Being checked")`, 60);
  await s.click("dialog[open] .btn.primary");
  await until("it is not empty", () => Number(node("b", "pgrep -fc 'qemu.*oxhive-'")) < 1, 180);
  await s.see("has no machines", 60);
  await s.press("Close", { in: "dialog" });
});
task("night", "Know what happened last night", async (s) => {
  await s.click(".doing");
  await s.press("Show all");
  await s.press("Last night");
  await s.p.shot("task-night-said.png");
  s.check("it says from when to when, and how much of each", /^From .* to .*: .*failed, \d+ alerts?, \d+ done/m.test(await s.p.text("main")));
});
task("soon", "Know what will fail soon", async (s) => {
  await s.press("Nodes", { in: "nav" });
  await s.press("Capacity", { in: "nav|Capacity" });
  await s.see("What can run out", 30);
});
task("ten", "Copy a machine ten times", async (s) => {
  await s.press(actions("web"));
  await s.press("Copy it as it is now…");
  await s.write("How many", "10");
  await s.press("Start them");
  await s.press("Copy", { in: "dialog" });
  await s.closed(120);
  await until("there are not ten", async () => (await call(s.p, "GET", "/vms")).filter((v) => /^web-copy-\d+$/.test(v.settings.name)).length === 10, 120);
});
task("import", "Bring a machine from another platform", async (s) => {
  await s.press("Images", { in: "nav" });
  await s.press("Disk images", { in: "nav|Disk images" });
  await s.file(".vmdk", join(how.files, "old-server.vmdk"));
  await s.press("Create machine…", { seconds: 60 });
  await s.press("Import", { in: "dialog" });
  await until("it is not a machine", async () => (await call(s.p, "GET", "/vms")).some((v) => v.settings.name === "old-server"), 120);
});
task("container", "Start a container whose data outlives it", async (s) => {
  await s.press("New container…");
  await s.press("Turn on");
  await s.see("An application of a registry", 60);
  await s.write("From", "An application of a registry");
  await s.write("Name", "public.ecr.aws/docker/library/redis:7-alpine");
  await s.press("Continue");
  // The computers of the trial share their address with others, and a registry may have had enough of it: another one has the same.
  if (await s.p.until("", `const t = document.querySelector("dialog[open]")?.innerText ?? ""; return t.includes("Data that should outlive it") ? "there" : t.includes("downloaded too much") && "much"`, 180) === "much") {
    await s.p.write("Name", "mirror.gcr.io/library/redis:7-alpine");
    await s.p.press("Continue");
  }
  await s.see("Data that should outlive it", 180);
  await s.press("Create", { in: "dialog" });
  await s.closed(180);
  await until("it does not run", async () => (await call(s.p, "GET", "/containers")).data?.some((c) => /redis/.test(c.settings.name) && c.state === "running"), 60);
  s.check("it has its volume", (await call(s.p, "GET", "/containers/volumes")).length > 0);
});
task("update", "Update the node, up to where the new version is chosen", async (s) => {
  await s.press("Nodes", { in: "nav" });
  await s.press("Updates", { in: "nav|Updates" });
  await s.press("Choose a new version…", { seconds: 30 });
  await s.p.shot("task-update.png");
});
task("password", "Change the password", async (s) => {
  const next = word();
  await s.click(".btn.user");
  await s.press("My account");
  await s.press("Change password…");
  await s.write("Current password", how.passwords.a);
  await s.write("New password", next);
  await s.write("Repeat it", next);
  await s.press("Change", { in: "dialog" });
  await s.closed();
  how.passwords.a = next;
});
task("factor", "Come back in without the telephone of the second factor", async (s) => {
  const eva = await open({ url: how.a, anyCertificate: true });
  try {
    await eva.signIn(tasks.find((t) => t.id === "colleague").word, "eva");
    const mine = tasks.find((t) => t.id === "colleague").word, { secret } = await call(eva, "POST", "/account/totp", { password: mine });
    await call(eva, "PUT", "/account/totp", { code: code(secret) });
    await eva.go("/");
    await call(eva, "POST", "/logout").catch(() => {});
    await eva.go("/");
    const e = counting(eva);
    await e.write("User", "eva", { seconds: 40 });
    await e.write("Password", mine);
    await e.press("Log in");
    await sleep(1500);
    await e.click("details summary").catch(() => {});
    await eva.shot("task-factor-lost.png");
    if (!/administrator/i.test(await eva.text())) s.stranger = "the page where the code is asked for does not say what to do without the telephone";
    // Whoever administers takes it away.
    await s.press("Users", { in: "nav" });
    await s.press("Actions for eva");
    await s.press("Turn off second factor…");
    await s.click("dialog[open] .btn.primary, dialog[open] .btn.destructive");
    await s.closed();
    await eva.go("/");
    await eva.signIn(mine, "eva");
    for (const k of ["presses", "fields"]) s.n[k] += e.n[k];
  } finally { await eva.close(); }
});
task("alert", "Read an alert on a telephone and act", async (s) => {
  await call(s.p, "POST", "/vms", { id: 130, settings: { name: "mail", cores: 1, memory_mib: 256, networks: [], autostart: { order: 0, delay_secs: 0 } }, disks: [] });
  await until("it is not there", async () => (await call(s.p, "GET", "/vms")).some((v) => v.id === 130), 30);
  await call(s.p, "POST", "/vms/130/power/start");
  await running(s.p, "mail");
  // The one who watches looks from time to time, and has to have seen it on.
  await sleep(45000);
  node("a", "pkill -9 -f 'qemu.*oxhive-130( |$)'");
  const phone = await open({ url: how.a, anyCertificate: true, phone: true });
  try {
    await phone.signIn(how.passwords.a);
    const f = counting(phone);
    await f.begin();
    await phone.see("mail stopped, and nobody asked for it", 90);
    await phone.shot("task-alert-phone.png");
    const there = await phone.js(`return !!button("Start", ".signs")`);
    if (there) await f.press("Start", { in: ".signs" });
    else { s.stranger = "the first screen says it and has no button to start it"; await f.press("mail"); await f.press("Start"); }
    await running(phone, "mail");
    Object.assign(s.n, f.n);
  } finally { await phone.close(); }
});
task("undo", "Undo a mistake: the wrong settings", async (s) => {
  await s.press("web", { in: "table" });
  await s.press("Edit…", { in: "section|Firmware" });
  await s.write("Firmware", "UEFI");
  await s.press("Save");
  await s.p.press("Save", { seconds: 4 }).then(() => s.n.presses++, () => {});
  await s.closed(60);
  await s.press("Forget the change");
  await s.gone("Forget the change", 30);
});
task("proof", "Know whether the backups would really work", async (s) => {
  await s.press("Backups", { in: "nav" });
  await s.press("Actions for", { in: "tr|web" });
  await s.press("Test restore");
  await until("it does not end", async () => (await call(s.p, "GET", "/backups")).items.some((b) => b.trial && b.trial.outcome !== "running"), 1000);
  s.check("it started", (await call(s.p, "GET", "/backups")).items.some((b) => b.trial?.outcome === "started"));
  await s.see("Started", 30);
});
task("off", "Shut everything down in order", async (s) => {
  await s.press("Nodes", { in: "nav" });
  await s.press("Actions for a");
  await s.press("Switch off the node…");
  await s.see("down first", 30);
  await s.p.shot("task-off-said.png");
  s.check("it says what does not come back by itself", /Nobody starts these again with the node: .*web/.test(await s.p.text("dialog[open]")));
  // The node of the trial is needed until the end: that its system shuts the machines down has a trial of its own.
  s.n.presses++;
});

const p = await open({ url: how.a, anyCertificate: true }), done = [], failed = [];
const signed = async () => { if (!await p.js(`return !document.querySelector("input[name=password]") || !!document.querySelector("dialog[open]")`)) await p.signIn(how.passwords.a); };
for (const t of tasks) {
  if (ONLY && !ONLY.includes(t.id) && t.id !== "enter") continue;
  const s = counting(p), began = Date.now();
  let why = "";
  try {
    if (t.id !== "enter") { await signed(); await alive(p); await s.begin(); }
    await t.run(s);
  } catch (e) { why = e.message.slice(0, 400); }
  t.word = s.word;
  const row = { id: t.id, title: t.title, ...s.n, seconds: Math.round((Date.now() - began) / 1000), why, stranger: s.stranger ?? "" }, most = limits[t.id];
  done.push(row);
  await p.shot(`task-${t.id}.png`).catch(() => {});
  if (why) writeFileSync(join(SHOTS, `task-${t.id}.txt`), `${why}\n\n${await p.text().catch(() => "")}\n\n${p.errors.splice(0).join("\n")}\n`);
  const longer = most && ["presses", "fields", "pages"].filter((k, i) => row[k] > most[i]);
  if (why) failed.push(`${t.id}: ${why}`);
  else if (longer?.length) failed.push(`${t.id}: it needs more ${longer.join(" and ")} than written: ${row.presses}, ${row.fields} and ${row.pages}, and it was ${most.join(", ")}`);
  if (most && s.stranger) failed.push(`${t.id}: a stranger stops: ${s.stranger}`);
  say(why ? "FAILED" : "ok    ", t.id, `${row.presses} presses, ${row.fields} fields, ${row.pages} pages, ${row.seconds} s`, why, s.stranger ? `| STOPS: ${s.stranger}` : "");
  if (why) await p.go("/").catch(() => {});
}
await p.close();
console.log(`TASKS ${JSON.stringify(done)}`);
for (const f of failed) say("FAILED", f);
say(`${done.length} tasks, ${failed.length} failed`);
process.exit(failed.length ? 1 : 0);
