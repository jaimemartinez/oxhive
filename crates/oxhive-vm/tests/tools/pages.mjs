// Would the browser take the scripts of the page? It joins them all as it does, without running them, so it sees
// a name that comes twice, one that nobody exports or makes, or a file that is missing: any of them leaves the page blank.
// node --expose-internals --experimental-vm-modules crates/oxhive-vm/tests/tools/pages.mjs [FOLDER]
import { readdirSync, readFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { runInNewContext, SourceTextModule } from "node:vm";
import { createRequire } from "node:module";

const { parse } = createRequire(import.meta.url)("internal/deps/acorn/acorn/dist/acorn");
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
// The server puts them in one file (`whole.rs`), and only knows this way of taking from another one.
await each(file => {
  const other = readFileSync(file, "utf8").split(/\r?\n/).find(l => l.startsWith("import ") && !/^import \{.*\} from "\.\/[\w.-]+\.js";$/.test(l));
  if (other) throw new Error(`each import goes in one line, by its names: ${other}`);
});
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
// A name that nobody makes, or that is not brought from where it is, only breaks when somebody gets there: an action
// lost in a join, for example. It is looked for by blocks, with the parser that node carries.
const language = new Set(runInNewContext("Object.getOwnPropertyNames(globalThis)"));
const browser = new Set("AbortSignal addEventListener atob AudioContext Blob btoa cancelAnimationFrame clearInterval clearTimeout createImageBitmap crypto CSS CustomEvent DecompressionStream devicePixelRatio dispatchEvent document Element Event fetch File FormData getComputedStyle getSelection history HTMLCanvasElement ImageData innerHeight innerWidth IntersectionObserver localStorage location matchMedia navigator OffscreenCanvas onmessage performance postMessage print removeEventListener reportError requestAnimationFrame ResizeObserver scrollTo scrollY self setInterval setTimeout structuredClone TextDecoder TextEncoder URL URLSearchParams visualViewport WebSocket window Worker WorkerGlobalScope XMLHttpRequest XMLSerializer".split(" "));
const below = n => Object.entries(n).filter(([k]) => k !== "type").flatMap(([, v]) => v).filter(v => typeof v?.type === "string");
const names = p => {
  if (!p) return [];
  if (p.type === "Identifier") return [p.name];
  if (p.type === "MemberExpression") return [];
  if (p.type === "ObjectPattern") return p.properties.flatMap(q => names(q.value ?? q.argument));
  if (p.type === "ArrayPattern") return p.elements.flatMap(names);
  return names(p.left ?? p.argument);
};
const isFunction = n => /^(Arrow)?Function/.test(n.type);
const vars = n => (isFunction(n) ? [] : [...(n.type === "VariableDeclaration" && n.kind === "var" ? n.declarations.flatMap(d => names(d.id)) : []), ...below(n).flatMap(vars)]);
const lost = (text, file) => {
  const wrong = new Set(), all = new Map();
  const put = (scope, list, fixed = false) => list.forEach(n => scope.own.set(n, fixed));
  const own = (scope, body) => {
    for (let n of body) {
      n = n.declaration ?? n;
      if (n.type === "VariableDeclaration") put(scope, n.declarations.flatMap(d => names(d.id)), n.kind === "const");
      else if (/^(Function|Class)Declaration$/.test(n.type)) put(scope, names(n.id));
      else if (n.type === "ImportDeclaration") {
        put(scope, n.specifiers.map(i => i.local.name), true);
        for (const i of n.specifiers) if (i.type === "ImportNamespaceSpecifier") all.set(i.local.name, n.source.value);
      }
    }
  };
  const find = (scope, name) => { for (; scope; scope = scope.up) if (scope.own.has(name)) return scope; };
  const has = (from, name) => { if (!(name in load(resolve(file, "..", from)).namespace)) wrong.add(`${name} of ${from}, which does not give it`); };
  const change = (p, scope) => names(p).forEach(n => { if (find(scope, n)?.own.get(n)) wrong.add(`${n}, which cannot be changed`); });
  const brought = n => { n = n?.type === "AwaitExpression" ? n.argument : n; return n?.type === "ImportExpression" && n.source.type === "Literal" ? n.source.value : null; };
  const taken = (from, p) => { if (from && p?.type === "ObjectPattern") p.properties.forEach(q => { if (q.key && !q.computed) has(from, q.key.name ?? q.key.value); }); };
  const each = (list, scope) => list.forEach(n => n && visit(n, scope));
  const visit = (n, up) => {
    const scope = { own: new Map(), up };
    if (isFunction(n)) {
      if (n.type === "FunctionExpression") put(scope, names(n.id));
      if (n.type !== "ArrowFunctionExpression") put(scope, ["arguments"]);
      put(scope, [...n.params.flatMap(names), ...vars(n.body)]);
      return each([...n.params, n.body], scope);
    }
    switch (n.type) {
      case "Identifier": if (!find(up, n.name) && !language.has(n.name) && !browser.has(n.name)) wrong.add(`${n.name}, which nobody makes`); return;
      case "Program": put(scope, vars(n)); own(scope, n.body); return each(n.body, scope);
      case "BlockStatement": case "StaticBlock": own(scope, n.body); return each(n.body, scope);
      case "SwitchStatement": visit(n.discriminant, up); own(scope, n.cases.flatMap(c => c.consequent)); return each(n.cases, scope);
      case "ForStatement": case "ForInStatement": case "ForOfStatement":
        own(scope, [n.init ?? n.left].filter(Boolean));
        if (n.left && n.left.type !== "VariableDeclaration") change(n.left, up);
        return each(below(n), scope);
      case "CatchClause": put(scope, names(n.param)); return each([n.param, n.body], scope);
      case "ClassExpression": case "ClassDeclaration": put(scope, names(n.id)); return each([n.superClass, n.body], scope);
      case "ImportDeclaration": case "ExportAllDeclaration": case "MetaProperty": case "BreakStatement": case "ContinueStatement": return;
      case "ExportNamedDeclaration": return n.source ? undefined : each(n.declaration ? [n.declaration] : n.specifiers.map(x => x.local), up);
      case "LabeledStatement": return visit(n.body, up);
      case "Property": case "MethodDefinition": case "PropertyDefinition": return each([n.computed && n.key, n.value], up);
      case "MemberExpression": {
        const from = n.object.type === "Identifier" && find(up, n.object.name)?.up === null && all.get(n.object.name);
        if (from && !n.computed) has(from, n.property.name);
        return each([n.object, n.computed && n.property], up);
      }
      case "UnaryExpression": return n.operator === "typeof" && n.argument.type === "Identifier" ? undefined : visit(n.argument, up);
      case "AssignmentExpression": change(n.left, up); break;
      case "UpdateExpression": change(n.argument, up); break;
      case "VariableDeclarator": taken(brought(n.init), n.id); break;
      case "CallExpression": if (n.callee.type === "MemberExpression" && n.callee.property.name === "then") taken(brought(n.callee.object), n.arguments[0]?.params?.[0]); break;
    }
    each(below(n), up);
  };
  visit(parse(text, { ecmaVersion: "latest", sourceType: "module" }), null);
  return [...wrong];
};
if (!bad.size) await each(file => {
  const found = lost(readFileSync(file, "utf8"), file);
  if (found.length) throw new Error(`uses ${found.join("; ")}`);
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
