// Capacity, pressed in a real browser with its real module. balance.py starts it twice: with the three nodes, and once `c` has
// lost its power. URL_, PASSWORD, GONE (the node that does not answer, or nothing), START (the number of a machine that is off)
// OUT, the file where it leaves what it read, and ORDER, the one where it asks balance.py to break something: it is done once the file is gone.
import { existsSync, writeFileSync } from "node:fs";
import { trial } from "./page.mjs";

const { URL_, PASSWORD, GONE, START, OUT, ORDER } = process.env, did = {};
const one = (text) => text.replace(/\s+/g, " ");

async function order(p, what) {
  writeFileSync(ORDER, what);
  for (let i = 0; existsSync(ORDER); i++) {
    if (i > 600) throw new Error(`nobody did "${what}"`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

/** Asks how many of ten machines of 1 GiB fit, and what is said at once and in the end. */
async function ask(p) {
  await p.press("Answer");
  await p.until("an answer", `return document.querySelector(".outcome table") && !document.querySelector(".outcome").innerText.includes("Looking at the nodes")`, 60);
  const text = one(await p.text(".outcome")), rows = await p.js(`return [...document.querySelectorAll(".outcome tbody tr")].map((r) => [...r.cells].map((c) => clean(c.innerText)))`);
  const [, room] = /there is room for (\d+) of 10/.exec(text) ?? [];
  return { text, rows, room: Number(room ?? (text.startsWith("Yes") ? 10 : NaN)) };
}

async function look(p, phone) {
  await p.signIn(PASSWORD);
  const before = Date.now();
  await p.go("/#/advice");
  await p.see("As of", 120);
  // The page is not left with what the module had seen some minutes ago.
  await p.gone("looking again", 60);
  const at = await p.js(`return (await (await fetch("/api/advice")).json()).data.at`);
  p.check("opening the page makes it look again", at * 1000 > before - 60_000, `${Math.round((before - at * 1000) / 1000)} s old`);
  await p.shot(phone ? "capacity-phone.png" : GONE ? "capacity-gone.png" : "capacity.png");
  await p.press("What if");
  await p.write("What if", "I add machines");
  for (const [k, v] of [["How many", "10"], ["Processor", "1"], ["Memory", "1"], ["Disk", "0"]]) await p.write(k, v, { in: ".ask" });
  const first = await ask(p);
  p.check("it says how many fit", first.room >= 0 && first.room < 10, first.text);
  p.check("it says of when that is, and what is counted", /With what there was at/.test(first.text) && /what its QEMU takes besides/.test(first.text), first.text);
  p.check("what each node keeps for itself is said", /The rest is for the node itself/.test(first.text), first.text);
  if (GONE) p.check("the node that does not answer is not counted on", first.text.includes(`do not answer now: ${GONE}`), first.text);
  p.check("it fits", await p.js(`return document.documentElement.scrollWidth <= innerWidth`));
  return first;
}

await trial(GONE ? "capacity without one of the nodes" : "capacity", { url: URL_ }, async (p) => {
  let restarted = Infinity;
  const first = did.first = await look(p);
  if (START) {
    // As from another place: this page is not told.
    const status = await p.js(`return (await fetch("/api/vms/${START}/power/start", { method: "POST", headers: { "x-oxhive": "1" } })).status`);
    p.check("a machine starts", status >= 200 && status < 300, status);
    await p.until("it runs", `return (await (await fetch("/api/vms/${START}")).json()).status === "running"`, 60);
    const then = did.then = await ask(p);
    p.check("one that has just started is counted the first time that it is asked", then.room < first.room, `${first.room} and ${then.room} | ${JSON.stringify([first.rows, then.rows])}`);
    await p.shot("what-if.png");

    // The module goes on, and the page too, but it does not reach what it has to look at.
    await order(p, "cut");
    const old = did.old = await ask(p);
    p.check("if it cannot look again it answers with what it knew, and says so", /This is old: it could not look again, and answers with what it saw at .+/.test(old.text) && old.room === then.room && !old.text.includes("With what there was at"), old.text);
    await p.shot("old.png");
    await p.go("/#/nodes");
    await p.go("/#/advice");
    await p.see("it could not look again", 60);
    p.check("and so does the page when it is opened", (await p.text(".head")).includes("As of"), await p.text(".head"));
    await p.shot("old-page.png");
    await order(p, "back");
    await p.press("What if");
    await p.write("What if", "I add machines");
    for (const [k, v] of [["How many", "10"], ["Processor", "1"], ["Memory", "1"], ["Disk", "0"]]) await p.write(k, v, { in: ".ask" });
    const again = did.again = await ask(p);
    p.check("once it can, it says no more that it is old", again.text.includes("With what there was at") && !again.text.includes("This is old"), again.text);
    // Other cases, with other words. One that hangs is waited for 15 s, and then it is said.
    await order(p, "hang");
    await p.go("/#/nodes");
    await p.go("/#/advice");
    await p.see("There is no news from the module that gives this", 60);
    p.check("if the module hangs the page says that it has no news of it", true);
    await p.shot("module-hangs.png");
    await order(p, "alone");
    await p.go("/#/nodes");
    await p.go("/#/advice");
    await p.see("As of", 180);
    p.check("and the page is right once it was replaced", true);
    await order(p, "stop");
    await p.go("/#/nodes");
    await p.go("/#/advice");
    await p.see("The service that gives advice is not running on this node", 60);
    p.check("without the module the page says that it is not running", true);
    await p.shot("without-module.png");
    restarted = p.errors.length;
    await order(p, "start");
    // The whole service started again, and it keeps no session.
    await p.signIn(PASSWORD);
    await p.go("/#/nodes");
    await p.go("/#/advice");
    await p.see("As of", 180);
    p.check("and it is back with the module", true);
  }
  // Before signing in nobody is known, and while the service starts again nothing answers.
  const faults = p.errors.filter((e, i) => !/ 401 .*\/api\/me$/.test(e) && !(i >= restarted && e.startsWith("Failed to load resource")));
  p.check("the page has no errors", !faults.length, faults.join("\n"));
});
if (!GONE) await trial("capacity on a phone", { url: URL_, phone: true }, async (p) => {
  did.phone = await look(p, true);
  await p.shot("what-if-phone.png");
});
writeFileSync(OUT, JSON.stringify(did));
