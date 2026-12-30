// A move that is advised and that takes a machine away from somebody, accepted in a real browser. balance.py starts it once the
// balance has moved by itself all that it may: URL_, PASSWORD, MACHINE, WHO (who has it here) and OUT, where it leaves what it did.
import { writeFileSync } from "node:fs";
import { trial } from "./page.mjs";

const { URL_, PASSWORD, MACHINE, WHO, OUT } = process.env, did = {};
const ready = (p) => p.until("it can be accepted", `const b = button("Move…"); return b && !b.disabled && b.getAttribute("aria-disabled") !== "true"`, 900);

await trial("it fits in a phone", { url: URL_, phone: true }, async (p) => {
  await p.signIn(PASSWORD);
  await p.go("/#/placement");
  await ready(p);
  await p.press("Move…");
  await p.see(`${MACHINE}: ${WHO} would lose it`, 60);
  p.check("nothing of who would lose it is cut", await p.js(`const d = document.querySelector("dialog[open]"); return d.scrollWidth <= d.clientWidth && [...d.querySelectorAll(".state")].every((e) => e.getBoundingClientRect().right <= innerWidth)`));
  await p.shot("losing-phone.png");
  await p.press("Cancel");
  did.phone = true;
});

await trial("accepted by a person", { url: URL_ }, async (p) => {
  await p.signIn(PASSWORD);
  await p.go("/#/placement");
  await ready(p);
  const said = await p.text(".advice li");
  p.check("the advice says why it does not move by itself, without names", said.includes(`${MACHINE} only moves if somebody asks: 1 person would lose it`) && !said.includes(WHO), said);
  await p.shot("losing-advice.png");
  await p.press("Move…");
  // At once, before the answer of the other node can be read.
  await p.press("Move");
  await p.see("Read above who would lose it, and accept it again if that is right", 60);
  const dialog = await p.text("dialog[open]");
  p.check("who loses it is said by name, and one press was not enough", dialog.includes(`${MACHINE}: ${WHO} would lose it`), dialog);
  await p.shot("losing.png");
  did.asked = true;
  await p.press("Move");
  await p.closed();
  await p.see("1 rule, all met", 300);
  p.check("accepted again, it was moved", true);
  // Before signing in it asks who somebody is, and it is nobody.
  const faults = p.errors.filter((e) => !/ 401 .*\/api\/me$/.test(e));
  p.check("the page has no errors", !faults.length, faults.join("\n"));
  did.moved = MACHINE;
});
writeFileSync(OUT, JSON.stringify(did));
