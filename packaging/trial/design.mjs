// What a person asks in Capacity, for design.py:
//   PAGE=http://… PASSWORD=… node design.mjs FIELDS WORDS
// FIELDS is an object with what is chosen or written in each field of "What if".
import { trial } from "./page.mjs";
const [fields, words] = process.argv.slice(2);
const chosen = Object.entries(JSON.parse(fields));

await trial(`what-if ${words}`, { url: process.env.PAGE }, async (p) => {
  await p.signIn(process.env.PASSWORD);
  await p.go("/#/advice");
  await p.press("What if");
  await p.see("Answer", 60);
  for (const [name, value] of chosen) {
    await p.write(name, value);
  }
  await p.press("Answer");
  try { await p.see(words, 30); } finally { console.log(`READ ${JSON.stringify((await p.text(".outcome")) ?? "")}`); }
  await p.shot(`what-if-${words.replace(/\W+/g, "-").slice(0, 40).toLowerCase()}.png`);
});
