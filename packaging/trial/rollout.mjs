// What a person presses in Nodes, Updates, for rollout.py:
//   PAGE=http://… PASSWORD=… node rollout.mjs ACTION …
import { resolve } from "node:path";
import { trial } from "./page.mjs";
const [what, ...given] = process.argv.slice(2);
const read = (x) => console.log(`READ ${JSON.stringify(x ?? "")}`);

const actions = {
  async says(p, words, seconds) {
    try { await p.see(words, Number(seconds ?? 60)); } finally { read(await p.text(".versions")); }
    await p.shot(`updates-${words.replace(/\W+/g, "-").slice(0, 40).toLowerCase()}.png`);
  },
  async refused(p, words) {
    await actions.says(p, words);
    p.check("no version can be chosen", await p.js(`return button("Choose a new version…", null)?.disabled ?? true`));
  },
  /** Both files, or only the first one. `wrong` is what the dialog has to say, and nothing if it has to be taken. */
  async upload(p, pkg, signature, wrong) {
    await p.press("Choose a new version…", { seconds: 60 });
    const { result } = await p.send("Runtime.evaluate", { expression: `document.querySelector("dialog[open] input[type=file]")` });
    await p.send("DOM.setFileInputFiles", { objectId: result.objectId, files: [pkg, signature].filter(Boolean).map((f) => resolve(f)) });
    await p.press("Upload");
    // The page begins it with a capital letter.
    if (wrong) await p.until(`the dialog does not say "${wrong}"`, `return clean([...document.querySelectorAll("dialog[open]")].at(-1)?.innerText ?? "").toLowerCase().includes(${JSON.stringify(wrong.toLowerCase())})`, 180);
    else { await p.closed(180); await p.see("is ready", 30); }
    read(await p.text(wrong ? "dialog[open]" : ".versions"));
  },
  async nodes(p) {
    await p.press("Update several nodes…", { seconds: 60 });
    read(await p.text("dialog[open]"));
    await p.shot("several-nodes.png");
    await p.press("Update the nodes");
    await p.closed();
    await p.see("Updating the nodes to", 30);
  },
  async stop(p) {
    await p.press("Stop after this node", { seconds: 60 });
    await p.see("Stopping after the node that is being updated", 30);
  },
  async one(p, version) {
    await p.press("Update this node…", { seconds: 60 });
    read(await p.text("dialog[open]"));
    await p.press("Update");
    await p.closed();
    // The service of the page restarts too, and that ends the session: the same tab asks for the password, and goes on where it was.
    await p.until("the page did not ask for the password after the restart", `return Boolean(document.querySelector("input[name=password]"))`, 400);
    await p.shot("asks-again.png");
    await p.write("User", "admin", { seconds: 40 });
    await p.write("Password", process.env.PASSWORD);
    await p.press("Log in");
    await actions.says(p, `Version ${version} is working`, 400);
    p.check("after logging in it is still in Updates", await p.js(`return location.hash === "#/updates"`));
  },
  async return(p, version) {
    await p.press(`Return to ${version}…`, { seconds: 60 });
    read(await p.text("dialog[open]"));
    await p.shot("return.png");
    await p.press("Return");
    await p.closed();
  },
};

await trial([what, ...given.map((x) => x.split("/").at(-1))].join(" "), { url: process.env.PAGE }, async (p) => {
  await p.signIn(process.env.PASSWORD);
  await p.go("/#/updates");
  await actions[what](p, ...given);
});
