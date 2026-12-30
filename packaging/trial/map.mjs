// The map of the networks in a real browser, with made-up nodes of three sizes: one with 5 machines, 8 with 300 and 32 with 2,000. It looks at
// whether the summary fits, whether a fault put in at random is found in two presses, how long it takes, what the keyboard and the mouse
// do, and leaves the pictures in SHOTS. With real networks it is the part `map` of networks.py.
// node packaging/trial/map.mjs            ONLY="map large" does only that one
// node packaging/trial/map.mjs serve middle 8240      to look at it by hand
import { existsSync, readFileSync } from "node:fs";
import http from "node:http";
import { extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { SIZES, apply, nets, page as answerOf, sample } from "../../crates/oxhive-vm/tests/tools/map-sample.mjs";
import { drawing } from "./draw.mjs";
import { sleep, trial } from "./page.mjs";

const repo = resolve(fileURLToPath(new URL("../../crates/oxhive-vm", import.meta.url)));
const steady = readFileSync(join(repo, "tests/tools/steady.mjs"), "utf8"), from = steady.indexOf("const NOW"), to = steady.indexOf("/** What the page asks for.");
const { at, ANSWERS, ME, machine } = new Function(`${steady.slice(from, to)}; return { at, ANSWERS, ME, machine };`)();
const types = { ".js": "text/javascript", ".css": "text/css", ".html": "text/html" };

/** A node with the others behind it. `asked` counts what was asked and how much was sent. */
function serve(data, port) {
  const asked = { count: 0, bytes: 0, changes: [], paths: [] };
  const vms = (n) => n.machines.filter((m) => m.kind === "machine").map((m) => ({ ...at(machine(m.id, m.name), 0), status: m.status, macs: m.cards.map((c) => c.mac),
    settings: { ...at(machine(m.id, m.name), 0).settings, tags: m.tags, networks: m.cards.map((c, slot) => (c.on === "nat" ? { mode: "user", forwards: [], slot } : { mode: "named", network: c.on.slice(4), slot, addresses: slot ? [] : c.ips, any_address: false, dhcp_server: false })) } }));
  const boxes = (n) => ({ state: "ok", data: n.machines.filter((m) => m.kind === "container").map((m) => ({ ...at(ANSWERS["/containers"].data[0], 0), id: m.id, state: m.status, settings: { ...at(ANSWERS["/containers"].data[0], 0).settings, name: m.name, networks: m.cards.map((c) => (c.on === "nat" ? { mode: "nat", ports: [] } : { mode: "named", network: c.on.slice(4), mac: c.mac, address: c.ips[0] })) } })) });
  const node = (n) => ({ ...at(ANSWERS["/node"], 0), hostname: n.name });
  const [own, ...others] = data.nodes, mark = (i) => String(i + 1).padStart(64, "0");
  const fleet = { nodes: others.map((n, i) => ({ fingerprint: mark(i), name: n.name, managed: true, state: "ok", role: "administrator", age: 1, node: node(n), vms: vms(n), tasks: [], storage: [], alerts: null, modules: null, backups: null, nodes: null })) };
  const states = new Map(data.nodes.map((n) => [n, nets(n, data.nodes)])), last = new Map();
  const server = http.createServer(async (q, r) => {
    const url = new URL(q.url, "http://x"), path = decodeURIComponent(url.pathname);
    if (!path.startsWith("/api/")) {
      const f = join(repo, "ui", path === "/" ? "index.html" : path);
      if (!existsSync(f)) return r.writeHead(404).end();
      r.writeHead(200, { "content-type": types[extname(f)] ?? "application/octet-stream", "content-security-policy": "default-src 'self'; img-src 'self' blob: data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'" });
      return r.end(readFileSync(f));
    }
    const far = /^\/api\/at\/(\d+)(\/.*)$/.exec(path), n = far ? others[Number(far[1]) - 1] : own, what = far ? far[2] : path.slice(4);
    const say = (status, body) => { const t = JSON.stringify(body); if (what.startsWith("/networks/map")) { asked.count++; asked.bytes += t.length; asked.paths.push(q.url); } r.writeHead(status, { "content-type": "application/json" }); r.end(t); };
    if (q.method !== "GET") {
      let text = "";
      for await (const d of q) text += d;
      asked.changes.push([q.method, what, text]);
      if (what.endsWith("/changes/check")) return say(200, { changes: [{ text: "Its card 1 goes to another network", now: true }], cut_off: null });
      if (what === "/networks/follow") return say(200, { state: "stops", summary: "The filter stops it", ways: [{ network: own.map.networks[0].name, state: "stops", own: true, steps: [{ what: "card", state: "passes", detail: "Its card is connected" }, { what: "leaving", state: "passes", detail: "What leaves it is not limited" }, { what: "arriving", state: "stops", detail: "No rule lets it in" }] }] });
      const steps = (d) => [...(d.networks ? [{ text: "Change the networks of this node" }] : []), ...(d.guests ?? []).map((g) => ({ text: `Change the cards of ${n.machines.find((m) => m.id === g.id)?.name}`, id: g.id }))];
      if (what === "/networks/drawing/check") { const d = JSON.parse(text); return say(200, { steps: steps(d), networks: d.networks ? { steps: ["Create the switch oxb-x"], warnings: ["The machines on it lose their connections for a moment"], risks: [], confirm: true } : null, guests: [], problems: asked.refuse ? [asked.refuse] : [] }); }
      if (what === "/networks/drawing") { const d = JSON.parse(text); last.set(n, { until: Date.now() + (asked.slow ?? 0), by: "x", ended: true, confirm: null, steps: asked.half ? [...apply(n, states.get(n), { networks: d.networks }), ...steps(d).slice(1).map((s, i) => ({ ...s, state: i ? "waits" : "failed", note: i ? undefined : asked.half }))] : asked.breaks ? steps(d).map((s, i) => ({ ...s, state: i ? "waits" : "failed", note: i ? undefined : asked.breaks })) : apply(n, states.get(n), d) }); return say(202, { task: 1 }); }
      return say(409, { error: "These nodes are made up: nothing is changed" });
    }
    if (what === "/networks/map") return say(200, n.map);
    if (what === "/networks/map/machines") return say(200, answerOf(n, url.searchParams));
    if (what === "/networks/talks") { const two = n.machines.slice(0, 4); return say(200, { full: false, more: 0, talks: two.slice(1).map((m, i) => ({ network: "lan", from: { vm: `vm-${two[0].id}`, ip: "10.0.0.2" }, to: { vm: `vm-${m.id}`, ip: "10.0.0.3" }, service: "tcp/5432", sent: 3e6 * (i + 1), received: 1e5 })) }); }
    const vm = /^\/vms\/(\d+)$/.exec(what);
    const one = what === "/me" ? ME : what === "/fleet" ? fleet : what === "/node" ? node(n) : what === "/vms" ? vms(n) : what === "/containers" ? boxes(n) : what === "/networks" ? states.get(n).networks : what === "/networks/shared" ? states.get(n).shared : what === "/networks/drawing" ? (Date.now() < (last.get(n)?.until ?? 0) ? { ...last.get(n), ended: false } : last.get(n) ?? null) : what === "/tasks" ? [] : what === "/history" ? { interval: 5, node: { cpu: [], memory: [] }, vms: {}, containers: {} } : vm ? vms(n).find((v) => v.id === Number(vm[1])) : ANSWERS[what] ?? ANSWERS[what.replace(/^\/vms\/\d+\//, "/vms/*/")];
    if (one === undefined) return say(404, { error: "Nobody answers this" });
    say(200, at(one, 0));
  });
  return new Promise((ok) => server.listen(port, "127.0.0.1", () => ok({ own, other: (fn, n = own) => { const d = states.get(n).networks.data; fn(d.intent, () => { d.revision = String(Number(d.revision) + 1); apply(n, states.get(n), { networks: { intent: d.intent } }); }); }, url: `http://127.0.0.1:${server.address().port}/`, asked, stop: () => server.closeAllConnections?.() ?? server.close(), end: () => { server.close(); server.closeAllConnections?.(); } })));
}

const READY = `const m = document.querySelector("svg.map"), l = document.querySelector(".map-list"); return (m && !m.hasAttribute("hidden") && m.querySelectorAll(".piece").length > 0) || (l && !l.hidden && l.querySelectorAll("li").length > 0)`;
/** What a person would see that is wrong: something over another, a text that goes out of its box, a page wider than its window. */
const LOOK = `const out = [], r = (e) => e.getBoundingClientRect(), svg = document.querySelector("svg.map"), drawn = svg && !svg.hasAttribute("hidden");
  if (document.documentElement.scrollWidth > innerWidth + 1 || document.querySelector("main").scrollWidth > document.querySelector("main").clientWidth + 1) out.push("the page is wider than its window");
  if (drawn) { const all = [...svg.querySelectorAll(".piece > rect")].map((e) => [e, r(e)]);
    for (const [e, a] of all) for (const [f, b] of all) if (e !== f && a.left < b.right - 1 && b.left < a.right - 1 && a.top < b.bottom - 1 && b.top < a.bottom - 1) out.push("over another: " + e.parentNode.getAttribute("aria-label"));
    for (const g of svg.querySelectorAll(".at")) { const box = r(g.querySelector(".piece > rect")); for (const t of g.querySelectorAll("text")) { const b = r(t); if (b.left < box.left - 1 || b.right > box.right + 1 || b.bottom > box.bottom + 2) out.push("out of its box: " + t.textContent); } }
    for (const g of svg.querySelectorAll(".at")) { const [a, w] = [g.querySelector(".title"), g.querySelector(".word")]; if (a && w && r(a).right > r(w).left) out.push("one text over another: " + a.textContent); } }
  for (const e of document.querySelectorAll("main a, main button, main select, main input")) { const b = r(e); if (matchMedia("(pointer: coarse)").matches && b.width && e.type !== "checkbox" && b.height < 43.5) out.push("small for a finger: " + (e.getAttribute("aria-label") ?? e.textContent).slice(0, 40) + " " + Math.round(b.height)); }
  return [...new Set(out)].slice(0, 12)`;
const FAULTS = { small: { node: "home", what: "card", name: "eno3" }, middle: { node: "node-2", what: "machine", id: 213 }, large: { node: "node-19", what: "card", name: "eno3" } };

if (process.argv[2] === "serve") {
  // Or nodes, networks and machines: 2x4x6.
  const size = process.argv[3] ?? "middle", [nodes, networks, machines] = size.split("x").map(Number), s = await serve(sample({ ...(SIZES[size] ?? { nodes, networks, machines }), fault: FAULTS[size] }), Number(process.argv[4] ?? 8240));
  console.log(s.url);
} else {
  for (const size of Object.keys(SIZES)) {
    const s = await serve(sample({ ...SIZES[size], fault: FAULTS[size] }), 0), url = `${s.url}#/networks/map`;
    const shoot = async (p, name) => { await sleep(300); await p.shot(`map-${size}-${name}.png`); const wrong = await p.js(LOOK); p.check(`${name}: nothing is badly drawn`, !wrong.length, wrong.join("\n")); };
    await trial(`map ${size}`, { url }, async (p) => {
      await p.until("the map does not come", READY, 30);
      await p.sleep(1200);
      p.check("the answers of the summary bring no machines", s.asked.paths.every((x) => !x.includes("/machines")) || size === "small", s.asked.paths.filter((x) => x.includes("/machines")).join());
      const first = { ...s.asked };
      console.log(`${size}: ${first.count} answers, ${(first.bytes / 1024).toFixed(0)} KiB before they are made smaller`);
      await shoot(p, "light");
      const all = await p.js(`const m = document.querySelector("svg.map").getBoundingClientRect(); return [Math.round(m.bottom), innerHeight, document.querySelectorAll("svg.map .piece").length]`);
      console.log(`${size}: ${all[2]} pieces, and the drawing ends at ${all[0]} of ${all[1]}`);
      p.check("the summary fits in the window", all[0] <= all[1], all.join());
      // From what is seen to what fails.
      const text = await p.js(`return [...document.querySelectorAll("svg.map .fault text")].map((e) => e.textContent).join(" ")`);
      p.check("the fault is in sight without opening anything", /no link|not connected/.test(text), text);
      await p.js(`const f = document.querySelector("svg.map a.fault") ?? document.querySelector("svg.map .at.bad a.piece"); f.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));`);
      await p.until("the path of the fault does not come", `return location.hash.length > 16 && document.querySelector(".about:not([hidden]) .faults") !== null`);
      p.check("one press leads to it, and it says what depends on it", /If it fails|What it means|What it depends on/.test(await p.text(".about")), await p.text(".about"));
      await shoot(p, "fault");
      // How long, as the page itself takes it: the drawing from the answers to the picture, and what each move costs.
      const cost = await p.js(`location.hash = "#/networks/map"; await new Promise((r) => setTimeout(r, 900)); const out = [];
        for (let i = 0; i < 6; i++) { const box = document.querySelector("svg.map"); box.replaceChildren(); const t = performance.now(); document.querySelector("[name=faulty]").checked = i % 2 === 0; document.querySelector("[name=faulty]").dispatchEvent(new Event("change")); for (let k = 0; k < 200 && !box.childNodes.length; k++) await Promise.resolve(); box.getBoundingClientRect(); out.push(performance.now() - t); await new Promise((r) => setTimeout(r, 60)); }
        const moves = [], pieces = [...document.querySelectorAll("svg.map .piece")]; for (const e of pieces.concat(pieces)) { const t = performance.now(); e.dispatchEvent(new PointerEvent("pointerover", { bubbles: true })); document.querySelector("svg.map").getBoundingClientRect(); moves.push(performance.now() - t); }
        return [Math.max(...out), out.reduce((a, b) => a + b) / out.length, Math.max(...moves)]`);
      console.log(`${size}: ${cost[1].toFixed(1)} ms to draw (${cost[0].toFixed(1)} the slowest), ${cost[2].toFixed(1)} ms the slowest move`);
      p.check("it is drawn in less than 100 ms, and each move takes less than 16", cost[0] < 100 && cost[2] < 16, cost.join());
      // The path of a network.
      await p.write("Find in the map", "office");
      await p.key("Enter");
      await p.until("the search leads nowhere", `return location.hash.includes("/network/office")`);
      await p.sleep(700);
      await shoot(p, "network");
      const still = await p.js(`const a = [...document.querySelectorAll("svg.map .at")]; await new Promise((r) => setTimeout(r, 6000)); return a.every((x) => x.isConnected)`);
      p.check("what did not change is not drawn again", still);
      await p.js(`document.querySelector("svg.map .piece").focus()`);
      await p.key("ArrowDown");
      p.check("the arrows go from one piece to another", await p.js(`return document.activeElement.closest(".piece") !== null && document.activeElement !== document.querySelector("svg.map .piece")`));
      await p.press("See as a list");
      await p.until("there is no list", `return !document.querySelector(".map-list").hidden && document.querySelectorAll(".map-list li").length > 2`);
      await shoot(p, "list");
      await p.press("See the drawing");
      await p.sleep(300);
      await p.js(`document.querySelector("[name=talk]").click()`);
      await p.see("Counted only while this is open");
      await p.sleep(700);
      await shoot(p, "talk");
      // To another network, with the mouse and with the button, and never without its settings.
      const m = await p.js(`return (await (await fetch("/api/networks/map/machines", { headers: { "x-oxhive": "1" } })).json()).machines.find((x) => x.kind === "machine" && x.cards[0].on.startsWith("net:"))`);
      await p.go(`${s.url}#/networks/map/node/${size === "small" ? "home" : "node-1"}`);
      await p.until("the path of the node does not come", `return document.querySelector("svg.map .piece[aria-current]") !== null`);
      await p.sleep(800);
      await shoot(p, "node");
      const drag = await p.js(`const all = [...document.querySelectorAll("svg.map .piece")], from = all.find((e) => e.dataset.of.startsWith("machine/")), to = all.filter((e) => e.dataset.of.startsWith("network/")).at(-1); if (!from || !to) return null; const c = (e) => { const r = e.querySelector("rect").getBoundingClientRect(); return [r.x + r.width / 2, r.y + 12]; }; return [c(from), c(to)]`);
      if (drag) {
        const mouse = (type, [x, y]) => p.send("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1 });
        await mouse("mousePressed", drag[0]);
        for (const k of [0.2, 0.5, 0.8, 1]) { await mouse("mouseMoved", [drag[0][0] + (drag[1][0] - drag[0][0]) * k, drag[0][1] + (drag[1][1] - drag[0][1]) * k]); await p.sleep(40); }
        await mouse("mouseReleased", drag[1]);
        await p.until("dropping it opens nothing", `return document.querySelector("dialog[open]") !== null`);
        await p.sleep(900);
        await p.shot(`map-${size}-dropped.png`);
        p.check("dropping it changes nothing", !s.asked.changes.some(([how, what]) => how === "PUT" || !/check$/.test(what)), JSON.stringify(s.asked.changes));
        await p.key("Escape");
        await p.key("Escape");
      }
      await p.go(`${s.url}#/networks/map/machine/${size === "small" ? "home" : "node-1"}/${m.id}`);
      await p.press("Move a card…");
      await p.press("Go on", { in: "dialog" });
      await p.see("A card goes from");
      await p.sleep(800);
      await p.shot(`map-${size}-move.png`);
      p.check("the settings say address, rules, what is cut and when", /Address:[^]*Rules:[^]*cut[^]*When:/.test(await p.text("dialog")), await p.text("dialog"));
      const near = await p.js(`const n = document.querySelector("dialog .next").getBoundingClientRect(), b = document.querySelector("dialog .actions").getBoundingClientRect(); return n.top >= 0 && n.bottom <= b.top + 1`);
      p.check("what would change is in sight, over the button that saves", near);
      p.check("the card is already on the other network in the form", (await p.js(`const c = document.querySelector("dialog .cards > .card"); return c.querySelector("[name=network]").value`)) !== m.cards[0].on.slice(4));
      p.check("the keyboard is in the form", await p.js(`return document.activeElement?.closest("dialog") !== null`));
      await p.key("Escape");
      await p.closed();
      await p.press("Who does it see?");
      await p.write("To", size === "small" ? "db" : `${(await p.js(`return (await (await fetch("/api/vms", { headers: { "x-oxhive": "1" } })).json())[1].settings.name`))} (node-1)`);
      await p.press("Check");
      await p.see("does not reach");
      await shoot(p, "see");
      p.check("nothing fails in the page", !p.errors.filter((e) => !/404|409/.test(e)).length, p.errors.join("\n"));
    });
    for (const [name, options] of [["dark", { dark: true }], ["phone", { phone: true }], ["phone-dark", { phone: true, dark: true }], ["tablet", { size: [820, 1100] }]]) await trial(`map ${size} ${name}`, { url, ...options }, async (p) => {
      await p.until("the map does not come", READY, 30);
      await p.sleep(1200);
      await shoot(p, name);
      await p.go(`${s.url}#/networks/map/network/office${size === "small" ? "" : "-1"}~100`);
      await p.until("the path does not come", READY, 30);
      await p.sleep(800);
      await shoot(p, `${name}-network`);
    });
    await trial(`map ${size} letters`, { url }, async (p) => {
      await p.send("Page.setFontSizes", { fontSizes: { standard: 32, fixed: 26 } });
      await p.go(url);
      await p.until("the map does not come", READY, 30);
      await p.sleep(1200);
      await shoot(p, "letters");
    });
    s.end();
  }
  await drawing(serve, sample, SIZES);
}
