// What a person looks at and presses for the faults of faults.py:
//   PAGE=http://… PASSWORD=… node faults.mjs repair | panel MACHINE TEXT | ended MACHINE TEXT | usage MACHINE
import { trial } from "./page.mjs";
const [what, id, words] = process.argv.slice(2);
const read = (x) => console.log(`READ ${JSON.stringify(x ?? "")}`);

await trial(`${what} ${id ?? ""}`.trim(), { url: process.env.PAGE }, async (p) => {
  await p.signIn(process.env.PASSWORD);
  if (what === "repair") {
    await p.go("/#/networks");
    await p.see("The node is not as it was decided", 90);
    await p.shot("not-as-decided.png");
    await p.press("Repair");
    await p.sleep(1500);
    read(await p.text("dialog[open]"));
    if (await p.js(`return !!document.querySelector("dialog[open] .btn.primary")`)) await p.click("dialog[open] .btn.primary");
    await p.sleep(3000);
    if (await p.js(`return !!button("Keep", null)`)) await p.press("Keep");
    await p.gone("The node is not as it was decided", 90);
  } else {
    await p.go(`/#/vm/${id}`);
    if (what === "panel") {
      await p.see(words, 60);
      read(await p.text("section.panel|Priority, guarantees and limits"));
      await p.js(`inside("section.panel|Priority, guarantees and limits").scrollIntoView({ block: "center" })`);
    } else if (what === "ended") {
      await p.see(words, 60);
      read(await p.text('section[aria-label="Why it is off"]'));
    } else await p.see("Latency", 60);
    await p.shot(`${what}-${id}.png`);
  }
});
