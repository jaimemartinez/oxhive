// The page of the rules and of the advice, pressed in a real browser. balance.py starts it once the nodes have measured
// their machines, all of them on the node `a`: URL_, PASSWORD, and OUT, the file where it leaves what it did.
import { writeFileSync } from "node:fs";
import { trial } from "./page.mjs";

const { URL_, PASSWORD, OUT } = process.env, did = {};
const options = { url: URL_ };
const PLACE = "/#/placement";
/** Ticks a machine or a node of the dialog. */
const tick = (p, text) => p.click(`dialog[open] label|${text}`);
/** What the button that ends the dialog is now. */
const off = (p, name) => p.js(`return button(${JSON.stringify(name)}).disabled`);

await trial("rules and advice", options, async (p) => {
  await p.signIn(PASSWORD);
  await p.go(PLACE);
  await p.see("No rules", 60);
  p.check("nothing moves by itself until somebody chooses it", (await p.text()).includes("Nothing moves by itself"));

  await p.press("Add a rule");
  p.check("a rule cannot be saved without machines", await off(p, "Save"));
  await p.write("Name", "All apart");
  await p.write("If it cannot be met", "Leave a machine off");
  for (const m of ["one", "two", "three", "four"]) await tick(p, `${m} on a`);
  await p.see("cannot be met with the 3 nodes", 20);
  p.check("one that cannot be met is refused while it is written", await off(p, "Save"));
  await p.shot("refused.png");
  await tick(p, "four on a");
  await p.gone("cannot be met with the 3 nodes", 20);
  await p.until("it can be saved", `return !button("Save").disabled`, 20);
  p.check("without one of the machines it can be", true);
  await p.key("Escape");
  await p.see("No rules");

  await p.press("Add a rule");
  await p.write("Name", "Not on a");
  await p.write("These machines run", "On any node but some");
  await tick(p, "one on a");
  // The machines say more than their node.
  await p.js(`const e = [...document.querySelectorAll("dialog[open] input[name=node]")].find((x) => labelOf(x) === "a"); e.click();`);
  await p.see("Saving it moves nothing and stops nothing", 20);
  await p.see("This would be advised: Move one to", 20);
  await p.shot("written.png");
  await p.press("Save");
  await p.closed();
  await p.see("1 of 1 rule not met", 30);

  // The advice, before and after.
  await p.until("both nodes were asked", `const b = button("Move…"); return b && !b.disabled && b.getAttribute("aria-disabled") !== "true"`, 900);
  const said = await p.text(".advice li");
  p.check("the advice says what is wrong, what is gained and what it costs", /is not met: one should not be on a/.test(said) && /is met/.test(said) && /(At least|Between|About) .* in all, copying/.test(said) && /stopped for a moment/.test(said), said);
  await p.shot("advice.png");
  await p.press("Move…");
  await p.see("If a move fails, that machine stays where it was");
  await p.shot("accept.png");
  await p.press("Move");
  await p.closed();
  await p.see("1 rule, all met", 300);
  p.check("with one press it was moved, and the rule is met", true);
  did.moved = "one";

  await p.press("Who moves them…");
  await p.write("A move that is advised", "Is made by itself at certain hours");
  await p.write("From, in UTC", "01:00").catch(() => {});
  // A field of time takes its value from the keyboard only in the order of the language of the browser.
  await p.js(`for (const [n, v] of [["from", "01:00"], ["to", "05:00"]]) { const e = document.querySelector("dialog[open] input[name=" + n + "]"); e.value = v; e.dispatchEvent(new Event("input", { bubbles: true })); }`);
  await p.press("Save");
  await p.closed();
  await p.see("Machines move by themselves from 01:00 to 05:00 UTC", 30);
  p.check("the hours are kept", true);
  await p.press("Who moves them…");
  await p.write("A move that is advised", "Is made when somebody accepts it");
  await p.press("Save");
  await p.closed();
  await p.see("Nothing moves by itself", 30);

  await p.press("Actions of Not on a");
  await p.press("Delete…");
  await p.press("Delete");
  await p.closed();
  await p.see("No rules", 30);
  // Before signing in nobody is known, and the rule that cannot be met was refused, as it should be.
  const faults = p.errors.filter((e) => !/ 401 .*\/api\/me$/.test(e) && !/ 400 .*\/api\/balance\/rules\/check$/.test(e));
  p.check("the page has no errors", !faults.length, faults.join("\n"));
  did.deleted = true;
});

await trial("the same on a phone", { ...options, phone: true }, async (p) => {
  await p.signIn(PASSWORD);
  await p.go(PLACE);
  await p.see("No rules", 60);
  p.check("it fits", await p.js(`return document.documentElement.scrollWidth <= innerWidth`));
  await p.press("Add a rule");
  await p.write("Name", "From the phone");
  await tick(p, "two on a");
  await tick(p, "three on a");
  await p.see("Saving it moves nothing and stops nothing", 20);
  await p.shot("phone.png");
  await p.press("Save");
  await p.closed();
  await p.see("1 of 1 rule not met", 30);
  did.phone = true;
});
writeFileSync(OUT, JSON.stringify(did));
