// What a person looks at and presses in "Alerts" and in "Capacity". Only for alerts.py, which knows what has to come of it:
//   PAGE=http://127.0.0.1:PORT PASSWORD=… node alerts.mjs begun TITLE | ended TITLE | press TITLE ACTION | put-away TITLE REASON | bring-back TITLE | prices NAME…
import { trial } from "./page.mjs";
const [what, ...args] = process.argv.slice(2);

const row = (table, words) => `table[aria-label="${table}"] tr|${words}`;
const read = (text) => console.log(`READ ${JSON.stringify(text)}`);
const alerts = async (p) => { await p.go("/#/alerts"); await p.see("Who is told", 40); };
const capacity = async (p) => { await p.go("/#/advice"); await p.see("What if", 40); };

const actions = {
  /** It is in the table of those under way, and what it says there. */
  async begun(p, title) {
    await alerts(p);
    await p.until(`"${title}" is not among the alerts`, `return !!inside(${JSON.stringify(row("Alerts", title))})`, 40);
    read(await p.text(row("Alerts", title)));
  },
  /** It is only in the table of those that ended. */
  async ended(p, title) {
    await alerts(p);
    await p.until(`"${title}" is not among those that ended`, `return !!inside(${JSON.stringify(row("Ended", title))})`, 40);
    await p.until(`"${title}" is still under way`, `return ![...document.querySelectorAll('table[aria-label="Alerts"] tr')].some((e) => e.innerText.includes(${JSON.stringify(title)}))`, 40);
  },
  async press(p, title, action) {
    await alerts(p);
    await p.press("Actions for", { in: row("Alerts", title), seconds: 40 });
    await p.press(action);
    await p.until(`"${title}" is still under way`, `return ![...document.querySelectorAll('table[aria-label="Alerts"] tr')].some((e) => e.innerText.includes(${JSON.stringify(title)}))`, 60);
  },
  async "put-away"(p, title, reason) {
    await capacity(p);
    await p.see(title, 60);
    await p.press(`Put away: ${title}`);
    await p.write("Why", reason);
    await p.press("Put away", { in: "dialog[open]" });
    await p.closed();
    await p.see("1 thing put away", 60);
    await p.click("summary|1 thing put away");
    await p.see(reason);
    read(await p.text("details[open]"));
  },
  async "bring-back"(p, title) {
    await capacity(p);
    await p.click("summary|1 thing put away", { seconds: 60 });
    await p.press("Bring back");
    await p.gone("1 thing put away", 60);
    await p.press(`Put away: ${title}`, { seconds: 60 });
  },
  async prices(p, ...names) {
    await capacity(p);
    await p.press("Costs");
    await p.press("Set the prices…", { seconds: 40 });
    for (const [field, value] of [["Currency", "EUR"], ["The node cost", 1200], ["And lasts", 5], ["Energy", 0.2], ["Space", 10], ["At rest", 50], ["All cores busy", 150]]) await p.write(field, value);
    await p.write("Groups", `Office: ${names.join(", ")}`);
    await p.press("Send it each Monday, where the alerts go");
    await p.press("Save");
    await p.closed();
    for (const name of names) await p.until(`${name} has no cost`, `return !!inside(${JSON.stringify(row("Cost of each machine", name))})`, 60);
    await p.see("Office");
    read(await p.text("main"));
  },
};

await trial(`alerts ${what}`, { url: process.env.PAGE }, async (p) => {
  await p.signIn(process.env.PASSWORD);
  await actions[what](p, ...args);
  await p.shot(`alerts-${what}-${String(args[0] ?? "").replace(/[^a-z0-9]+/gi, "-").slice(0, 60)}.png`);
});
