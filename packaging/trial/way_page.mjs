// The two cards for the way to the node, pressed in its page as a person does. It is a part of way_cluster.py, which says in its
// input what to do next, because it looks meanwhile at the files of the node and at the protected machines.
//
//   PASSWORD=… PAGE=https://ADDRESS_OF_THE_NODE:8443 MACHINES='["db","web"]' node packaging/trial/way_page.mjs
import { createInterface } from "node:readline";
import { trial } from "./page.mjs";

const { PAGE, PASSWORD, MACHINES } = process.env, address = new URL(PAGE).hostname, machines = JSON.parse(MACHINES);
const WAY = "section|The way to the node", WAITS = "A change waits for you to confirm it";

await trial("the way to the node in its page", { url: PAGE, anyCertificate: true, size: [1280, 1000] }, async (p) => {
  const said = async (f) => { try { await f(); return ""; } catch (e) { return e.message; } };
  const panel = async () => (await p.text(WAY)).replace(/\s+/g, " ");
  const dialog = async () => ((await p.text("dialog")) ?? "").replace(/\s+/g, " ");
  const off = (name) => p.js(`return button(${JSON.stringify(name)})?.disabled === true`);
  const cancel = async () => { await p.press("Cancel"); await p.closed(); };

  /** Until the exact change is on the screen. */
  async function choose(mode, picture) {
    await p.press("Use two cards…", { in: WAY, seconds: 60 });
    await p.see("Second card");
    p.check("it says that nothing changes yet", (await dialog()).includes("Nothing is changed yet"));
    await p.write("They work", mode);
    if (picture) await p.shot(`${picture}-choose.png`, "dialog");
    await p.press("See the change");
    await p.until("the change is not shown", `return Boolean(button("Make this change"))`, 60);
    if (picture) await p.shot(`${picture}-change.png`);
  }
  const accept = async () => {
    const text = await dialog();
    p.check("it names the machines that could stop", machines.every((m) => text.includes(m)) && text.includes("would be started on another node"), text);
    await p.press("Go on without emptying it");
  };

  const steps = {
    async look() {
      await p.see("The way to the node", 60);
      const text = await panel();
      p.check("it says the address of the node", text.includes(address), text);
      await p.shot("way-panel.png", WAY);
      await choose("One, and the other waits", "way");
      const change = await dialog();
      p.check("the exact change is there", change.includes("/etc/systemd/network/"), change);
      p.check("it offers to empty the node first", change.includes("Empty this node first"), change);
      // Without accepting it, the browser itself says what is missing.
      await p.press("Make this change");
      const missing = await said(() => p.closed(3));
      p.check("it is not made without accepting it", /Go on without emptying it/.test(missing), missing);
      await p.press("Empty this node first…");
      await p.see("Nothing has been touched");
      await p.shot("way-empty.png", "dialog");
      await p.press("Cancel").catch(() => p.press("Close"));
      await p.closed();
      p.check("nothing waits", !(await p.text()).includes(WAITS));
    },
    async make() {
      await choose("One, and the other waits");
      await accept();
      await p.press("Make this change");
      await p.closed(60);
      await p.see(WAITS, 30);
      p.check("it says at which address it is confirmed", (await p.text()).includes(`at the address of the node itself, ${address}`));
      p.check("nothing else can be changed meanwhile", await p.js(`return [...inside(${JSON.stringify(WAY)}).querySelectorAll("button")].every((b) => b.disabled)`));
      await p.shot("way-waits.png");
    },
    async wait() {
      await p.gone(WAITS, 240);
      await p.see("Way to the node: nobody confirmed the change in time, so it was undone", 60);
      await p.see("Use two cards…", 30);
      await p.shot("way-undone.png");
    },
    async keep() {
      await p.press("It works: keep it");
      await p.gone(WAITS, 60);
      const text = await panel(), two = (text.match(/Works|Waits/g) ?? []).length === 2;
      p.check("it says which card works", two ? text.includes("Go back to one card…") : text.includes("Use two cards…"), text);
      await p.shot(`way-${two ? "two" : "one"}.png`, WAY);
    },
    async back() {
      await p.press("Go back to one card…", { in: WAY });
      await p.until("the change is not shown", `return Boolean(button("Put it back"))`, 60);
      await accept();
      await p.shot("way-back.png");
      await p.press("Put it back");
      await p.closed(60);
      await p.see(WAITS, 30);
    },
    async both() {
      await choose("Both at once (LACP)", "way-lacp");
      await accept();
      await p.press("Make this change");
      const why = await said(() => p.closed(100));
      p.check("the dialog says why it is not left so", /switch does not work with|did not reach its cluster again/.test(why), why);
      await p.shot("way-lacp-no.png");
      await cancel();
      await p.see("Use two cards…", 60);
    },
    async lacp() {
      await choose("Both at once (LACP)");
      await accept();
      await p.press("Make this change");
      await p.closed(60);
      await p.see(WAITS, 30);
    },
    async first() {
      await p.press("Go back to one card…", { in: WAY });
      await p.until("the change is not shown", `return Boolean(button("Take it out"))`, 60);
      const text = await dialog();
      p.check("only the second card comes out", text.includes("Only the second card comes out") && text.includes("goes on speaking LACP"), text);
      await accept();
      await p.shot("way-lacp-first.png");
      await p.press("Take it out");
      await p.closed(60);
      await p.see("One card for the way to the node, which stays in its group", 30);
    },
    async alone() {
      const text = await panel();
      p.check("it says that it can stay so, and what to do in the switch before the next step", text.includes("It can stay so for good") && text.includes("take the port of") && /did not answer for/.test(text), text);
      p.check("it does not offer to take the group away yet", !text.includes("Take the group away…"), text);
      await p.shot("way-lacp-alone.png", WAY);
    },
    async second() {
      await p.press("Take the group away…", { in: WAY, seconds: 60 });
      await p.until("the change is not shown", `return Boolean(button("Put it back"))`, 60);
      const text = await dialog();
      p.check("it says what the switch took when the group was made", text.includes("When the group was made, the node did not answer for"), text);
      await accept();
      await p.shot("way-lacp-second.png");
      await p.press("Put it back");
      await p.closed(60);
      await p.see(WAITS, 30);
    },
    async refused() {
      await choose("One, and the other waits");
      const text = await dialog();
      p.check("it is refused, and it says what to do first", text.includes("not a majority") && text.includes("Bring b back first"), text);
      p.check("and it cannot be made", await off("Make this change"));
      await p.shot("way-refused.png");
      await cancel();
    },
  };

  await p.signIn(PASSWORD);
  await p.go("#/setup");
  console.log("READY");
  for await (const what of createInterface({ input: process.stdin })) {
    await steps[what]();
    console.log(`DONE ${what}`);
  }
  p.check("the page has no faults of its own", !p.errors.some((e) => /TypeError|ReferenceError/.test(e)), p.errors.join("; "));
});
process.exit();
