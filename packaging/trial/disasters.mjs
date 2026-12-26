// What a person presses to take a node out of the cluster. Only for disasters.py, which knows what has to come of it:
//   PAGE=http://… PASSWORD=… node disasters.mjs remove NODE | leave NODE | cancel NODE | out
import { trial } from "./page.mjs";
const [what, name] = process.argv.slice(2);

await trial(`cluster ${what}`, { url: process.env.PAGE }, async (p) => {
  await p.signIn(process.env.PASSWORD);
  await p.go("/#/cluster");
  if (what === "remove") {
    await p.press(`Actions for ${name}`, { seconds: 40 });
    await p.press("Remove from the cluster…");
    await p.write(`Write ${name} to confirm`, name, { seconds: 30 });
    console.log((await p.text("dialog[open]")).replace(/\s*\n\s*/g, " | "));
    await p.shot("remove.png");
    await p.write("Your password", process.env.PASSWORD);
    await p.press("Remove", { in: "dialog[open]" });
    await p.closed(60);
    await p.see("Removed nodes", 30);
  } else if (what === "leave" || what === "cancel") {
    // In the page of the node itself, which empties it first.
    await p.press(`Actions for ${name}`, { seconds: 40 });
    await p.press("Remove from the cluster…");
    await p.write("Your password", process.env.PASSWORD, { seconds: 30 });
    const said = await p.text("dialog[open]");
    console.log(said.replace(/\s*\n\s*/g, " | "));
    await p.shot(`${what}.png`);
    if (said.includes("I accept these risks")) await p.press("I accept these risks");
    await p.press("Empty it and leave", { in: "dialog[open]" });
    await p.closed(60);
    if (what === "leave") return;
    await p.go("/#/availability");
    await p.press("End maintenance", { in: `table[aria-label="Nodes"] tr|${name}`, seconds: 20 });
    await p.gone("End maintenance", 90);
    await p.shot("cancelled.png");
  } else await p.see("This node was removed from the cluster on", 40);
  console.log((await p.text("main")).replace(/\s*\n\s*/g, " | "));
  await p.shot(`cluster-${what}.png`);
});
