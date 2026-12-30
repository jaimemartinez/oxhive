// What docs/guide says of the screen of a machine (chapter 14), pressed in a real browser, with an Ubuntu that has a small
// desktop. It is started by machines.py, which prepares both: PASSWORD, ANA (another password), VM, and SSH, the order that gets inside.
import { execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { open, say, sleep, trial } from "./page.mjs";

const { PASSWORD, ANA, VM, SSH } = process.env, URL_ = "http://127.0.0.1:8080/";
const inside = (command) => { try { return execFileSync(JSON.parse(SSH)[0], [...JSON.parse(SSH).slice(1), `export DISPLAY=:0; ${command}`], { encoding: "utf8", timeout: 60000, stdio: ["ignore", "pipe", "ignore"] }).trim(); } catch (e) { return (e.stdout ?? "").trim(); } };
/** Until what is inside is what it should be. */
const comes = async (command, good, seconds = 15) => { let v; for (const end = Date.now() + seconds * 1000; ;) { v = inside(command); if (good(v) || Date.now() > end) return [good(v), v]; await sleep(500); } };
const typed = (good, seconds) => comes("tail -n 1 /tmp/typed", (v) => v === good, seconds);

async function enter(p, name = "admin", word = PASSWORD) {
  await p.signIn(word, name);
  await p.go(`/#/vm/${VM}`);
  await p.until("there is no screen", `return !!document.querySelector("canvas")?.width`, 40);
  await p.until("its keys are off", `const b = button("Keys"); return b && !b.disabled || /has the keyboard/.test(document.body.innerText)`, 40);
}
const more = async (p, what) => { await p.press("More about the screen"); await p.press(what); };
/** In the middle of the terminal that fills the desktop. */
const focus = (p) => p.click("canvas");
const line = async (p, text) => { await p.key("Enter"); await p.type(text); await p.key("Enter"); };

await trial("typing", { url: URL_ }, async (p) => {
  await enter(p);
  await focus(p);
  await line(p, "Hello, World-1 [x] @home ~");
  p.check("what is typed comes out the same, with a keyboard like ours", ...await typed("Hello, World-1 [x] @home ~"));
  inside("setxkbmap es");
  await focus(p);
  await line(p, "a;b");
  p.check("keys go by their place: the one beside L is ñ in a machine set to Spanish", ...await typed("añb"));
  await focus(p);
  await p.press("Type text");
  await p.write("text", "mañana @ [~] ¿qué? 100 €\n");
  await p.write("Keyboard set in the machine", "Spanish");
  await p.press("Type it");
  p.check("a text is typed with the keyboard that is set inside", ...await typed("mañana @ [~] ¿qué? 100 €"));
  await p.press("Type text");
  await p.write("text", "price 漢");
  await p.write("Keyboard set in the machine", "Spanish");
  await p.press("Type it");
  await p.see("Nothing was typed: that keyboard does not have 漢");
  p.check("a sign that it does not have is said, and nothing is typed", (await typed("mañana @ [~] ¿qué? 100 €", 2))[0]);
  await p.press("Cancel");
  inside("setxkbmap us; : >/tmp/events");
  await focus(p);
  await p.press("Keys");
  await p.press("Alt+F4");
  p.check("the menu of keys sends a combination", ...await comes("grep -c RawKeyPress /tmp/events", (v) => Number(v) >= 2));
});

await trial("clipboard and files", { url: URL_ }, async (p) => {
  await enter(p);
  await p.clipboard();
  await p.until("the button of the clipboard is not there", `return !!button("Clipboard")`, 60);
  await focus(p);
  await p.js(`await navigator.clipboard.writeText("from my computer: ñ 漢")`);
  await p.press("Clipboard");
  await p.press("Copy mine to the machine");
  p.check("mine gets to the machine", ...await comes("timeout 5 xclip -o -selection clipboard", (v) => v === "from my computer: ñ 漢"));
  inside("printf 'from the machine: ñ' | timeout 40 xclip -i -selection clipboard >/dev/null 2>&1 &");
  await sleep(1500);
  p.check("nothing is copied here before asking", await p.js(`return await navigator.clipboard.readText()`) === "from my computer: ñ 漢");
  await p.press("Clipboard");
  await p.press("Copy the one of the machine");
  await p.until("the one of the machine does not come", `return await navigator.clipboard.readText() === "from the machine: ñ"`);
  await p.press("Clipboard");
  await p.press("Share it while I use this machine");
  await focus(p);
  inside("printf 'shared' | timeout 40 xclip -i -selection clipboard >/dev/null 2>&1 &");
  await p.until("shared, it does not come by itself", `return await navigator.clipboard.readText() === "shared"`);
  p.check("shared, it comes by itself", true);
  await p.press("Clipboard");
  await p.press("Share it while I use this machine");
  await p.press("Actions for disk 1");
  const copy = await p.js(`return [...document.querySelectorAll("button, [role=menuitem]")].map((b) => b.innerText.trim()).find((t) => t.startsWith("Copy /dev/")) ?? ""`);
  await p.press(copy || "Copy /dev/");
  const disk = await p.js(`return await navigator.clipboard.readText()`);
  p.check("the name that a disk has inside is copied, and it leads to that disk", copy === `Copy ${disk}` && inside(`lsblk -dno SIZE "$(readlink -f '${disk}')"`) === "1G", copy, disk);

  const data = randomBytes(30 << 20), from = join(tmpdir(), "prices of the shop.bin"), sum = createHash("sha256").update(data).digest("hex");
  writeFileSync(from, data);
  const choose = async () => {
    const { result } = await p.send("Runtime.evaluate", { expression: `document.querySelector(".view input[type=file]")` });
    await p.send("DOM.setFileInputFiles", { objectId: result.objectId, files: [from] });
  };
  // This small desktop has no folder for what is downloaded, which the tools need. Any real one makes it.
  await choose();
  const refused = await p.see("was not sent. It could not be written inside", 30).then(() => "", (e) => e.message);
  p.check("without a folder for it, the page says that the file was not sent", !refused, `${refused} ${inside("sudo journalctl -b --no-pager -t spice-vdagent | tail -5")}`);
  inside(`mkdir -p ~/.config ~/Downloads; echo 'XDG_DOWNLOAD_DIR="$HOME/Downloads"' >~/.config/user-dirs.dirs; sudo systemctl restart trial-desktop`);
  p.check("the desktop starts again with one", ...await comes("sleep 3; pgrep -x xterm >/dev/null && pgrep -x spice-vdagent", (v) => /^\d+/.test(v), 60));
  await sleep(3000);
  await choose();
  // It is said for a moment, so it is looked for from the beginning.
  const told = p.see("is in the machine", 120).then(() => "", (e) => e.message);
  p.check("a file of 30 MiB arrives whole", ...await comes("find /home/trial -name 'prices of the shop.bin' -exec sha256sum {} +", (v) => v.startsWith(sum), 60));
  const said = await told;
  p.check("and the page says where it is", !said, `${said} ${await p.js(`return document.querySelector("#alerts")?.innerText ?? ""`)} ${inside("sudo journalctl -b --no-pager -t spice-vdagent -t spice-vdagentd | tail -15; ls -la ~/Downloads")}`);
});

// Asked by machines.py after each thing that could leave the machine without its tools. Twice, because each one is greeted anew.
for (const time of ["first", "second"]) await trial("clipboard again", { url: URL_, asked: true }, async (p) => {
  const mark = `${time} ${randomBytes(6).toString("hex")}`;
  await enter(p);
  await p.clipboard();
  await p.until("the button of the clipboard is not there", `return !!button("Clipboard")`, 60);
  await focus(p);
  await p.js(`await navigator.clipboard.writeText("mine ${mark}")`);
  await p.press("Clipboard");
  await p.press("Copy mine to the machine");
  p.check(`mine gets to the machine, the ${time} time that somebody looks`, ...await comes("timeout 5 xclip -o -selection clipboard", (v) => v === `mine ${mark}`));
  inside(`printf 'its own ${mark}' | timeout 40 xclip -i -selection clipboard >/dev/null 2>&1 &`);
  await sleep(1500);
  await p.press("Clipboard");
  await p.press("Copy the one of the machine");
  await p.until("the one of the machine does not come", `return await navigator.clipboard.readText() === "its own ${mark}"`);
  p.check(`and the one of the machine comes here, the ${time} time`, true);
});

await trial("size and sound", { url: URL_, size: [1500, 950], more: ["--autoplay-policy=no-user-gesture-required"] }, async (p) => {
  // What is given to the loudspeakers, to know whether there is something in it.
  await p.send("Page.addScriptToEvaluateOnNewDocument", { source: `window.loud = 0; const was = AudioBufferSourceNode.prototype.start; AudioBufferSourceNode.prototype.start = function (...a) { for (const x of this.buffer.getChannelData(0)) window.loud = Math.max(window.loud, Math.abs(x)); return was.apply(this, a); };` });
  await enter(p);
  await focus(p);
  // It does so by itself where a desktop answers, and there the menu would turn it off.
  await p.press("More about the screen");
  const itself = await p.js(`return [...document.querySelectorAll("[role=menuitemradio]")].find((e) => e.innerText.includes("The machine takes this size"))?.getAttribute("aria-checked")`);
  p.check("with its tools, the menu says that the machine takes the size of the window", itself === "true", itself);
  await (itself === "true" ? p.key("Escape") : p.press("The machine takes this size"));
  const place = async () => p.js(`const r = document.querySelector("canvas").parentElement.getBoundingClientRect(); return [Math.round(r.width), Math.round(r.height)]`);
  const near = (v, [w, h]) => { const m = v.match(/current (\d+) x (\d+)/); return m && Math.abs(m[1] - w) < 24 && Math.abs(m[2] - h) < 24; };
  let now = await place();
  p.check("the desktop takes the size of the window", ...await comes("xrandr | head -1", (v) => near(v, now), 20));
  await p.send("Emulation.setDeviceMetricsOverride", { width: 1200, height: 800, deviceScaleFactor: 1, mobile: false });
  await sleep(2500);
  now = await place();
  p.check("and follows it when it changes", ...await comes("xrandr | head -1", (v) => near(v, now), 20), now.join(" x "));
  await more(p, "Sound");
  await p.see("The sound of the machine is on");
  say(inside("sudo aplay -l; sudo amixer -q sset Master 90% unmute; sudo amixer -q sset PCM 90%"));
  inside("sudo speaker-test -D plughw:0,0 -c 2 -t sine -f 440 -l 2 >/tmp/sound 2>&1 &");
  await p.until("nothing is heard", `return window.loud > 0.05`, 25);
  p.check("what sounds in the machine sounds here", true);
  await more(p, "Fit in its place");
  await p.press("Full screen");
  await p.until("it is not at full screen", `return !!document.fullscreenElement`);
  // What there is to press comes out when the mouse gets to the edge below.
  const [across, down] = await p.js(`return [innerWidth, innerHeight]`);
  await p.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: across / 2, y: down - 2 });
  await p.press("Leave full screen");
  await p.until("it does not leave full screen", `return !document.fullscreenElement`);
  p.check("it goes to full screen and back", true);
});

