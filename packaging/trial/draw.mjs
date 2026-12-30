// Drawing upon the map in a real browser, with the made-up nodes of map.mjs: lines with the mouse, with a finger and with the keyboard, what is
// not possible and why, going back and forward, reading the page again, somebody else in the middle, a step that fails, several at once, and
// what each move costs with 2,000 machines. With real networks it is the part `draw` of networks.py.
import { sleep, trial } from "./page.mjs";

/** What the hand looks for in the drawing. */
export const hand = (p) => {
  const all = () => p.js(`return [...document.querySelectorAll("svg.drawing .piece")].map((e) => [e.dataset.of, e.querySelector(".title").textContent])`);
  const key = async (name, kind = "") => { const k = (await all()).find(([k, t]) => (t === name || k === name) && k.startsWith(kind)); if (!k) throw new Error(`There is no piece ${name}: ${(await all()).map((x) => x[1]).join(", ")}`); return k[0]; };
  const into = (css) => p.js(`${css}?.scrollIntoView({ block: "nearest" }); await new Promise((r) => setTimeout(r, 60))`);
  const d = {
    all, key,
    mid: async (name, kind) => { const k = JSON.stringify(await key(name, kind)); return p.js(`const e = [...document.querySelectorAll(".piece")].find((e) => e.dataset.of === ${k}); e.scrollIntoView({ block: "nearest" }); const r = e.querySelector("rect").getBoundingClientRect(); return [r.x + r.width / 2, r.y + Math.min(r.height / 2, 14)]`); },
    dot: async (name, side = "out", kind) => { const k = JSON.stringify(await key(name, kind)); return p.js(`const l = [...document.querySelectorAll(".tie")].filter((e) => e.dataset.pull === ${k}); if (!l.length) throw new Error("It has no point"); const c = l.at(${side === "in" ? 0 : -1}).querySelector(".dot").getBoundingClientRect(); return [c.x + c.width / 2, c.y + c.height / 2]`); },
    /** A line from the point of one to another. */
    pull: async (from, to, more) => { await d.mid(from); const b = await d.mid(to), a = await d.dot(from); await p.drag(a, b, more); await sleep(150); },
    /** The point of a line that is `at` of its way from its left end. */
    line: async (a, b, at) => { const [x, y] = [JSON.stringify(await key(a)), JSON.stringify(await key(b))]; return p.js(`const e = [...document.querySelectorAll(".grip")].find((e) => e.dataset.from === ${x} && e.dataset.to === ${y}); if (!e) throw new Error("There is no line"); const q = e.getPointAtLength(e.getTotalLength() * ${at}), r = document.querySelector("svg.drawing").getBoundingClientRect(); return [q.x + r.x, q.y + r.y]`); },
    said: () => p.text(".heard"), changes: () => p.text(".changes"), open: () => p.js(`return document.querySelector("dialog[open]") !== null`),
    ready: () => p.until("there is nothing to draw upon", `return document.querySelectorAll("svg.drawing .piece").length > 3 || document.querySelectorAll(".map-list li").length > 3`, 30),
    still: () => p.js(`return document.querySelector(".tip:not([hidden])")?.textContent ?? ""`),
  };
  return d;
};

