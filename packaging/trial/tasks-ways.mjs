// The windows of the usual tasks, in the ways in which people meet them: on a phone of 375 px, with everything at 200 %, dark, with only the
// keyboard, with a network that takes 300 ms, and with an error in the middle. Over the made-up node of phones-node.mjs, so it needs only
// Node 22 and Chrome, and takes a few minutes:
//
//   SHOTS=folder node packaging/trial/tasks-ways.mjs [way,way] [window,window]
//
// It fails if something leaves the window, a text is hard to read, a button cannot be reached or gives no sign, what was written is lost, or
// nothing says what went wrong.
import { open, say } from "./page.mjs";
import { serve } from "./phones-node.mjs";

const [WAYS, ONLY] = [2, 3].map((i) => process.argv[i]?.split(","));
/** Where each one is, what opens it, and what is written in it before its button works. */
const WINDOWS = {
  machine: ["#/", ["New machine"]],
  settings: ["#/vm/100", ["Edit…|section|Firmware"]],
  port: ["#/vm/109", ["Open a port…"], { "Port in the machine": "8088" }],
  grow: ["#/vm/100", ["Actions for disk 0", "Grow…"], { "New size": "900" }],
  snapshot: ["#/vm/100", ["Take…"], { Name: "before-update" }],
  copy: ["#/vm/101", ["More actions", "Copy…"], { Name: "shop" }],
  schedule: ["#/backups", ["Change…|.rules > div|Automatic"]],
  tests: ["#/backups", ["Change…|.rules > div|Test restores"]],
  restore: ["#/backups", ["Actions for|tr|web", "Restore…"]],
  over: ["#/backups", ["Actions for|tr|web", "Restore over the machine…"]],
  pair: ["#/nodes", ["Pair with a node…"], { "Its line": `south south.example.com:8445 ${"ab12".repeat(16)}` }],
  off: ["#/nodes", ["Actions for node-1", "Switch off the node…"]],
  person: ["#/users", ["New user…"], { Name: "luis", Password: "a-long-one-for-luis" }],
};
let bad = 0, ordered = [], quiet = [];
const fault = (way, name, what) => { bad++; say(`FAULT ${way}, ${name}: ${what}`); };
const DIALOG = `const d = [...document.querySelectorAll("dialog[open]")].at(-1);`;

/** What leaves the window or its box, and what cannot be read against its ground. */
const LOOK = `${DIALOG} const out = [], w = document.documentElement.clientWidth;
  if (document.documentElement.scrollWidth > w + 1) out.push("the page is wider than the window");
  const short = (e) => (nameOf(e) || e.tagName).slice(0, 50), apart = (e) => { for (let p = e.parentElement; p && p !== d; p = p.parentElement) if (/auto|scroll/.test(getComputedStyle(p).overflowX)) return true; };
  const c = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
  const rgba = (s) => { c.clearRect(0, 0, 1, 1); c.fillStyle = s; c.fillRect(0, 0, 1, 1); return [...c.getImageData(0, 0, 1, 1).data]; };
  const ground = (e) => { for (let p = e; p; p = p.parentElement) { const v = rgba(getComputedStyle(p).backgroundColor); if (v[3] > 250) return v; } return [255, 255, 255]; };
  const light = (v) => v.slice(0, 3).map((x) => (x /= 255) <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4).reduce((n, x, i) => n + x * [0.2126, 0.7152, 0.0722][i], 0);
  for (const e of d.querySelectorAll("*")) {
    if (!seen(e) || e.closest(".sr")) continue;
    const r = e.getBoundingClientRect();
    if (r.width > 1 && (r.right > w + 1 || r.left < -1) && !apart(e)) out.push("it leaves the window: " + short(e));
    if (e.matches("button, input:not([type=checkbox], [type=radio]), select") && e.scrollWidth > e.clientWidth + 2 && e.tagName === "BUTTON") out.push("its text is cut: " + short(e));
    if (![...e.childNodes].some((n) => n.nodeType === 3 && n.data.trim()) || e.closest(":disabled, [aria-disabled=true]") || e.tagName === "OPTION") continue;
    const a = light(rgba(getComputedStyle(e).color)), b = light(ground(e)), has = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    if (has < 4.5) out.push("hard to read, " + has.toFixed(1) + ": " + short(e));
  }
  const ok = d.querySelector(".actions :is(.primary, .destructive), .actions .btn.danger, .actions .btn");
  ok?.scrollIntoView({ block: "nearest" }); const r = ok?.getBoundingClientRect();
  if (r && (r.bottom > innerHeight + 1 || r.top < 0)) out.push("its button cannot be reached");
  return [...new Set(out)].slice(0, 6);`;

