// Opens every menu of every page as an administrator, and says which actions could never be used. In a menu the reason of an action is
// what switches it off, so one that always has a reason is switched off for everybody, and nobody sees an error.
//
//   URL=http://127.0.0.1:PORT PASSWORD=… SHOTS=FOLDER node menus.mjs walk     // as many times as the trial has moments: all is added
//   SHOTS=FOLDER node menus.mjs judge                                          // ends with 1 if an action was seen and was always off
//
// It presses no action. What the trial does not make (a template, a container) has no menu, and is not judged: it says what it saw.
import { appendFileSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { open, say, sleep } from "./page.mjs";

const { URL: url, PASSWORD, SHOTS = "." } = process.env, FILE = resolve(SHOTS, "menus.jsonl");

// Off for a good reason in any trial: the action, and the reason, that has to be exactly that one.
const FAIR = [
  [/^Roles \| Delete/, /^The built-in roles cannot be deleted$/],
  [/^Roles \| Edit/, /^The built-in roles cannot be changed: copy it instead$/],
  [/^Storage locations \| Remove/, /^(The data folder is always there|Leave it from the list of its nodes, below)$/],
];

/** The menus that are seen now: where each one is, and its actions with why they are off. */
const MENUS = `
  const all = [];
  for (const b of [...document.querySelectorAll("[aria-haspopup=menu]")].filter(seen)) {
    if (!b.isConnected) continue;
    const where = b.closest("table")?.getAttribute("aria-label") ?? (clean(b.closest("section")?.querySelector("h2, h3")?.innerText) || "The top of the page"), of = nameOf(b);
    b.click();
    const menu = [...document.querySelectorAll("[role=menu]")].filter(seen).at(-1);
    if (!menu) { all.push({ where, of, items: null }); continue; }
    let why = "";
    const items = [...menu.children].flatMap((e) => {
      if (e.classList.contains("why")) { why = clean(e.innerText); return []; }
      if (e.tagName !== "BUTTON") return [];
      const off = e.getAttribute("aria-disabled") === "true", said = e.getAttribute("aria-describedby");
      return [{ label: clean(e.innerText), off, why: off ? clean((said && document.getElementById(said)?.innerText) || "") || why : "" }];
    });
    all.push({ where, of, items });
    menu.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  }
  return { all, links: [...document.querySelectorAll('a[href^="#/"]')].filter(seen).map((a) => a.getAttribute("href")) };`;

async function walk() {
  const p = await open({ url });
  try {
    if (PASSWORD) await p.signIn(PASSWORD);
    const left = ["#/"], known = new Set(left), alike = new Map();
    let menus = 0, pages = 0;
    while (left.length) {
      const at = left.shift();
      await p.go(`/${at}`);
      // Each page asks for what it shows.
      await sleep(2500);
      const { all, links } = await p.js(MENUS);
      pages++;
      for (const m of all) {
        if (!m.items) { say("FAILED", `${at}: the menu "${m.of}" does not open`); process.exitCode = 1; continue; }
        menus++;
        appendFileSync(FILE, `${JSON.stringify({ at, ...m })}\n`);
      }
      for (const l of links) {
        // Of the pages that differ only in a number or a name, some are enough. The screen of a machine is another thing.
        const kind = l.replace(/\d+/g, "N");
        if (known.has(l) || l.includes("/screen/") || (alike.get(kind) ?? 0) >= 4) continue;
        known.add(l);
        alike.set(kind, (alike.get(kind) ?? 0) + 1);
        left.push(l);
      }
    }
    say(`${menus} menus opened in ${pages} pages`);
    if (!menus) { say("FAILED", "no menu was seen: nothing was looked at"); process.exitCode = 1; }
  } finally { await p.close(); }
}

function judge() {
  const seen = new Map();
  for (const line of readFileSync(FILE, "utf8").split("\n").filter(Boolean)) {
    const m = JSON.parse(line);
    for (const i of m.items) {
      const key = `${m.where} | ${i.label}`, x = seen.get(key) ?? { on: 0, off: 0, whys: new Set() };
      if (i.off) { x.off++; x.whys.add(i.why); } else x.on++;
      seen.set(key, x);
    }
  }
  const never = [...seen].filter(([, x]) => !x.on), fair = ([key, x]) => FAIR.some(([k, w]) => k.test(key) && [...x.whys].every((y) => w.test(y)));
  for (const [key] of [...seen].sort()) say("seen  ", key);
  for (const [key, x] of never.filter(fair)) say("off   ", `${key}: ${[...x.whys].join("; ")}`);
  const wrong = never.filter((x) => !fair(x));
  for (const [key, x] of wrong) say("FAILED", `an administrator could never use it, in ${x.off} menus: ${key}: ${[...x.whys].join("; ") || "and it does not say why"}`);
  say(`${seen.size} actions seen, ${wrong.length} that could never be used`);
  if (wrong.length || !seen.size) process.exitCode = 1;
}

if (process.argv[2] === "walk") await walk(); else if (process.argv[2] === "judge") judge(); else throw new Error("walk or judge");
