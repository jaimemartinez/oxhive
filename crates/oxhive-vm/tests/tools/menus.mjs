// Does every action that is off say why? It draws menus with the code of the page, over the little of a browser that they need,
// and reads the scripts for actions that are switched off in another way than with their reason.
// node crates/oxhive-vm/tests/tools/menus.mjs [FOLDER]
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = resolve(process.argv[2] ?? fileURLToPath(new URL("../../ui", import.meta.url)));

class Element {
  constructor(tag) { Object.assign(this, { tag, attributes: {}, children: [], style: {}, on: {} }); }
  setAttribute(k, v) { this.attributes[k] = String(v); }
  addEventListener(k, f) { this.on[k] = f; }
  append(...c) { this.children.push(...c); }
  remove() {}
  focus() {}
  getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 }; }
  get all() { return this.children.flatMap((c) => (c instanceof Element ? [c, ...c.all] : [])); }
  get text() { return this.children.map((c) => (c instanceof Element ? c.text : c)).join(""); }
  querySelector(what) { return this.all.find((e) => e.tag === "button" && (what === "button" || !e.attributes["aria-disabled"])) ?? null; }
}
const body = new Element("body");
Object.assign(globalThis, {
  innerWidth: 1280, innerHeight: 800, addEventListener() {},
  document: { body, createElement: (t) => new Element(t), createElementNS: (_, t) => new Element(t), querySelector: () => null },
  // The browser says it in its log, and here it is the end.
  reportError(e) { throw e; },
});
const { showMenu } = await import(pathToFileURL(join(root, "widgets.js")).href);
const draw = (...items) => { showMenu(0, 0, items); const all = body.children.at(-1).all; return { buttons: all.filter((e) => e.tag === "button"), whys: all.filter((e) => e.className === "why") }; };
const action = (label, more) => ({ label, icon: "edit", run() { pressed.push(label); }, ...more }), pressed = [];

let m = draw(action("Edit"), action("Delete", { why: "It is in use" }), action("Move", { why: "It is in use" }), action("Copy", { why: null }));
assert.deepEqual(m.whys.map((e) => e.text), ["It is in use"], "a reason is written once for the actions that share it");
assert.deepEqual(m.buttons.map((b) => b.attributes["aria-disabled"]), [undefined, "true", "true", undefined]);
for (const b of m.buttons.slice(1, 3)) assert.equal(b.attributes["aria-describedby"], m.whys[0].attributes.id, `${b.text} does not say which reason is its own`);
m.buttons.forEach((b) => b.on.click());
assert.deepEqual(pressed, ["Edit", "Copy"], "only what is on can be used");
assert.throws(() => draw(action("Edit", { enabled: false })), /"Edit" is off and does not say why/);

const bad = readdirSync(root).filter((f) => f.endsWith(".js")).flatMap((f) => readFileSync(join(root, f), "utf8").split("\n")
  .flatMap((line, i) => (/\{ label:.*\benabled\b\s*[:,}]/.test(line) ? [`${f}:${i + 1}: ${line.trim().slice(0, 100)}`] : [])));
assert.deepEqual(bad, [], "an action is switched off with `why`, that says the reason, and not with `enabled`");
console.log("every action that is off says why");