export async function drawing(serve, sample, SIZES) {
  const start = async (size) => { const s = await serve(sample(SIZES[size]), 0); return { s, url: `${s.url}#/networks/map/edit` }; };

  {
    const { s, url } = await start("small");
    await trial("draw small", { url, size: [1440, 900] }, async (p) => {
      const d = hand(p);
      await d.ready();
      await p.shot("draw-start.png");
      let tip = "";
      await d.pull("db", "lab", { over: async () => { tip = await d.still(); await p.shot("draw-pull.png"); } });
      p.check("while it is pulled it says what it would do", tip === "Connects db to lab", tip);
      p.check("and it is only drawn", /1 change, not applied yet/.test(await d.changes()) && !s.asked.changes.length, await d.changes());
      await d.pull("db", "web", { over: async () => { tip = await d.still(); } });
      p.check("what cannot be says why, beside the hand", /both to the same one/.test(tip) && /both to the same one/.test(await d.said()), tip);
      await d.pull("lab", "eno4", {});
      p.check("what has to be written is asked", await d.open());
      await p.write("VLAN", "30");
      await p.press("Connect", { in: "dialog" });
      await p.closed();
      p.check("a network that exists gets its way out", /lab goes by eno4, VLAN 30/.test(await d.changes()), await d.changes());
      // A line by its end, to another place and to none.
      await p.drag(await d.line("office", "files", 0.6), await d.mid("shop"));
      p.check("a line goes to another network by its end", /files moves from office to shop/.test(await d.changes()), `${await d.said()} ${await d.changes()}`);
      const free = await p.js(`const r = document.querySelector("svg.drawing").getBoundingClientRect(); return [r.x + r.width / 2, r.bottom - 12]`);
      await p.drag(await d.line("office", "cache", 0.6), free);
      p.check("and let go nowhere it is cut", /Disconnect cache from office/.test(await d.changes()), `${await d.said()} ${await d.changes()}`);
      await p.shot("draw-changes.png");
      const before = await d.changes();
      await p.key("Control+z");
      p.check("Ctrl+Z takes one back", !/Disconnect cache/.test(await d.changes()), await d.changes());
      await p.key("Control+Shift+z");
      p.check("Ctrl+Shift+Z puts it again", await d.changes() === before, await d.changes());
      // Escape in the middle.
      const a = await d.dot("web", "in"), b = await d.mid("office");
      await p.drag(a, b, { over: () => p.key("Escape") });
      p.check("Escape leaves it as it was", await d.changes() === before && !(await p.js(`return document.querySelector(".pulled") !== null`)), await d.said());
      await p.send("Page.reload");
      await sleep(500);
      await d.ready();
      p.check("the drawing survives reading the page again", await d.changes() === before, await d.changes());
      // The rectangle, and several at once.
      const top = await d.mid("cache"), low = await d.mid("web"), wide = await p.js(`const r = document.querySelector("svg.drawing").getBoundingClientRect(); return [r.x, r.right]`);
      await p.drag([top[0] - 170, top[1] - 22], [low[0] + 20, low[1] + 10]);
      p.check("a rectangle takes several", /[45] pieces chosen/.test(await p.text(".piece-about")), `${await p.text(".piece-about")} ${wide}`);
      await p.shot("draw-several.png");
      await p.press("Choose nothing");
      // By hand, and back by itself.
      const was = await d.mid("web");
      await p.drag(was, [was[0] - 10, was[1] + 130]);
      const now = await d.mid("web");
      p.check("a piece stays where it is put", Math.abs(now[1] - was[1] - 130) < 24, `${was} ${now}`);
      await p.send("Page.reload");
      await sleep(500);
      await d.ready();
      p.check("also after reading the page again", Math.abs((await d.mid("web"))[1] - now[1]) < 24);
      await p.press("Arrange by itself");
      // Pressed, chosen and deleted.
      await p.press("Discard");
      await p.press("Discard", { in: "dialog" });
      await p.closed();
      await p.click(`[data-new=inside]`);
      await p.write("Name", "cams");
      await p.write("Addresses", "10.60.0.0/24");
      await p.press("Continue", { in: "dialog" });
      await p.closed();
      p.check("a new network is a piece", /Create cams, only inside the node/.test(await d.changes()), await d.changes());
      await d.pull("cache", "cams");
      // One that is dragged to its place.
      const from = await p.js(`const r = document.querySelector("[data-new=card]").getBoundingClientRect(); return [r.x + 20, r.y + 10]`);
      await p.drag(from, await d.mid("eno4"));
      p.check("dropped on a card, its form has that card", await p.value("Interface") === "eno4 (no link)", String(await p.value("Interface")));
      await p.key("Escape");
      await p.closed();
      s.asked.breaks = "The disk is full";
      await p.press("Review and apply (2)");
      await p.see("in this order");
      await p.shot("draw-review.png");
      p.check("reviewing changes nothing", s.asked.changes.every(([, w]) => /check$/.test(w)), JSON.stringify(s.asked.changes.map((x) => x[1])));
      await p.press("Apply", { in: "dialog" });
      await p.see("It stopped");
      await p.shot("draw-stopped.png");
      const said = await d.changes();
      p.check("what failed and what was not tried is said", /The disk is full/.test(said) && /Waits/.test(said) && /Go on with the rest/.test(said), said);
      s.asked.breaks = null;
      await p.press("Go on with the rest");
      await p.press("Apply", { in: "dialog" });
      await p.until("it is not applied", `return document.querySelector(".heard").textContent.startsWith("Applied")`);
      await sleep(400);
      p.check("applied, there is nothing left in the drawing", /No changes/.test(await d.changes()), await d.changes());
      p.check("and it is there", (await d.all()).some(([k]) => k.startsWith("network/cams")));
      // Leaving in the middle does not lose it.
      await d.pull("files", "cams");
      s.asked.slow = 2500;
      await p.press("Review and apply (1)");
      await p.see("in this order");
      await p.press("Apply", { in: "dialog" });
      await sleep(400);
      await p.js(`location.hash = "#/networks"`);
      await sleep(700);
      await p.js(`location.hash = "#/networks/map/edit"`);
      await p.until("what was being applied is not followed", `return document.querySelector(".heard")?.textContent.startsWith("Applied")`, 25);
      p.check("whoever leaves in the middle finds it done", /No changes/.test(await d.changes()), await d.changes());
      s.asked.slow = 0;
      // Somebody makes a network while a line is in the hand: it waits until it is let go.
      const seen = () => p.js(`return [...document.querySelectorAll("svg.drawing .at")].map((g) => g.dataset.key + JSON.stringify(g.getBoundingClientRect())).join()`);
      let still = false;
      await d.pull("web", "lab", { over: async () => {
        const at = await seen(), asked = s.asked.count;
        s.other((intent, revise) => { intent.networks.push({ name: "during", kind: { local: { node: "home" } }, cidrs: ["10.80.0.0/24"], mtu: null }); revise(); });
        await sleep(9000);
        still = [at === await seen(), s.asked.count > asked];
      } });
      await sleep(400);
      p.check("nothing moves under the hand when the nodes answer something new", still.every(Boolean) && (await d.all()).some(([k]) => k.startsWith("network/during")) && /Connect web to lab/.test(await d.changes()), `${still} ${await d.changes()}`);
      await p.key("Control+z");
      // With somebody else.
      await d.pull("db", "cams");
      await p.press("Network inside a node");
      await p.write("Name", "mine");
      await p.write("Addresses", "10.71.0.0/24");
      await p.press("Continue", { in: "dialog" });
      await p.closed();
      s.other((intent, revise) => { intent.networks.push({ name: "theirs", kind: { local: { node: "home" } }, cidrs: ["10.70.0.0/24"], mtu: null }); revise(); });
      await p.until("nobody says that the networks changed", `return /Somebody changed/.test(document.querySelector(".changes").innerText)`, 20);
      p.check("what somebody else made is there, and what I drew too", /mine/.test(await d.changes()) && (await d.all()).some(([k]) => k.startsWith("network/theirs")), await d.changes());
      await p.press("Discard");
      await p.press("Discard", { in: "dialog" });
      await p.closed();
      p.check("nothing fails in the page", !p.errors.filter((e) => !/404|409/.test(e)).length, p.errors.join("\n"));
    });
    s.end();
  }
  {
    const { s, url } = await start("small");
    await trial("draw stops", { url, size: [1440, 900] }, async (p) => {
      const d = hand(p), db = s.own.machines.find((m) => m.name === "db"), was = db.cards;
      const ended = () => p.until("it does not stop", `return /^It stopped/.test(document.querySelector(".changes h2").innerText)`, 20);
      const half = async () => {
        await p.press("Network inside a node");
        await p.write("Name", "half");
        await p.write("Addresses", "10.52.0.0/24");
        await p.press("Continue", { in: "dialog" });
        await p.closed();
        await d.pull("db", "half");
        s.asked.half = "Machine 5 does not exist";
        await p.press("Review and apply (2)");
        await p.press("Apply", { in: "dialog" });
        await ended();
        s.asked.half = null;
      };
      const there = async () => (await d.all()).some(([k]) => k.startsWith("network/half"));
      await d.ready();
      await half();
      p.check("it says what is done and what is not", /1 of 2 steps done/.test(await d.changes()) && /What is done stays done/.test(await d.changes()), await d.changes());
      await p.press("Go back to how it was");
      await p.until("nothing is reviewed", `return document.querySelector("dialog[open] .steps") !== null`, 20);
      p.check("and what going back deletes", /Delete half/.test(await p.text("dialog")), await p.text("dialog"));
      await p.shot("draw-back.png");
      await p.press("Go back", { in: "dialog" });
      await p.until("it does not go back", `return /^Applied/.test(document.querySelector(".heard").textContent)`, 20);
      await sleep(400);
      p.check("going back takes away what was done", !await there() && /No changes/.test(await d.changes()), await d.changes());
      await half();
      await p.press("Leave it so");
      await sleep(300);
      p.check("leaving it so keeps what is done, and what is left goes on drawn", await there() && /Connect db to half/.test(await d.changes()) && !/Create half/.test(await d.changes()), await d.changes());
      for (const [take, sees] of [["Take theirs", /No changes/], ["Keep mine", /db/]]) {
        // Somebody else puts it on another network, and takes it out again for the second time.
        db.cards = take === "Take theirs" ? [...was, { on: "net:lab", mac: "52:54:00:aa:00:09", ips: [] }] : was;
        await p.until("nobody says that somebody else changed it", `return /and somebody else changed/.test(document.querySelector(".changes").innerText)`, 30);
        await p.shot("draw-two.png");
        await p.press(take);
        await sleep(300);
        p.check(`${take}: it is so`, sees.test(await d.changes()) && !/somebody else/.test(await d.changes()), await d.changes());
        if (take === "Take theirs") await d.pull("db", "half");
      }
      // One machine may have done a part of it, and only the node knows.
      s.asked.breaks = "Not changed: a new network card. Changed: another one";
      await p.press("Review and apply (1)");
      await p.press("Apply", { in: "dialog" });
      await ended();
      p.check("it is not said that nothing changed when a machine did a part", /Nothing else was changed/.test(await d.changes()) && /Go back/.test(await d.changes()), await d.changes());
      s.asked.breaks = null;
      await p.press("Leave it so");
      p.check("nothing fails in the page", !p.errors.filter((e) => !/404|409/.test(e)).length, p.errors.join("\n"));
    });
    s.end();
  }
  {
    const { s, url } = await start("small");
    await trial("draw new", { url, size: [1440, 900] }, async (p) => {
      const d = hand(p);
      await d.ready();
      for (const [id, name] of [["vm", "machine"], ["box", "container"]]) {
        const to = await d.mid("lab");
        await p.drag(await p.js(`const r = document.querySelector("[data-new=${id}]").getBoundingClientRect(); return [r.x + 20, r.y + 10]`), to);
        // Its image is chosen first.
        if (id === "box") await p.press("Continue", { in: "dialog" });
        await p.until(`the form of a ${name} does not come with the network`, `const f = document.querySelector("dialog[open]"); return Boolean(f && [...f.querySelectorAll("select")].some((e) => /^(n:)?lab$/.test(e.value)))`, 15);
        p.check(`a ${name} dropped on a network has it already in its form`, true);
        await p.shot(`draw-new-${name}.png`);
        await p.press("Cancel", { in: "dialog" });
        await p.closed();
      }
      p.check("and the drawing is still there, with nothing in it", /No changes/.test(await d.changes()) && await p.js(`return location.hash === "#/networks/map/edit"`), await d.changes());
      p.check("nothing fails in the page", !p.errors.filter((e) => !/404|409/.test(e)).length, p.errors.join("\n"));
    });
    s.end();
  }
  {
    const { s, url } = await start("small");
    await trial("draw keyboard", { url, size: [1440, 900] }, async (p) => {
      const d = hand(p);
      await d.ready();
      const k = JSON.stringify(await d.key("db"));
      await p.js(`[...document.querySelectorAll(".piece")].find((e) => e.dataset.of === ${k}).focus()`);
      await p.key("c");
      p.check("C opens all that it can be connected to, and why the rest cannot", /Connect db/.test(await p.text("dialog")) && /What it cannot/.test(await p.text("dialog")), await p.text("dialog"));
      await p.shot("draw-connect.png");
      await p.js(`[...document.querySelectorAll("dialog input[name=to]")].find((e) => /network\\/lab/.test(e.value)).focus()`);
      await p.key("Space").catch(() => p.key(" "));
      await p.key("Enter");
      await p.closed();
      p.check("Enter draws it, and it is told", /db to lab/.test(await d.said()), await d.said());
      const where = await p.js(`return document.activeElement.closest("[data-of]")?.dataset.of ?? document.activeElement.outerHTML.slice(0, 80)`);
      p.check("the keyboard is still on that piece", where === JSON.parse(k), where);
      await p.key("Enter");
      p.check("Enter chooses it", /db/.test(await p.text(".piece-about")));
      await p.key("Control+z");
      p.check("and it goes back", /No changes/.test(await d.changes()));
      await p.press("See as a list");
      await p.press("Actions for cache");
      await p.press("Connect to…");
      p.check("the list has the same", /Connect cache/.test(await p.text("dialog")));
      await p.key("Escape");
      await p.press("See the drawing");
    });
    s.end();
  }
  {
    const { s, url } = await start("small");
    await trial("draw finger", { url, size: [1024, 768], finger: true }, async (p) => {
      const d = hand(p);
      await p.send("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
      await p.go(url);
      await d.ready();
      await d.pull("db", "lab", { finger: true });
      p.check("a finger pulls a line", /Connect db to lab/.test(await d.changes()), await d.changes());
      const a = await d.mid("cache");
      await p.drag(a, await d.mid("lab"), { finger: true });
      p.check("and holding a machine takes it to another network", /cache moves from office to lab/.test(await d.changes()), await d.changes());
      const count = await d.changes();
      const top = () => p.js(`let t = document.scrollingElement.scrollTop; for (let e = document.querySelector("svg.drawing"); e; e = e.parentElement) t += e.scrollTop; return t`), was = await top();
      const m = await d.mid("office");
      await p.drag([m[0], 700], [m[0], 400], { finger: true, hold: 0 });
      await sleep(400);
      p.check("without holding, the page goes on scrolling", (await top()) > was && await d.changes() === count, `${was} ${await top()}`);
      await p.shot("draw-finger.png");
    });
    s.end();
  }
  {
    const { s, url } = await start("small");
    await trial("draw phone", { url, phone: true }, async (p) => {
      const d = hand(p);
      await d.ready();
      await sleep(400);
      await p.shot("draw-phone.png");
      p.check("the page is not wider than the phone", await p.js(`return document.documentElement.scrollWidth <= innerWidth + 1`));
      await p.press("Actions for web");
      await p.press("Connect to…");
      await p.shot("draw-phone-connect.png");
      await p.js(`[...document.querySelectorAll("dialog input[name=to]")].find((e) => /network\\/office/.test(e.value)).click()`);
      await p.press("Connect", { in: "dialog" });
      await p.closed();
      p.check("a phone connects without dragging", /Connect web to office/.test(await d.changes()), await d.changes());
      const small = await p.js(`return [...document.querySelectorAll("main button, main select, main input:not([type=checkbox])")].filter((e) => { const r = e.getBoundingClientRect(); return r.width && r.height < 43.5; }).map((e) => e.textContent.slice(0, 30) + " " + Math.round(e.getBoundingClientRect().height))`);
      p.check("everything has room for a finger", !small.length, small.join(", "));
      await p.js(`document.documentElement.style.fontSize = "38px"`);
      await sleep(600);
      const thin = await p.js(`return [...document.querySelectorAll("main .map-list label.name")].map((e) => [e.textContent, e.getBoundingClientRect()]).filter(([, r]) => r.width && (r.width < 100 || r.height > r.width * 1.5)).map(([t, r]) => t + " " + Math.round(r.width) + "x" + Math.round(r.height))`);
      p.check("with much larger letters the names can still be read", !thin.length && await p.js(`return document.documentElement.scrollWidth <= innerWidth + 1`), thin.join(", "));
      await p.js(`document.querySelector("main .map-list").scrollIntoView()`);
      await p.shot("draw-phone-larger.png");
    });
    s.end();
  }
  {
    const { s, url } = await start("small");
    await trial("draw dark", { url, dark: true, size: [1440, 900] }, async (p) => { const d = hand(p); await d.ready(); await d.pull("db", "lab"); await d.pull("lab", "eno4"); await p.write("VLAN", "30"); await p.press("Connect", { in: "dialog" }); await p.closed(); await d.pull("web", "lab", { over: () => p.shot("draw-dark.png") }); });
    s.end();
  }
  {
    const { s, url } = await start("large");
    await trial("draw large", { url, size: [1440, 900] }, async (p) => {
      const d = hand(p);
      await d.ready();
      await sleep(800);
      await p.shot("draw-large.png");
      const parts = (await d.all()).filter(([k]) => k.startsWith("some/") || k.startsWith("kind/"));
      p.check("with many there are groups", parts.length > 3, String((await d.all()).length));
      // One of node-1, dragged over a group that opens in its way.
      await p.click(`svg.drawing [data-of="some/node/node-1"]`);
      await sleep(500);
      const [m] = (await d.all()).find(([k]) => k.startsWith("machine/node-1/")), from = await d.mid(m), tie = await d.dot(m), group = await d.mid("Only inside a node");
      await p.drag(tie, group, { steps: 60, over: async () => { await sleep(1100); await p.shot("draw-large-open.png"); } });
      p.check("a group opens when something is held over it", (await d.all()).some(([k]) => k.startsWith("network/") && k.endsWith("%40node-1")), String(from));
      await d.mid(m);
      const a = await d.dot(m);
      await p.js(`document.querySelector("svg.drawing").dataset.slowest = 0; window.slow = []; let last = performance.now(); const tick = (t) => { window.slow.push(t - last); last = t; window.run = requestAnimationFrame(tick); }; requestAnimationFrame(tick);`);
      let pulled = false;
      await p.drag(a, [a[0] - 200, a[1] + 60], { steps: 80, over: async () => { pulled = await p.js(`return document.querySelector(".pulled") !== null`); } });
      const slow = Number(await p.js(`return document.querySelector("svg.drawing").dataset.slowest`)), frames = await p.js(`cancelAnimationFrame(window.run); return window.slow.slice(2).sort((x, y) => x - y)`);
      console.log(`large: ${slow} ms the slowest move of the line; ${frames.length} pictures, the middle one after ${frames[frames.length >> 1].toFixed(1)} ms ${frames.filter((f) => f > 20).length} of them after more than 20 ms (${frames.filter((f) => f > 20).map((f) => f.toFixed(0)).join(", ")})`);
      p.check("the line follows the hand in less than 16 ms", pulled && slow > 0 && slow < 16, `${pulled} ${slow}`);
      const cost = await p.js(`const out = []; for (let i = 0; i < 6; i++) { const e = document.querySelector("svg.drawing .at .piece[data-of^='machine/']"); const t = performance.now(); e.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, pointerId: 9, pointerType: "mouse", clientX: 1, clientY: 1 })); dispatchEvent(new PointerEvent("pointerup", { bubbles: true, pointerId: 9, clientX: 1, clientY: 1 })); document.querySelector("svg.drawing").getBoundingClientRect(); out.push(performance.now() - t); await new Promise((r) => setTimeout(r, 50)); } return out`);
      console.log(`large: ${Math.max(...cost).toFixed(1)} ms to choose a piece and draw all again`);
      p.check("choosing is not felt", Math.max(...cost) < 250, cost.join());
      p.check("nothing fails in the page", !p.errors.filter((e) => !/404|409/.test(e)).length, p.errors.join("\n"));
    });
    s.end();
  }
}
