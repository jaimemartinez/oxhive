// What a person presses in "Alerts". Only for everyday.py, which knows what has to come of it:
//   PASSWORD=… node everyday.mjs lines | test NAME | silence MACHINE REASON | end-silence REASON | accept MACHINE
import { trial } from "./page.mjs";
const [what, name, reason] = process.argv.slice(2);

// Each table by its name: an alert that ended has the same words as the one that is under way.
const row = (table, words) => `table[aria-label="${table}"] tr|${words}`;

const actions = {
  async lines(p) {
    await p.press("Send them by mail or to a webhook…");
    // Where a destination is added in the page, the lines are behind another button.
    const file = `[...document.querySelectorAll("dialog[open] button")].some((b) => b.textContent.includes("Write it in the file of the node instead"))`;
    await p.until("there are neither lines nor a button for them", `return document.body.innerText.includes("Add these lines to the file of the alerts") || ${file}`);
    if (await p.js(`return ${file}`)) await p.press("Write it in the file of the node instead…");
    await p.see("Add these lines to the file of the alerts");
    const text = await p.js(`return [...document.querySelectorAll("dialog[open] pre, dialog[open] code")].map((e) => e.textContent).find((t) => t.includes("[[email]]")) ?? null`);
    p.check("the page gives the lines for mail", text);
    console.log(`LINES ${JSON.stringify(text)}`);
  },
  async test(p) {
    // The first versions only send it. The later ones wait until it arrives, and say why if it does not: what has to come of it, everyday.py knows.
    const older = await p.until("the destination has no button for a test", `const b = [...document.querySelectorAll('table[aria-label="Destinations"] button')].map((x) => x.textContent.trim());
      return b.includes("Send a test") ? "older" : b.includes("Try it") && "newer"`, 30) === "older";
    await p.press(older ? "Send a test" : "Try it", { in: row("Destinations", name) });
    await p.press(older ? "Send" : "Try it", { in: "dialog[open]" });
    if (older) await p.closed();
    else console.log(`SAID ${await p.until("the test does not end", `const d = document.querySelector("dialog[open]"), e = d?.querySelector(".error"); return !d ? "it arrived" : e?.innerText.trim()`, 120)}`);
  },
  async silence(p) {
    await p.press("Actions for", { in: row("Alerts", name) });
    await p.press("Silence…");
    await p.write("For", "1 hour");
    await p.write("Reason", reason);
    await p.press("Silence");
    await p.closed();
    await p.see(reason);
    await p.see("1 silenced");
  },
  async "end-silence"(p) {
    await p.see(name);
    await p.press("End now", { in: row("Silences", name) });
    await p.gone(name);
  },
  async accept(p) {
    await p.press("Actions for", { in: row("Alerts", name) });
    await p.press("It is meant to be stopped");
    await p.see("Everything that is watched is fine");
  },
};

await trial(`alerts ${what}`, { url: "http://127.0.0.1:8080" }, async (p) => {
  await p.signIn(process.env.PASSWORD);
  await p.go("/#/alerts");
  await p.see("Who is told", 30);
  await actions[what](p);
  await p.shot(`alerts-${what}.png`);
});