await trial("two people", { url: URL_ }, async (p) => {
  await enter(p);
  await focus(p);
  const ana = await open({ url: URL_ });
  try {
    await enter(ana, "ana", ANA);
    await ana.see("admin has the keyboard. You are only looking");
    await ana.click("canvas");
    await line(ana, "not mine");
    p.check("whoever only looks types nothing", !(await typed("not mine", 3))[0]);
    await ana.press("Ask for it");
    await p.see("ana asks for the keyboard");
    await p.press("Keep it");
    await sleep(1500);
    await ana.see("You are only looking");
    await ana.press("Ask for it");
    await p.press("Give it");
    await p.see("ana has the keyboard. You are only looking");
    await ana.click("canvas");
    await line(ana, "now mine");
    p.check("given, the other one types", ...await typed("now mine"));
    const asked = Date.now();
    await p.press("Ask for it");
    await p.gone("You are only looking", 25);
    const took = (Date.now() - asked) / 1000;
    p.check(`without an answer it changes hands, after ${took.toFixed(0)} s`, took > 13 && took < 19, took);
    await p.js(`const r = await fetch("/api/users/ana", { method: "PUT", headers: { "x-oxhive": "1", "content-type": "application/json" }, body: JSON.stringify({ access: { role: "operator", vms: [] }, disabled: false }) }); if (!r.ok) throw new Error(await r.text())`);
    await ana.until("its screen stays open", `return !document.querySelector("canvas")`, 20);
    say("ana reads:", (await ana.text()).replace(/\s+/g, " ").slice(0, 400));
    p.check("without permission, the screen that was open closes", true);
  } finally { await ana.close(); }
});

