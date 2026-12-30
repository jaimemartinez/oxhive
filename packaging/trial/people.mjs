// What the chapters of people do, pressed in the page: roles, groups, tags, networks, projects and the audit log. Each person has
// a browser of their own. It starts its own Oxhive in an empty folder, and removes it at the end.
//
//   node packaging/trial/people.mjs FOLDER_WITH_THE_PROGRAMS
//
// Linux, with QEMU, Chrome and Node 22. With THROWAWAY=1, on a server that is thrown away afterwards and with sudo without a password,
// it also makes networks and fills the drive of the audit log.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { open, say, sleep, trial } from "./page.mjs";

const bin = resolve(process.argv[2] ?? "target/debug"), whole = process.env.THROWAWAY === "1";
const work = mkdtempSync(join(tmpdir(), "oxhive-people-")), data = join(work, "data"), log = join(data, "audit"), down = join(work, "down");
const url = "http://127.0.0.1:18480", word = () => randomBytes(9).toString("hex"), sudo = (...a) => execFileSync("sudo", ["-n", ...a], { stdio: ["ignore", "inherit", "inherit"] });
const pass = { ana: word(), marta: word(), luis: word() };
const started = [];
mkdirSync(log, { recursive: true });
mkdirSync(down);

/** Its output, without printing it: the first password is in it. */
function run(program, args, options = {}) {
  const c = spawn(program, args, { stdio: ["ignore", "pipe", "pipe"], ...options }), out = { text: "" };
  for (const s of [c.stdout, c.stderr]) s.on("data", (b) => { out.text += b; });
  started.push(c);
  return out;
}

async function server() {
  const env = { ...process.env };
  if (whole) {
    sudo("mount", "-t", "tmpfs", "-o", `size=2m,uid=${process.getuid()},mode=700`, "none", log);
    const socket = join(work, "net.sock");
    run("sudo", ["-n", join(bin, "oxhive-net"), "--data", join(work, "net"), "serve", "--node", "node-a", "--restore", "--listen", "127.0.0.1:18484", "--vm-user", execFileSync("id", ["-un"]).toString().trim(), "--vm-socket", socket]);
    env.OXHIVE_NET = socket;
    await sleep(3000);
  }
  const out = run(join(bin, "oxhive-vm"), ["--data", data, "serve", "--listen", "127.0.0.1:18480", "--supervisor", "127.0.0.1:1"], { env });
  for (let i = 0; i < 300; i++) {
    const first = /Password: (\S+)/.exec(out.text)?.[1];
    if (first && await fetch(url).then((r) => r.ok, () => false)) return first;
    await sleep(200);
  }
  throw new Error(`The server did not start: ${out.text.replace(/Password: \S+/, "Password: (hidden)")}`);
}

/** The same request that a program of this person would make, whatever the page shows or hides. */
const call = (p, method, path, body) => p.js(`const r = await fetch("/api${path}", { method: ${JSON.stringify(method)}, headers: { "x-oxhive": "1", "content-type": "application/json" }, body: ${body === undefined ? "undefined" : JSON.stringify(JSON.stringify(body))} });
  const t = await r.text(); let v = t; try { v = JSON.parse(t); } catch {} return { status: r.status, body: v };`);
const settings = async (p, id) => (await call(p, "GET", `/vms/${id}`)).body.settings;
const tags = async (p, id, list) => call(p, "PUT", `/vms/${id}`, { ...await settings(p, id), tags: list });
const said = async (f) => { try { await f(); return ""; } catch (e) { return e.message; } };
/** Reads the page again, as somebody who presses F5. */
const again = async (p) => { await p.send("Page.reload"); await sleep(1500); };
const part = async (p, ...names) => { for (const n of names) await p.press(n, { in: "nav" }).catch(() => p.press(n)); await sleep(600); };
const tick = (p, text) => p.click(`dialog label|${text}`);
/** What the dialog says that changes, before it is saved. What was written stays open behind it, for whoever goes back. */
async function review(p, what, save = "Save") {
  const last = "dialog|What changes";
  await p.see("What changes");
  await sleep(300);
  const text = (await p.text(last)).replace(/\s+/g, " ");
  say(`       ${what}:`, text);
  await p.press(save, { in: last });
  await p.closed();
  await sleep(500);
  return text;
}
async function enter(user, password = pass[user]) {
  const p = await open({ url });
  await p.signIn(password, user);
  await sleep(1200);
  return p;
}
async function newMachine(p, name, more = async () => {}) {
  await part(p, "Overview");
  await p.press("New machine");
  if (await p.value("Install from") !== "Nothing for now") await p.write("Install from", "Nothing for now");
  await p.write("Name", name);
  await p.write("Memory", "0.5");
  await p.write("Disk", "1");
  await more(p);
  await p.press("Create", { in: "dialog" });
}
async function newUser(p, name, role, on) {
  await part(p, "Users");
  await p.press("New user");
  await p.write("Name", name);
  await p.write("Password", pass[name]);
  await p.write("Role", role);
  await p.write("Applies to", on === null ? "Everything" : "Only these machines");
  for (const m of on ?? []) await tick(p, m);
  await p.press("Create", { in: "dialog" });
  await p.closed();
}

