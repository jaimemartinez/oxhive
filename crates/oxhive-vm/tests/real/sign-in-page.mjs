// What is asked to sign in, pressed in a real browser: an administrator requires a second factor, one person sets up a passkey
// and another one an app, and a page that nobody touches for five minutes logs out.
//
//   cargo build -p oxhive-vm
//   node crates/oxhive-vm/tests/real/sign-in-page.mjs target/debug/oxhive-vm
//
// Node 22 or later, and Chrome or Chromium. The passwords are made here, and the data folder is gone at the end.
import { spawn, spawnSync } from "node:child_process";
import { createHmac, randomBytes } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { open, say, sleep } from "../../../../packaging/trial/page.mjs";

const program = resolve(process.argv[2]), data = mkdtempSync(join(tmpdir(), "oxhive-sign-in-")), url = "http://localhost:18007";
const password = `Trial-${randomBytes(8).toString("hex")}`;
let failed = 0;
const check = (what, good, detail = "") => { say(good ? "good  " : "FAILED", what, good ? "" : detail); if (!good) failed++; };

/** The code of an authenticator app at this moment. */
function code(secret) {
  const bits = [...secret.replace(/\s/g, "")].map((c) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0")).join(""), at = Buffer.alloc(8);
  at.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000)));
  const sum = createHmac("sha1", Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)))).update(at).digest(), i = sum.at(-1) & 15;
  return String((sum.readUInt32BE(i) & 0x7fffffff) % 1e6).padStart(6, "0");
}
const secret = (p) => p.js(`return [...document.querySelectorAll("pre.secret")].at(-1).textContent`);
const ask = (p, method, path, body) => p.js(`const r = await fetch("/api${path}", { method: "${method}", headers: { "x-oxhive": "1", "content-type": "application/json" }, body: ${body ? JSON.stringify(JSON.stringify(body)) : "undefined"} }); return { status: r.status, body: await r.json().catch(() => null) }`);
async function arrive(p, user) {
  await p.go(url);
  await p.write("User", user, { seconds: 40 });
  await p.write("Password", password);
  await p.press("Log in");
}

async function main() {
  const boss = await open({ url });
  await boss.signIn(password);
  for (const name of ["ana", "leo"]) check(`${name} is made`, (await ask(boss, "POST", "/users", { name, password, access: { role: "viewer", vms: null } })).status === 204);
  await boss.go(`${url}/#/account`);
  await boss.press("Turn on…");
  await boss.write("Current password", password);
  await boss.press("Continue");
  await boss.see("Add Oxhive to your authenticator");
  await boss.write("Code it shows", code(await secret(boss)));
  await boss.press("Turn on");
  await boss.see("Recovery codes");
  const codes = (await secret(boss)).split("\n");
  await boss.press("I have saved it");
  await boss.go(`${url}/#/users`);
  await boss.press("Sign-in rules…");
  await boss.write("Second factor", "Required for everybody");
  await boss.write("Code", codes[0]);
  await boss.shot("sign-in-rules.png");
  await boss.press("Save");
  await boss.closed();
  const rules = (await ask(boss, "GET", "/sign-in")).body;
  check("the rules are the ones that were chosen", rules.second_factor === "everybody" && rules.idle_minutes === 60 && rules.longest_hours === 12, JSON.stringify(rules));

  const ana = await open({ url });
  const device = await ana.passkeys();
  await arrive(ana, "ana");
  await ana.see("a second factor is required here", 30);
  await ana.shot("set-up.png");
  check("nothing else answers before", (await ask(ana, "GET", "/vms")).status === 403);
  await ana.write("Your password", password);
  await ana.press("Continue");
  await ana.see("Recovery codes", 30);
  await ana.press("I have saved them");
  await ana.see("Overview", 30);
  check("one goes on with a passkey", (await ask(ana, "GET", "/vms")).status === 200 && (await device.kept()).length === 1);

  const leo = await open({ url });
  await arrive(leo, "leo");
  await leo.see("a second factor is required here", 30);
  await leo.write("With", "An authenticator app");
  await leo.write("Your password", password);
  await leo.press("Continue");
  await leo.see("Enter this key", 30);
  await leo.write("Code it shows", code(await secret(leo)));
  await leo.press("Turn on");
  await leo.see("Recovery codes", 30);
  await leo.press("I have saved them");
  await leo.see("Overview", 30);
  check("and with an app", (await ask(leo, "GET", "/vms")).status === 200);

  const shorter = await ask(boss, "PUT", "/sign-in", { second_factor: "everybody", idle_minutes: 5, longest_hours: 12, proof: { code: codes[1] } });
  check("five minutes are accepted", shorter.status === 204, JSON.stringify(shorter));
  // Ana moves the mouse now and then, and leo leaves the page open.
  await leo.js(`dispatchEvent(new PointerEvent("pointermove"))`);
  for (let i = 0; i < 11; i++) { await ana.js(`dispatchEvent(new PointerEvent("pointermove"))`); await sleep(30_000); }
  await leo.see("You were logged out because nobody was using the page", 20);
  check("a page that only refreshes itself logs out", true);
  check("one that is used does not", (await ask(ana, "GET", "/me")).status === 200);
}

const set = spawnSync(program, ["--data", data, "passwd"], { input: `${password}\n`, encoding: "utf8" });
if (set.status) throw new Error(set.stderr);
const server = spawn(program, ["--data", data, "serve", "--listen", "127.0.0.1:18007", "--accel", "tcg"], { stdio: ["ignore", "ignore", "inherit"] });
try {
  for (let i = 0; ; i++) {
    if (await fetch(url).then((r) => r.ok, () => false)) break;
    if (i > 150) throw new Error("The server did not start");
    await sleep(200);
  }
  await main();
} catch (e) { check("the trial", false, e.stack); }
server.kill();
await sleep(1000);
rmSync(data, { recursive: true, force: true });
say(failed ? `${failed} FAILED` : "All good");
process.exit(failed ? 1 : 0);