/** What the page asks for answers late, or what it orders fails. */
const NETWORK = `const f = window.fetch, how = window.trial = { late: 0, fails: false, orders: 0 };
  window.fetch = async (u, o) => {
    const order = o?.method && o.method !== "GET";
    if (how.late) await new Promise((r) => setTimeout(r, how.late));
    if (order && !/check|plan/.test(String(u))) { how.orders++; return how.fails ? new Response(JSON.stringify({ error: "The drive /srv has no room left" }), { status: 507, headers: { "content-type": "application/json" } }) : new Response(null, { status: 204 }); }
    return f(u, o);
  }; return true`;

/** With Tab and Enter only, from where the focus is. */
async function reach(p, name, q) {
  for (let i = 0; i < 160; i++) {
    if (await p.js(`const e = button(${JSON.stringify(name)}, ${JSON.stringify(q ?? null)}), a = document.activeElement; return !!e && (a === e || e.contains(a))`)) return i;
    // In a menu one goes with the arrows.
    // The screen of a machine keeps Tab for the machine, and says below it what leaves it.
    await p.key(await p.js(`const a = document.activeElement; return a?.closest("[role=menu]") ? "ArrowDown" : a?.tagName === "CANVAS" ? "Control+Alt" : "Tab"`));
  }
  throw new Error(`"${name}" is not reached with the keyboard`);
}

async function go(p, name, keyboard = false) {
  const [at, road, fields = {}] = WINDOWS[name];
  await p.js(`document.querySelectorAll("dialog[open]").forEach((d) => d.close()); document.querySelectorAll("#alerts .alert").forEach((e) => e.remove()); location.hash = "#/alerts"`);
  await p.sleep(150);
  await p.js(`location.hash = ${JSON.stringify(at)}`);
  await p.sleep(900);
  for (const step of road) {
    const [what, ...rest] = step.split("|"), q = rest.join("|") || undefined;
    if (keyboard) { await p.until(`there is no "${what}"`, `return !!button(${JSON.stringify(what)}, ${JSON.stringify(q ?? null)})`); await reach(p, what, q); await p.key("Enter"); await p.sleep(250); } else await p.press(what, { in: q });
  }
  await p.until("no window opens", `return !!document.querySelector("dialog[open]")`);
  await p.sleep(500);
  for (const [label, value] of Object.entries(fields)) await p.write(label, value);
}
const main = `${DIALOG} const ok = d?.querySelector(".actions :is(.primary, .destructive), .actions .btn.danger");`;

