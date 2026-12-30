// What the page does after asking for something: it waits for the task if there is one, and what is done at once is done.
// The real lib.js against a server that answers what it is told to.
// node --experimental-vm-modules crates/oxhive-vm/tests/tools/run.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { SourceTextModule, createContext } from "node:vm";

let answers = [], asked = [];
const world = createContext({
  URL, setTimeout: (f) => setTimeout(f, 0), location: { origin: "https://node" }, document: { addEventListener() {}, querySelector: () => null }, addEventListener() {},
  fetch: async (path, { method }) => {
    asked.push(`${method} ${path}`);
    const [status, body] = answers.shift() ?? assert.fail(`nobody expected ${path}`);
    return new Response(body === undefined ? null : JSON.stringify(body), { status, headers: body === undefined ? {} : { "content-type": "application/json" } });
  },
});
const page = new SourceTextModule(readFileSync(new URL("../../ui/lib.js", import.meta.url), "utf8"), { context: world });
await page.link((from) => assert.fail(`lib.js needs ${from}`));
await page.evaluate();
const { run } = page.namespace;

let done = 0;
async function check(name, say, path, wants, wrong) {
  answers = say; asked = [];
  try {
    let error = null;
    await run(path, { method: "POST" }).catch((e) => { error = e.message; });
    assert.equal(error, wrong ?? null);
    assert.deepEqual(asked, wants);
    done++;
  } catch (e) { console.error(`${name}: ${e.stack}`); process.exitCode = 1; }
}

await check("done at once", [[204]], "/vms/100/looks/accept", ["POST /api/vms/100/looks/accept"]);
await check("done at once, with an answer", [[200, { name: "x" }]], "/a", ["POST /api/a"]);
await check("a task that ends", [[202, { task: 7 }], [200, { state: "running" }], [200, { state: "ok" }]], "/a", ["POST /api/a", "GET /api/tasks/7", "GET /api/tasks/7"]);
await check("a task of another node", [[202, { task: 0 }], [200, { state: "ok" }]], "/at/n2/a", ["POST /api/at/n2/a", "GET /api/at/n2/tasks/0"]);
await check("a task that fails", [[202, { task: 7 }], [200, { state: "error", message: "no room" }]], "/a", ["POST /api/a", "GET /api/tasks/7"], "no room");
await check("refused", [[409, { error: "not now" }]], "/a", ["POST /api/a"], "not now");
console.log(`${done} of 6`);
