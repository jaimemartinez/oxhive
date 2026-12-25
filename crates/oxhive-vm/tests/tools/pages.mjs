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
await each(load);
if (!bad.size) await each(async f => {
  if (load(f).status === "unlinked") await load(f).link((name, from) => load(resolve(from.identifier, "..", name)));
});
console.log(`${files.length} scripts, ${bad.size} that the browser would refuse`);
process.exitCode = bad.size ? 1 : 0;
