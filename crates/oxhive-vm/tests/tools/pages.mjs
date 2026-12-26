// Would the browser take the scripts of the page? It joins them all as it does, without running them, so it sees
// a name that comes twice, one that nobody exports or a file that is missing: any of them leaves the page blank.
// node --experimental-vm-modules crates/oxhive-vm/tests/tools/pages.mjs [FOLDER]
import { readdirSync, readFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { SourceTextModule } from "node:vm";

const root = resolve(process.argv[2] ?? fileURLToPath(new URL("../../ui", import.meta.url)));
const all = new Map();
const load = file => {
  if (!all.has(file)) all.set(file, new SourceTextModule(readFileSync(file, "utf8"), { identifier: file }));
  return all.get(file);
};
const files = readdirSync(root, { recursive: true }).map(f => join(root, f)).filter(f => f.endsWith(".js"));
if (!files.length) throw new Error(`no scripts in ${root}`);
const bad = new Set();
const each = async step => {
  for (const f of files.filter(f => !bad.has(f))) {
    try {
      await step(f);
    } catch (e) {
      bad.add(f);
      console.error(`${relative(root, f)}: ${e.stack.split("\n").slice(0, 5).join("\n")}`);
    }
  }
};
// Inside a function the same name again is allowed, and the one that was brought is then another thing for all of
// it: the page opens, and breaks when it is used.
await each(file => {
  const text = readFileSync(file, "utf8"), brought = [...text.matchAll(/^import \{([^}]*)\}/gm)].flatMap(m => m[1].split(",").map(n => n.trim().split(" as ").pop()));
  const given = [...text.matchAll(/(?:^|[;{(])\s*(?:const|let|function)\s+(?:([\w$]+)|[{[]([^=]*)[}\]]\s*=)/gm)].flatMap(m => m[1] ?? m[2].split(",").map(n => n.split(":").pop().trim()));
  const twice = brought.filter(n => n && given.includes(n));
  if (twice.length) throw new Error(`has another ${twice.join(", ")} of its own besides the one that it brings`);
});
// The other way round: one that another file gives, called here without bringing it. The page opens, and breaks when it gets there.
const offered = new Set(files.flatMap(f => [...readFileSync(f, "utf8").matchAll(/^export (?:async )?(?:function\*?|const|let|class) ([\w$]+)/gm)].map(m => m[1])));
await each(file => {
  const text = readFileSync(file, "utf8").replace(/^\s*(?:\/\/|\/?\*).*$/gm, "");
  // Not a call: a method, one of something else, what is inside of quotes, and the start of a method.
  const called = new Set([...text.matchAll(/(?<![\w$.`'"]|function |get )([\w$]+)\((?![^()]*\) \{)/g)].map(m => m[1]));
  const known = n => new RegExp(`(?:function\\*?|const|let|class)\\s+${n}\\b|import[^;]*\\b${n}\\b|[({,[]\\s*${n}\\s*[,)}\\]=]`).test(text);
  const lost = [...called].filter(n => offered.has(n) && !known(n));
  if (lost.length) throw new Error(`calls ${lost.join(", ")} without bringing it`);
});
// What `h` leaves out, the browser writes: with `a && b` in one of its own methods, a null is read in the page as "null".
await each(file => {
  const text = readFileSync(file, "utf8");
  for (const m of text.matchAll(/([\w$]+)\.(?:replaceChildren|append|prepend|after|before|replaceWith)\(/g)) {
    // One letter for each part of the call that is not inside of another thing: strings, and what is between brackets, do not count.
    let i = m.index + m[0].length, depth = 1, own = "";
    const inside = [];
    for (; i < text.length && depth; i++) {
      const c = text[i];
      if (c === '"' || c === "'") { while (text[++i] !== c) if (text[i] === "\\") i++; continue; }
      if (c === "`" || (c === "}" && inside.at(-1) === depth)) {
        if (c === "}") { inside.pop(); depth--; }
        for (i++; text[i] !== "`" && !(text[i] === "$" && text[i + 1] === "{"); i++) if (text[i] === "\\") i++;
        if (text[i] === "$") { i++; depth++; inside.push(depth); }
        continue;
      }
      if ("([{".includes(c)) depth++;
      else if (")]}".includes(c)) depth--;
      else if (depth === 1) own += c;
    }
    const lost = own.split(",").find(x => /&&/.test(x) && !/\?|\|\|/.test(x));
    // Some take the text away afterwards.
    if (lost && !text.slice(i, i + 200).includes(`${m[1]}.childNodes`)) throw new Error(`line ${text.slice(0, m.index).split("\n").length} may write null or false in the page:${lost}`);
  }
});
await each(load);
if (!bad.size) await each(async f => {
  if (load(f).status === "unlinked") await load(f).link((name, from) => load(resolve(from.identifier, "..", name)));
});
// What the page says without the server is tried here, with a browser of which nobody sees anything.
if (!process.argv[2] && !bad.size) {
  const said = (what, got, want) => { if (got !== want) { console.error(`${what}: "${got}" and not "${want}"`); process.exitCode = 1; } };
  const anything = new Proxy(function () {}, { get: (_, k) => (k === Symbol.toPrimitive ? () => "" : k === Symbol.iterator ? [][k].bind([]) : anything), set: () => true, apply: () => anything, construct: () => anything });
  for (const name of ["document", "window", "matchMedia", "addEventListener", "localStorage", "location"]) Object.defineProperty(globalThis, name, { value: anything, configurable: true });
  const page = load(join(root, "images.js"));
  await page.evaluate();
  const { usedBy } = page.namespace;
  const vms = [["shop", "a.iso"], ["web", null, "a.iso"], ["mail", "a.iso", "b.iso"], ["old", "b.iso", null], ["none", null]].map(([name, iso, next]) => ({ settings: { name, iso }, next: next === undefined ? null : { name, iso: next } }));
  said("who has a.iso", usedBy("a.iso", vms), "shop, web from its next start, mail");
  said("who has b.iso", usedBy("b.iso", vms), "mail from its next start, old");
  said("who has c.iso", usedBy("c.iso", vms), "");
}
console.log(`${files.length} scripts, ${bad.size} with something wrong`);
process.exitCode ||= bad.size ? 1 : 0;
