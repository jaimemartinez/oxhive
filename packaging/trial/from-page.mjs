// Whoever is told of the alerts, added from the page as an administrator does: the second factor is turned on, the form is filled in, the test
// is sent, it is removed, and the second factor is turned off. Only for alerts.py and everyday.py, which see what arrives.
//   PAGE=http://… PASSWORD=… SECRET=… node from-page.mjs webhook NAME ADDRESS | mail NAME SERVER FROM TO USER
// SECRET is the one of the webhook, or the password of the mail server.
import { createHmac } from "node:crypto";
import { trial } from "./page.mjs";
const [kind, name, ...rest] = process.argv.slice(2), { PAGE, PASSWORD, SECRET } = process.env;

/** The six digits of an authenticator (RFC 6238). Each one works once, so it waits for the next one. */
function authenticator(p, key) {
  const bits = [...key.replace(/[\s=]/g, "")].map((c) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0")).join("");
  const secret = Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)));
  const step = () => Math.floor(Date.now() / 30000);
  let last = 0;
  return async () => {
    while (step() <= last) await p.sleep(500);
    last = step();
    const at = Buffer.alloc(8);
    at.writeBigUInt64BE(BigInt(last));
    const d = createHmac("sha1", secret).update(at).digest(), from = d[19] & 15;
    return String((d.readUInt32BE(from) & 0x7fffffff) % 1000000).padStart(6, "0");
  };
}

const row = `table[aria-label="Destinations"] tr|${name}`, FACTOR = "section.panel|Second factor";
const add = async (p) => {
  await p.go("/#/alerts");
  await p.see("Who is told", 40);
  // The first one is only there while nobody is told.
  await p.press(kind === "mail" ? "Send them by mail or to a webhook…" : "Add…");
};

await trial(`from the page, by ${kind}`, { url: PAGE }, async (p) => {
  await p.signIn(PASSWORD);
  await add(p);
  await p.see("So it asks for a second factor, and you have none yet.");
  await p.press("Turn it on in your account");
  await p.press("Turn on", { in: FACTOR, seconds: 30 });
  await p.write("Current password", PASSWORD);
  await p.press("Continue");
  const code = authenticator(p, await p.until("there is no key for the authenticator", `return inside("dialog[open] pre.secret")?.innerText`, 30));
  await p.write("Code it shows", await code());
  await p.press("Turn on");
  await p.press("I have saved it", { seconds: 30 });
  await p.see("On, with an authenticator app", 30);

  await add(p);
  await p.write("Name", name);
  if (kind === "webhook") {
    await p.write("By", "Webhook");
    await p.write("Address", rest[0]);
    p.check("the page gives a secret of its own", /^whsec_[A-Za-z0-9+/]{32}$/.test(await p.value("Secret")));
    await p.write("Secret", SECRET);
  } else {
    const [server, from, to, user] = rest;
    for (const [field, value] of [["Sent to", to], ["Sent from", from], ["Mail server", server], ["User of the server", user], ["Password of the server", SECRET]]) await p.write(field, value);
  }
  await p.write("Your current password", PASSWORD);
  await p.write("Code", await code());
  await p.shot(`from-page-${kind}.png`);
  await p.press("Add");
  // Both are in this same computer, which nobody has accepted yet. The page itself sees it if it is http://.
  if (kind === "webhook") await p.see("Use https://, or accept that the address is inside your network");
  else {
    await p.see("It is an address of this node or of a private network", 30);
    await p.write("Code", await code());
  }
  await p.press("It is this node or a server inside my network");
  await p.press("Add");
  await p.closed(60);
  await p.until("it is not in the list", `return !!inside(${JSON.stringify(row)})`, 30);
  p.check("the list says where it was added", (await p.text(row)).includes("Added from this page"), await p.text(row));
  await p.press("Try it", { in: row });
  await p.press("Try it", { in: "dialog[open]" });
  await p.closed(90);
  await p.until("the list does not say that it works", `return inside(${JSON.stringify(row)})?.innerText.includes("Works")`, 30);
  await p.shot(`from-page-${kind}-added.png`);
  await p.press("Remove", { in: row });
  await p.press("Remove", { in: "dialog[open]" });
  await p.closed();
  await p.until("it is still in the list", `return !inside(${JSON.stringify(row)})`, 30);

  await p.go("/#/account");
  await p.press("Turn off", { in: FACTOR, seconds: 30 });
  await p.write("Current password", PASSWORD);
  await p.write("Code", await code());
  await p.press("Turn off", { in: "dialog[open]" });
  await p.closed();
  await p.press("Turn on", { in: FACTOR, seconds: 30 });
});
