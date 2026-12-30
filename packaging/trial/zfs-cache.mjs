// The memory of a machine that runs, changed in its settings as a person does. It is a part of zfs-cache.py, which says
// in its input when each one is done, because the browser has to be open before the cache takes the memory.
//
//   PASSWORD=… node packaging/trial/zfs-cache.mjs NUMBER
import { createInterface } from "node:readline";
import { trial } from "./page.mjs";

const id = process.argv[2], asked = createInterface({ input: process.stdin })[Symbol.asyncIterator]();
const next = async (what) => { const { value } = await asked.next(); if (value !== what) throw new Error(`It was not told to go on with ${what}`); };

/** What the dialog says under one of its titles, before anything is saved. */
const under = (title) => `const d = [...document.querySelectorAll("dialog[open]")].at(-1), h = [...(d?.querySelectorAll(".next h3") ?? [])].find((e) => clean(e.innerText) === ${JSON.stringify(title)});
  return h && [...h.parentElement.querySelectorAll("li")].map((e) => ({ all: clean(e.innerText), why: clean(e.querySelector("small")?.innerText) }))`;

await trial("the memory of a machine that runs", { url: process.env.PAGE ?? "http://127.0.0.1:8080" }, async (p) => {
  await p.signIn(process.env.PASSWORD);
  await p.go(`#/vm/${id}`);
  const ask = async (gib, title, other) => {
    await p.press("Edit", { in: "header|Hardware", seconds: 30 });
    await p.fill("input[name=memory]", gib);
    const said = await p.until(`the dialog does not say ${gib} GiB under "${title}"`, async () => (await p.js(under(title)))?.find((c) => c.all.includes(`${gib} GiB of memory`)), 30);
    p.check(`${gib} GiB are only under "${title}"`, !(await p.js(under(other)))?.length);
    console.log(`   it says: ${said.all}`);
    await p.shot(`memory-${gib}.png`);
    await p.press("Save");
    await p.closed(90);
    return said;
  };
  console.log("READY");
  await next("now");
  await ask("4.5", "Now", "From its next start");
  await p.see("4.5 GiB", 30);
  console.log("DONE now");
  await next("later");
  const said = await ask("14", "From its next start", "Now");
  p.check("and it says why", said.why.length > 10, said.all);
  await p.see("14 GiB of memory", 30);
  console.log("DONE later");
});
process.exit();