await trial("on a phone", { url: URL_, phone: true }, async (p) => {
  await enter(p);
  const middle = () => p.js(`const r = document.querySelector("canvas").getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2, r.width]`);
  await p.js(`document.querySelector("canvas").scrollIntoView({ block: "center" })`);
  inside(": >/tmp/events");
  let [x, y, w] = await middle();
  await p.tap(x, y);
  p.check("a tap is a click", ...await comes("grep -A4 RawButtonPress /tmp/events | grep detail | tail -1", (v) => v.endsWith(" 1")));
  await p.touch("touchStart", [[x, y]]); await sleep(700); await p.touch("touchEnd", []);
  p.check("a long one is the other button", ...await comes("grep -A4 RawButtonPress /tmp/events | grep detail | tail -1", (v) => v.endsWith(" 3")));
  await p.touch("touchStart", [[x - 30, y], [x + 30, y]]);
  for (let i = 1; i <= 8; i++) { await p.touch("touchMove", [[x - 30, y - i * 8], [x + 30, y - i * 8]]); await sleep(40); }
  await p.touch("touchEnd", []);
  p.check("two fingers scroll", ...await comes("grep -A4 RawButtonPress /tmp/events | grep detail | tail -1", (v) => / [45]$/.test(v)));
  inside("xdotool key Escape");
  await p.tap(x, y);
  await p.press("Keyboard");
  await p.see("PgUp");
  await p.click("button[aria-label^='Keyboard of the machine']");
  await p.write("Keyboard", "English (US)");
  await p.press("Use it");
  await p.closed();
  // The keyboard of the phone comes back with a tap on the screen.
  await p.tap(x, y);
  await p.send("Input.insertText", { text: "phone @ 1" });
  await p.press("Tab");
  await p.press("Esc");
  await sleep(300);
  inside("xdotool key Return");
  p.check("the keyboard of the phone types in it", ...await comes("tail -n 1 /tmp/typed | tr -d '\\t\\033'", (v) => v.endsWith("phone @ 1")));
  await p.press("Larger");
  const [, , wide] = await middle();
  p.check("Larger makes it larger", wide > w * 1.3, [w, wide]);
  await p.press("Whole");
  await p.shot("phone.png");
});

