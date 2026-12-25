// What the chapter "Install it" does in the page. install.py calls it with the address and the passwords.
import { spawn } from "node:child_process";
import { createHmac } from "node:crypto";
import { once } from "node:events";
import { readFileSync, writeFileSync } from "node:fs";
import { say, sleep, trial } from "../page.mjs";

const { URL: url, FIRST: first, NEW: now, STATE: file, NAMED: named, TO: to } = process.env;

/** What an authenticator app shows for that key. Each code is good once, so it waits for one that was not used. */
let used = 0;
async function code(key) {
  const letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567", bits = [...key.replace(/\s/g, "")].map((c) => letters.indexOf(c).toString(2).padStart(5, "0")).join("");
  const secret = Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)));
  let step;
  while ((step = Math.floor(Date.now() / 30000)) <= used) await sleep(500);
  used = step;
  const n = Buffer.alloc(8);
  n.writeBigUInt64BE(BigInt(step));
  const h = createHmac("sha1", secret).update(n).digest(), at = h[19] & 15;
  return String((h.readUInt32BE(at) & 0x7fffffff) % 1e6).padStart(6, "0");
}
const account = async (p) => { await p.press("Account of admin"); await p.press("My account"); await p.see("Second factor"); };
const leave = async (p) => { await p.press("Account of admin"); await p.press("Log out"); await p.see("Password"); };
/** What the log in page says that is wrong, or nothing if it let us in. */
const refused = async (p) => (await p.until("it neither let us in nor said why", `const e = document.querySelector("form .error")?.innerText; return e ? { e } : !document.querySelector("input[name=password]") && {}`, 90)).e;
const said = async (f) => { try { await f(); return ""; } catch (e) { return e.message; } };
/** The password and then the code, as the page asks for them. */
async function both(p, second) {
  await p.go(url);
  await p.write("Password", now, { seconds: 40 });
  await p.press("Log in");
  await p.until("it does not ask for a code", `const c = document.querySelector("input[name=code]"); return c && seen(c)`, 30);
  await p.write("Code", second);
  // What it said when it asked for the code would be there until the answer comes.
  await p.js(`document.querySelector("form .error").textContent = ""`);
  await p.press("Log in");
  return refused(p);
}

