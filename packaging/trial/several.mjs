// What a person presses to join nodes, move machines, protect them and empty a node. Only for several.py, which knows what has to come
// of it. What it reads on the page goes out in lines of READ, as JSON.
//   PAGE=http://… PASSWORD=… node several.mjs ACTION …
import { trial } from "./page.mjs";
const [what, ...given] = process.argv.slice(2);
const read = (x) => console.log(`READ ${JSON.stringify(x)}`);

const actions = {
  async "let-in"(p) {
    await p.go("/#/nodes");
    await p.press("Let other nodes reach this one…");
    read(await p.value("Port"));
    await p.press("Let them in");
    await p.closed();
    await p.see("Paired nodes reach this one at TCP port 8445 of its addresses. Nobody else gets in.");
  },
  async key(p) {
    await p.go("/#/nodes");
    await p.press("Show this node's key…");
    await p.see("Fingerprint");
    read(await p.js(`return [...document.querySelectorAll("dialog[open] .plan code")].map((e) => e.textContent)`));
  },
  async pair(p, name, address, fingerprint) {
    await p.go("/#/nodes");
    await p.press("Pair with a node");
    await p.write("Name", name);
    await p.write("Address", address);
    await p.write("Fingerprint", fingerprint);
    await p.press("Pair");
    await p.closed();
    await p.see(name);
  },
  async manage(p, name, role) {
    await p.go("/#/nodes");
    await p.press(`Actions for ${name}`);
    await p.press("What it may do here…");
    await p.write("Manage this node", role);
    await p.press("Save");
    await p.closed();
  },
  async nodes(p, words, seconds) {
    await p.go("/#/nodes");
    try { await p.see(words, Number(seconds ?? 40)); } finally { read(await p.text("table")); }
  },
  async unpair(p, name) {
    await p.go("/#/nodes");
    await p.press(`Actions for ${name}`);
    await p.press("Unpair…");
    await p.press("Unpair");
    await p.closed();
  },
  async commands(p, path, button) {
    await p.go(`/#${path}`);
    await p.press(button);
    await p.sleep(500);
    read(await p.js(`return [...document.querySelectorAll("dialog[open] pre")].map((e) => e.textContent)`));
  },
  async cluster(p, words) {
    await p.go("/#/cluster");
    await p.see(words, 40);
  },
  async migrate(p, id, to, disks) {
    await p.go(`/#/vm/${id}`);
    await p.press("More actions", { seconds: 40 });
    await p.press("Migrate…");
    await p.write("Move to", to);
    await p.see("It can be moved.", 60);
    if (disks) { await p.write("Its disks", disks); await p.sleep(500); await p.see("It can be moved.", 60); }
    read(await p.text("dialog[open]"));
    await p.shot(`migrate-${id}.png`);
    await p.press("Migrate");
    await p.closed();
  },
  async unsettled(p, id, button) {
    await p.go(`/#/vm/${id}`);
    await p.see("Migration not settled", 90);
    read(await p.text("section.panel|Migration"));
    await p.shot(`not-settled-${id}.png`);
    if (!button) return;
    await p.press(`${button}…`);
    read(await p.text("dialog[open]"));
    await p.press(button);
    await p.gone("Migration not settled", 60);
  },
  // In the node that receives it, which does not have the machine in its list yet.
  async arrived(p, id, button) {
    await p.go("/#/nodes");
    await p.see(`Machine ${id}`, 90);
    await p.see("Start it here…", 10);
    read(await p.text("main"));
    await p.shot(`arrived-${id}.png`);
    if (!button) return;
    await p.press(`${button}…`);
    read(await p.text("dialog[open]"));
    await p.press(button);
    await p.gone(`Machine ${id}`, 60);
  },
  async protect(p, name, order) {
    await p.go("/#/availability");
    await p.press("Start it elsewhere…", { in: `table[aria-label="Machines that stay off if this node fails"] tr|${name}`, seconds: 60 });
    await p.write("Start order", order);
    read(await p.text("dialog[open]"));
    await p.press("Start it elsewhere");
    await p.closed();
  },
  async availability(p, words, seconds) {
    await p.go("/#/availability");
    try { await p.see(words, Number(seconds ?? 60)); } finally { read(await p.text("main")); }
    await p.shot("availability.png");
  },
  async plan(p) {
    await p.go("/#/availability");
    await p.press("Empty for maintenance…", { seconds: 60 });
    await p.see("Nothing has been touched", 90);
    read(await p.text("dialog[open]"));
    await p.shot("plan.png");
  },
  async empty(p) {
    await actions.plan(p);
    if (await p.js(`return !!document.querySelector("dialog[open] input[name=accept]")`)) await p.press("I accept these risks");
    await p.press("Start maintenance");
    await p.closed();
  },
  async "shut-down"(p, node) {
    await p.go("/#/availability");
    await p.see("cannot leave without stopping it", 200);
    read(await p.text(`table[aria-label="Nodes"] tr|${node}`));
    await p.shot("waiting-for-you.png");
    await p.press("Shut it down…", { in: `table[aria-label="Nodes"] tr|${node}` });
    read(await p.text("dialog[open]"));
    await p.press("Shut down and start elsewhere");
    await p.closed();
  },
  async end(p, node) {
    await p.go("/#/availability");
    await p.press("End maintenance", { in: `table[aria-label="Nodes"] tr|${node}`, seconds: 60 });
    await p.gone("End maintenance", 90);
    read(await p.text(`table[aria-label="Nodes"] tr|${node}`));
  },
};

await trial(what, { url: process.env.PAGE }, async (p) => {
  await p.signIn(process.env.PASSWORD);
  await actions[what](p, ...given);
});