await trial("the text console", { url: URL_ }, async (p) => {
  await enter(p);
  await more(p, "Text console");
  await p.see("What is typed goes to the machine");
  await p.press("Search");
  await sleep(500);
  await p.key("Escape");
  await p.press("Fit");
  await p.press("Screen");
  await p.until("it does not go back to the picture", `return !!document.querySelector("canvas")?.width`);
  await more(p, "Save a picture of it");
  p.check("the text console opens and goes back", true);
});

await trial("the boot menu", { url: URL_ }, async (p) => {
  await enter(p);
  await p.press("Shut down");
  await p.until("it does not shut down", `return !!button("Start")`, 120);
  await p.press("Edit", { in: "section|Hardware" });
  await p.write("Processor", "64");
  await p.see("less than that");
  await sleep(500);
  p.check("the settings of a machine that is off open without an error", await p.js(`return !document.querySelector("#alerts .alert")`), await p.js(`return document.querySelector("#alerts")?.innerText ?? ""`));
  await p.press("Cancel");
  await p.press("More actions");
  await p.press("Start in its boot menu");
  await p.press("Open the boot menu", { seconds: 25 });
  await sleep(6000);
  await p.shot("boot-menu.png");
  await more(p, "Text console");
  await sleep(1500);
  const text = await p.js(`return document.querySelector(".console, .screen, main").innerText`);
  p.check("the firmware shows its menu", /Boot Manager|Boot Device|Please select/i.test(text), text.slice(0, 600));
});