let marta, ana, luis;
try {
  const first = await server();
  const admin = async (name, body) => trial(name, { url }, async (p) => { await p.signIn(first); await sleep(1000); await body(p); p.check("the page has no faults of its own", !p.errors.some((e) => /TypeError|ReferenceError/.test(e)), p.errors.join("; ")); });

  await admin("a person with one machine", async (p) => {
    for (const name of ["web-1", "db-1"]) { await newMachine(p, name); await p.closed(60); await p.see(name); }
    await newUser(p, "marta", "Viewer", ["web-1"]);
    await newUser(p, "ana", "Administrator", ["db-1"]);
    marta = await enter("marta");
    const text = await marta.text();
    p.check("she sees hers", text.includes("web-1"), text.slice(0, 600));
    p.check("and not the other", !text.includes("db-1"), text.slice(0, 600));
    await marta.press("web-1");
    await sleep(800);
    const why = await said(() => marta.press("Start", { seconds: 2 }));
    p.check("she cannot start it, and the page says which permission is missing", /it is off: Your role does not include this: it needs “Start, stop and pause”, which Operator has/.test(why), why);
    const no = await call(marta, "POST", "/vms/100/power/start"), hidden = await call(marta, "GET", "/vms/101"), none = await call(marta, "GET", "/vms/999");
    say("       the server says:", JSON.stringify([no, hidden, none]));
    p.check("the server refuses it too", no.status === 403, JSON.stringify(no));
    p.check("what she does not see answers like what does not exist", hidden.status === none.status && hidden.body.error?.replace("101", "") === none.body.error?.replace("999", ""), JSON.stringify([hidden, none]));
    p.check("she has no page of users", !await marta.js(`return !!button("Users", "nav")`));
    p.check("nor its answer", (await call(marta, "GET", "/users")).status === 403);
  });

  await admin("a role of one's own, a group and a tag", async (p) => {
    p.check("the tag is put", (await tags(p, 100, ["shop"])).status < 300);
    await part(p, "Users", "Roles and groups");
    await p.press("New role");
    await p.write("Name", "doors");
    for (const t of ["See machines, containers", "Use the console", "Start, stop and pause"]) await tick(p, t);
    await p.press("Continue");
    p.check("a new role changes nothing yet", (await review(p, "the role")).includes("Nobody gains or loses anything now"));
    await p.press("New group");
    await p.write("Name", "shop");
    await tick(p, "marta");
    await p.press("Add a role");
    await p.write("Role", "doors");
    await p.write("Over", "Machines and containers with a tag");
    await p.write("Tag", "shop");
    await p.shot("people-group.png", "dialog");
    await p.press("Continue");
    const text = await review(p, "the group");
    p.check("it says who gains what", /marta Gains, over .*Start, stop and pause/.test(text), text);
    p.check("and what the tag begins to do", /The tag shop begins to give access. It counts for web-1/.test(text), text);
    await p.shot("people-roles.png");
    await marta.press("Start", { seconds: 10 });
    await marta.see("Running", 40);
    p.check("she starts it without entering again nor loading the page", true);

    // The why, which is the same that decides.
    await p.press("Who can do what?");
    await p.write("Who", "marta");
    await p.write("About", "web-1 (100)");
    await p.see("by the group shop");
    say("       why:", (await p.text("dialog")).replace(/\s+/g, " ").slice(0, 700));
    await p.shot("people-why.png", "dialog");
    await p.press("Close");
  });

  await admin("a tag that somebody else put", async (p) => {
    ana = await enter("ana");
    p.check("ana puts it on her machine", (await tags(ana, 101, ["shop"])).status < 300);
    p.check("and it gives nothing", (await call(marta, "GET", "/vms/101")).status === 404);
    await part(p, "Users", "Roles and groups");
    await p.see("nobody has accepted it yet for db-1");
    await p.shot("people-tag.png");
    await p.press("Give access…");
    await p.press("Give access", { in: "dialog" });
    await p.closed();
    p.check("once accepted, it does", (await call(marta, "GET", "/vms/101")).status === 200);
    await tags(ana, 101, []);
    p.check("ana takes it off, and it is over at once", (await call(marta, "GET", "/vms/101")).status === 404);
    await tags(ana, 101, ["shop"]);
    p.check("putting it back does not give it back", (await call(marta, "GET", "/vms/101")).status === 404);
    await tags(ana, 101, []);
  });

  if (whole) await admin("a network is given apart", async (p) => {
    await part(p, "Networks");
    await p.press("New network");
    await p.write("Name", "inside");
    await p.write("Addresses", "10.10.0.0/24");
    await p.press("Continue");
    await p.press("Apply");
    await p.closed(60);
    await newUser(p, "luis", "Viewer", []);
    const give = async (role, over, what, value) => {
      await p.press("Actions for luis");
      await p.press("Roles…");
      await p.press("Add a role");
      const at = await p.js(`return document.querySelectorAll("dialog[open] [role=group]").length`), row = `dialog [role=group]:nth-of-type(${at})`;
      await p.write("Over", over, { in: row });
      await p.write("Role", role, { in: row });
      if (what) await p.write(what, value, { in: row }); else await p.click(`${row} label|${value}`);
      await p.press("Continue");
      return review(p, `luis, ${role}`);
    };
    await give("Administrator", "Some machines", null, "db-1");
    luis = await enter("luis");
    const card = async () => { const s = await settings(luis, 101); return call(luis, "PUT", "/vms/101", { ...s, networks: [{ mode: "named", network: "inside" }] }); };
    const no = await card();
    say("       without the network:", JSON.stringify(no));
    p.check("he changes the machine, and not with that network", no.status === 403 || no.status === 404, JSON.stringify(no));
    await give("User of networks and storage", "A network", "Network", "inside");
    const yes = await card();
    p.check("with it, he does", yes.status < 300, JSON.stringify(yes));
    await call(p, "PUT", "/access/people/luis", { grants: [] });
  }); else await admin("another person", async (p) => { await newUser(p, "luis", "Viewer", []); luis = await enter("luis"); });

  await admin("a project", async (p) => {
    await part(p, "Users", "Roles and groups");
    await p.press("New project");
    await p.write("Tag", "lab");
    await p.write("Machines", "2");
    await p.write("Memory", "1");
    await p.write("Disk", "3");
    await p.press("Continue");
    await review(p, "the project");
    await p.press("New role");
    await p.write("Name", "makers");
    for (const t of ["See machines, containers", "Start, stop and pause", "Change settings and disks", "Delete machines and containers", "Create machines and containers"]) await tick(p, t);
    await p.press("Continue");
    await review(p, "the role");
    await part(p, "Users");
    await p.press("Actions for luis");
    await p.press("Roles…");
    await p.press("Add a role");
    await p.write("Role", "makers");
    await p.write("Over", "Machines and containers with a tag");
    await p.press("Continue");
    const empty = await said(() => p.closed(3));
    p.check("without a tag it says what is missing", /Write a tag/.test(empty), empty);
    // Nobody has a machine there yet: that is what a project is for.
    await p.write("Tag", "lab");
    await p.press("Add a role");
    const row = "dialog [role=group]:nth-of-type(2)";
    await p.write("Over", "A storage location", { in: row });
    await p.write("Location", "Data folder", { in: row });
    await p.shot("people-project-roles.png", "dialog");
    await p.press("Continue");
    await review(p, "luis");

    await again(luis);
    for (const [i, name] of ["test-1", "test-2"].entries()) {
      await newMachine(luis, name, async () => { if (!i) { await luis.see("Left in this project: 2 machines"); await luis.shot("people-project-new.png", "dialog"); } });
      await luis.closed(60);
      await luis.see(name);
    }
    await newMachine(luis, "test-3");
    const full = await said(() => luis.closed(20));
    p.check("the third does not fit", /project|limit/i.test(full), full);
    say("       it says:", full);
    await luis.press("Cancel");
    const mine = (await call(luis, "GET", "/vms")).body.map((v) => v.settings.name).sort().join();
    p.check("he only sees his own", mine === "test-1,test-2", mine);

    // Twelve at once, where one fits.
    const id = (await call(luis, "GET", "/vms")).body.find((v) => v.settings.name === "test-2");
    const model = { settings: { ...id.settings, tags: ["lab"] }, disks: [{ size_gib: 1 }] };
    await call(luis, "DELETE", `/vms/${id.id}`);
    await p.until("test-2 is not deleted", async () => (await call(luis, "GET", "/vms")).body.length === 1, 60);
    const all = await luis.js(`const b = ${JSON.stringify(model)}; const r = await Promise.all([...Array(12).keys()].map((i) => fetch("/api/vms", { method: "POST", headers: { "x-oxhive": "1", "content-type": "application/json" }, body: JSON.stringify({ ...b, settings: { ...b.settings, name: "many-" + i } }) }).then(async (r) => [r.status, await r.text()]))); return r;`);
    await sleep(8000);
    const left = (await call(luis, "GET", "/vms")).body.map((v) => v.settings.name);
    say("       twelve at once:", JSON.stringify(all.slice(0, 3)), "there are:", left.join());
    p.check("twelve asked for at once make one", left.length === 2, left.join());
    await part(p, "Users", "Roles and groups");
    await p.see("2 of 2");
    await p.shot("people-projects.png");
    await luis.press("Account of luis");
    await luis.press("My account");
    await luis.see("2 of 2");
  });

  await admin("the audit log", async (p) => {
    await call(marta, "DELETE", "/vms/100");
    await part(p, "Users", "Audit");
    await p.see("None was changed or removed", 30);
    await p.shot("people-audit.png");
    await p.write("User", "marta");
    await p.key("Enter");
    let rows = [];
    for (let i = 0; i < 60 && !(rows.length && rows.every((r) => r.includes("marta"))); i++) {
      await sleep(500);
      rows = await p.js(`return [...document.querySelectorAll("main [role=row], main tr")].map((r) => clean(r.innerText)).slice(1)`);
    }
    say("       of marta:", JSON.stringify(rows.slice(0, 6)));
    p.check("only hers are left", rows.length > 1 && rows.every((r) => r.includes("marta")), JSON.stringify(rows));
    p.check("what she was not allowed is there", rows.some((r) => r.includes("Refused")), JSON.stringify(rows));
    await p.click("button.deed|started machine 100");
    await p.see("In the browser");
    say("       one of them:", (await p.text("dialog")).replace(/\s+/g, " "));
    await p.shot("people-record.png", "dialog");
    await p.press("Close");
    await p.press("Clear");

    await p.press("Prove it later");
    const line = await p.js(`return document.querySelector("dialog pre").textContent`);
    await p.press("Close");
    const verify = (...more) => { const r = spawnSync(join(bin, "oxhive-vm"), ["--data", data, "audit", "verify", ...more], { encoding: "utf8" }); return { good: r.status === 0, text: (r.stdout + r.stderr).trim() }; };
    await newUserGone(p);
    const kept = verify("--head", line);
    say("       with the line that was kept:", kept.text);
    p.check("the line that was kept is still in it", kept.good, kept.text);

    await p.send("Browser.setDownloadBehavior", { behavior: "allow", downloadPath: down });
    await p.press("Export");
    await p.press("For a spreadsheet");
    await p.until("the file did not arrive", async () => readdirSync(down).some((f) => f.endsWith(".csv")), 20);
    const csv = readFileSync(join(down, readdirSync(down).find((f) => f.endsWith(".csv"))), "utf8").split("\n");
    say("       the first lines of the file:", JSON.stringify(csv.slice(0, 3)));
    p.check("the file has what was done", csv.some((l) => l.includes("marta")));

    // Somebody with the drive in their hand changes who it was.
    const file = readdirSync(log).map((f) => join(log, f)).find((f) => /"marta"/.test(readFileSync(f, "utf8"))), before = readFileSync(file);
    writeFileSync(file, before.toString().replace(/"marta"/, '"pedro"'));
    const changed = verify();
    say("       a name changed by hand:", changed.text);
    p.check("the order notices it", !changed.good, changed.text);
    await again(p);
    await part(p, "Users", "Audit");
    await p.see("The log was changed or damaged", 30);
    await p.shot("people-audit-changed.png");
    say("       the page:", (await p.text("main")).replace(/\s+/g, " ").slice(0, 400));
    writeFileSync(file, before);
    p.check("as it was, it is whole again", verify().good);

    if (!whole) return;
    try { execFileSync("dd", ["if=/dev/zero", `of=${join(log, "full")}`, "bs=4k"], { stdio: "ignore" }); } catch { /* until nothing fits, which is what was wanted */ }
    // What is left of the last block is filled too.
    let del;
    for (let i = 0; i < 60; i++) { del = await call(p, "PUT", "/users/ana", { access: { role: "viewer", vms: [] }, disabled: false }); if (del.status >= 400) break; }
    say("       with the drive of the log full:", JSON.stringify(del));
    p.check("nobody changes what others may do", del.status >= 400, JSON.stringify(del));
    const stop = await p.js(`const r = await fetch("/api/vms/100/power/stop", { method: "POST", headers: { "x-oxhive": "1" } }); return [r.status, r.headers.get("x-oxhive-not-recorded")]`);
    p.check("the rest goes on, and says that it was not written", stop[0] < 300 && stop[1] !== null, JSON.stringify(stop));
    await again(p);
    await part(p, "Users", "Audit");
    await p.see("The log cannot be written", 30);
    await p.shot("people-audit-full.png");
    rmSync(join(log, "full"));
    // The log looks at its drive again every two seconds, not at each request: four leave room for a slow server.
    let back;
    const freed = Date.now();
    while ((back = await call(p, "PUT", "/users/ana", { access: { role: "viewer", vms: [] }, disabled: false })).status >= 300 && Date.now() - freed < 4000) await new Promise((r) => setTimeout(r, 250));
    p.check(`with room again, it goes on (${Date.now() - freed} ms)`, back.status < 300, JSON.stringify(back));
    say("       and then:", verify().text);
  });

  await admin("somebody leaves", async (p) => {
    await part(p, "Users", "Roles and groups");
    await p.press("Actions for shop");
    await p.press("Delete…");
    const text = await review(p, "without the group", "Delete the group");
    p.check("it says who loses what", /marta Loses, over .*Start, stop and pause/.test(text), text);
    p.check("and she no longer has it", (await call(marta, "POST", "/vms/100/power/start")).status === 403);
    await part(p, "Users");
    await p.press("Actions for marta");
    await p.press("Disable…");
    await p.press("Disable", { in: "dialog" });
    await p.closed();
    p.check("her session is over", (await call(marta, "GET", "/vms")).status === 401);
    const no = await said(() => enter("marta"));
    p.check("and she does not come in again", no, "she came in");
    say("       it says:", no);
    // A machine goes on without the server that started it.
    await call(p, "POST", "/vms/100/power/stop");
    await sleep(3000);
  });
} catch (e) { say("FAILED", e.stack); process.exitCode = 1; } finally {
  for (const p of [marta, ana, luis]) await p?.close();
  for (const f of started) { if (f.spawnfile === "sudo") spawnSync("sudo", ["-n", "pkill", "-P", String(f.pid)]); else f.kill(); }
  await sleep(2000);
  if (whole) spawnSync("sudo", ["-n", "umount", log]);
  try { rmSync(work, { recursive: true, force: true }); } catch { /* the folder of the networks is of root */ }
}
process.exit(process.exitCode ?? 0);

/** Something that has to be written after the line was kept. */
async function newUserGone(p) {
  const r = await call(p, "PUT", "/users/ana", { access: { role: "administrator", vms: [101] }, disabled: false });
  p.check("the log goes on", r.status < 300, JSON.stringify(r));
}