const each = {
  async phone(p, name) { await go(p, name); for (const x of await p.js(LOOK)) fault("phone", name, x); },
  async dark(p, name) { await go(p, name); for (const x of await p.js(LOOK)) fault("dark", name, x); },
  async keyboard(p, name) {
    await go(p, name, true);
    if (!await p.js(`${DIALOG} return d.contains(document.activeElement)`)) fault("keyboard", name, "the focus is not in the window that opened");
    const label = await p.js(`${main} return ok ? nameOf(ok) : null`);
    if (label) await reach(p, label);
    if (!await p.js(`const s = getComputedStyle(document.activeElement); return s.outlineStyle !== "none" && parseFloat(s.outlineWidth) > 0 || s.boxShadow !== "none"`)) fault("keyboard", name, "it is not seen where the focus is");
    await p.key("Escape");
    await p.sleep(300);
    if (await p.js(`return !!document.querySelector("dialog[open]")`)) fault("keyboard", name, "Escape does not close it");
    else if (await p.js(`return document.activeElement === document.body`)) fault("keyboard", name, "when it is closed, the focus is lost");
  },
  async slow(p, name) {
    await go(p, name);
    await p.js("trial.late = 300; return true");
    const said = await p.js(`${main} if (!ok || ok.disabled) return "off"; const n = trial.orders; ok.click(); ok.click();
      await new Promise((r) => setTimeout(r, 100)); const told = !ok.isConnected || !d.open || ok.disabled || ok.getAttribute("aria-busy") === "true" || !!d.querySelector("[aria-busy=true]");
      await new Promise((r) => setTimeout(r, 1500)); return { told, orders: trial.orders - n }`);
    await p.js("trial.late = 0; return true");
    (said.orders ? ordered : quiet).push(name);
    if (said === "off") return;
    // What lacks something is not ordered, and the field says it.
    if (said.orders && !said.told) fault("slow", name, "100 ms after the press nothing says that it began");
    if (said.orders > 1 && name !== "copy") fault("slow", name, `pressed twice, it was ordered ${said.orders} times`);
  },
  async error(p, name) {
    await go(p, name);
    const wrote = WINDOWS[name][2] ?? {};
    await p.js("trial.fails = true; trial.orders = 0; return true");
    const pressed = await p.js(`${main} if (!ok || ok.disabled) return false; ok.click(); return true`);
    if (!pressed) { quiet.push(name); await p.js("trial.fails = false; return true"); return; }
    await p.sleep(1500);
    const s = await p.js(`${DIALOG} const text = clean(document.body.innerText); return { orders: trial.orders, open: !!d, said: /no room left/.test(text), busy: !!d?.querySelector("[aria-busy=true]"), off: !!d?.querySelector(".actions :is(.primary, .destructive):disabled") }`);
    await p.js("trial.fails = false; return true");
    (s.orders ? ordered : quiet).push(name);
    if (!s.orders) return;
    if (!s.said) fault("error", name, "nothing says what went wrong");
    if (s.open && (s.busy || s.off)) fault("error", name, "it cannot be tried again");
    if (s.open) for (const [label, value] of Object.entries(wrote)) if (label !== "Password" && await p.value(label).catch(() => null) !== value) fault("error", name, `what was written in ${label} is lost`);
    if (!s.open && Object.keys(wrote).length) fault("error", name, "it closed, and what was written is lost");
  },
};
each.large = async (p, name) => { await go(p, name); for (const x of await p.js(LOOK)) fault("large", name, x); };

const port = 8700 + Math.floor(Math.random() * 200), s = await serve(port);
for (const way of WAYS?.[0] ? WAYS : ["phone", "large", "dark", "keyboard", "slow", "error"]) {
  const p = await open({ url: `http://127.0.0.1:${port}/`, size: { phone: [375, 700], large: [640, 450] }[way] ?? [1280, 900], dark: way === "dark" });
  await p.signIn("let me in");
  await p.sleep(1500);
  await p.js(NETWORK);
  for (const name of ONLY?.[0] ? ONLY : Object.keys(WINDOWS)) {
    try { await each[way](p, name); if (!["slow", "error"].includes(way)) await p.shot(`way-${way}-${name}.png`); } catch (e) { fault(way, name, e.message); await p.shot(`way-${way}-${name}-stopped.png`); }
  }
  if (p.errors.some((e) => !/status of (401|404|409|507)/.test(e))) fault(way, "the page", p.errors.filter((e) => !/status of (401|404|409|507)/.test(e))[0]);
  say(`${way}: seen`, ordered.length || quiet.length ? `with an order in ${ordered.join(", ")}; without one in ${quiet.join(", ")}` : "");
  if (quiet.length > ordered.length) fault(way, "all", "too few windows ordered something, so little was tried");
  [ordered, quiet] = [[], []];
  await p.close();
}
s.close();
say(bad ? `${bad} faults` : "no faults");
process.exit(bad ? 1 : 0);