const cases = {
  async first() {
    await trial("the browser warns about the certificate", { url, pictures: false }, async (p) => {
      p.check("it does not show the page", !(await p.js(`return !!document.querySelector("input[name=password]")`)));
      say("       it says:", (await p.text()).split("\n").filter(Boolean).slice(0, 2).join(" / "));
    });
    // Its pictures would show the key and the codes.
    await trial("the first entry and the second factor", { url, anyCertificate: true, pictures: false }, async (p) => {
      await p.signIn(first);
      await account(p);
      await p.press("Change password");
      await p.write("Current password", first);
      await p.write("New password", "short");
      await p.write("Repeat it", "short");
      await p.press("Change", { in: "dialog" });
      const short = await said(() => p.closed(3));
      p.check("a short one is refused", short, "it closed");
      say("       it says:", short);
      await p.write("New password", now);
      await p.write("Repeat it", now);
      await p.press("Change", { in: "dialog" });
      await p.closed();
      await leave(p);
      const old = await said(() => p.signIn(first));
      p.check("the password of the log is no longer valid", /Wrong user or password/.test(old), old);
      await p.signIn(now);

      await account(p);
      await p.press("Turn on", { in: "section|Second factor" });
      await p.write("Current password", now);
      await p.press("Continue");
      await p.see("Add Oxhive to your authenticator");
      const key = await p.js(`return document.querySelector("dialog pre.secret").textContent`);
      p.check("the key can be opened on the device", await p.js(`return /^otpauth:\\/\\/totp\\//.test(button("open it on this device")?.href)`));
      await p.write("Code it shows", "000000");
      await p.press("Turn on", { in: "dialog" });
      const wrong = await said(() => p.closed(5));
      p.check("a wrong code turns nothing on", wrong, "it closed");
      say("       it says:", wrong);
      await p.write("Code it shows", await code(key));
      await p.press("Turn on", { in: "dialog" });
      await p.see("Recovery codes");
      const codes = (await p.js(`return front().querySelector("pre.secret").textContent`)).trim().split("\n");
      p.check("there are recovery codes", codes.length >= 5, codes.length);
      await p.press("I have saved it");
      await leave(p);
      p.check("a code of the app lets in", !(await both(p, await code(key))));
      await leave(p);
      p.check("a recovery code lets in", !(await both(p, codes[0])));
      await leave(p);
      p.check("and only once", await both(p, codes[0]));
      p.check("the next one is good", !(await both(p, codes[1])));
      writeFileSync(file, JSON.stringify({ code: codes[2] }), { mode: 0o600 });

      const [program, ...rest] = JSON.parse(process.env.RESTART), restart = spawn(program, rest, { stdio: ["pipe", "inherit", "inherit"] }), ended = once(restart, "close");
      restart.stdin.end(`${process.env.SUDO}\n`);
      const words = [];
      await p.until("it does not ask to log in again", async () => {
        const [now, out] = await p.js(`return [clean([...document.querySelectorAll(".lost")].filter(seen)[0]?.innerText), !!document.querySelector("input[name=password]")]`);
        if (now && now !== words.at(-1)) words.push(now);
        return out;
      }, 90);
      p.check("the service restarts", (await ended)[0] === 0);
      say("       meanwhile the page says:", words.join(" / ") || "nothing");
    });
  },

  // After the command for a lost password: the new one is enough.
  async lost() {
    await trial("after losing the password and the phone", { url, anyCertificate: true }, async (p) => {
      await p.signIn(now);
      await account(p);
      p.check("the second factor is off", await p.js(`return !!button("Turn on", "section|Second factor")`));
      await leave(p);
      p.check("a recovery code is not a password", await said(() => p.signIn(JSON.parse(readFileSync(file, "utf8")).code)));
    });
  },

  // A name and a certificate that the browser trusts: no warning, a passkey, and a phone.
  async trusted() {
    const name = new URL(named).hostname, there = { url: named, hosts: to ? { [name]: to } : {} };
    await trial("no warning, and a passkey", { ...there, pictures: false }, async (p) => {
      p.check("the browser trusts it", await p.js(`return isSecureContext && !!document.querySelector("input[name=password]")`));
      const device = await p.passkeys();
      await p.signIn(now);
      await p.press("Nodes");
      await p.press("Certificate");
      await p.see(name);
      await p.shot("certificate.png");
      say("       its page:", (await p.text("main")).replace(/\s+/g, " ").slice(0, 500));
      await account(p);
      await p.press("Add passkey");
      await p.write("Name", "This computer");
      await p.write("Current password", now);
      await p.press("Continue");
      await p.closed();
      await p.see("This computer");
      p.check("the device keeps it for that name", (await device.kept())[0]?.at === name, JSON.stringify(await device.kept()));
      await leave(p);
      await p.press("Log in with a passkey");
      p.check("it lets in without the password", !(await refused(p)));
      await account(p);
      await p.press("Turn on", { in: "section|Second factor" });
      await p.write("With", "My passkeys");
      await p.write("Current password", now);
      await p.press("Continue");
      await p.see("Recovery codes");
      await p.press("I have saved it");
      await leave(p);
      await p.write("Password", now);
      await p.press("Log in");
      // The browser asks for it by itself after the password.
      await p.until("the password and the passkey do not let in", `return !document.querySelector("input[name=password]")`, 30);
      p.check("the password and the passkey let in", true);
      await leave(p);
      await device.person(false);
      await p.press("Log in with a passkey");
      const why = await refused(p);
      p.check("without the check of the person it does not let in", why);
      say("       it says:", why);
      await device.person(true);
      await p.press("Log in with a passkey");
      await p.until("it does not let in after that", `return !document.querySelector("input[name=password]")`, 30);
      await account(p);
      await p.press("Turn off", { in: "section|Second factor" });
      await p.write("Current password", now);
      await p.press("Turn off", { in: "dialog" });
      await p.closed();
      await p.press("Remove", { in: "tr|This computer" });
      await p.write("Current password", now);
      await p.press("Remove", { in: "dialog" });
      await p.closed();
      await leave(p);
      await p.press("Log in with a passkey");
      p.check("once removed, it does not let in", await refused(p));
      p.check("the page has no faults of its own", !p.errors.some((e) => /TypeError|ReferenceError/.test(e)), p.errors.join("; "));
    });
    await trial("with the finger, on a phone", { ...there, phone: true }, async (p) => {
      const wide = async (where) => p.check(`${where}: nothing goes out of the screen`, await p.js(`return document.documentElement.scrollWidth <= innerWidth + 1`));
      await wide("log in");
      await p.signIn(now);
      await sleep(1500);
      await wide("overview");
      await p.shot("phone-overview.png");
      for (const place of ["Storage", "Networks", "Images", "Backups", "Users", "Nodes"]) {
        await p.press("Menu");
        await p.press(place);
        await p.until(`${place} did not open`, `return [...document.querySelectorAll("h1")].some((e) => seen(e) && clean(e.innerText).startsWith(${JSON.stringify(place.slice(0, -1))}))`);
        await sleep(800);
        await wide(place);
        await p.shot(`phone-${place.toLowerCase()}.png`);
      }
      await p.press("Menu");
      await p.press("Overview");
      await p.press("New machine");
      await p.write("Install from", "Nothing for now");
      await p.write("Name", "from-the-phone");
      await p.write("Memory", "0.5");
      await p.write("Disk", "1");
      await p.shot("phone-new.png");
      const small = await p.js(`return [...front().querySelectorAll("button, input:not([type=hidden]), select, summary")].filter(seen).map((e) => e.closest("label.check") ?? e).filter((e) => e.getBoundingClientRect().height < 40).map(nameOf)`);
      p.check("what is touched is as high as a finger", !small.length, small.join(", "));
      await p.press("Create");
      await p.closed(60);
      await p.see("from-the-phone");
      await sleep(800);
      await wide("the machine");
      await p.shot("phone-machine.png");
    });
  },

  async wrong() {
    await trial("too many wrong passwords", { url, anyCertificate: true }, async (p) => {
      let words = "", n = 0;
      while (!/Too many/.test(words) && ++n < 30) words = await said(() => p.signIn("not this one"));
      p.check("it asks to wait", /Too many attempts; wait a few minutes/.test(words), words);
      say(`       after ${n}`);
    });
  },

  // Removed and installed again: the password and the machine are there.
  async again() {
    await trial("installed again", { url, anyCertificate: true }, async (p) => { await p.signIn(now); await p.see("from-the-phone"); });
  },
};
await cases[process.argv[2]]();
