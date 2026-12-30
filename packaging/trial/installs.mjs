// The desktop of a system installed by installs.py, seen in the page with a real browser: whether its screen takes the size of the window, and where the
// mouse lands. PASSWORD, VM, SSH (the order that gets inside), PLACES (parts of the width and the height) and NAME, for the pictures. What is seen is said in lines that installs.py reads.
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { say, sleep, trial } from "./page.mjs";

const { PASSWORD, VM, NAME } = process.env, PLACES = JSON.parse(process.env.PLACES), [ssh, ...how] = JSON.parse(process.env.SSH);
// Where the desktop says that its pointer is. Only those with X say it to anybody.
const POINTER = `import ctypes as c
x = c.CDLL("libX11.so.6"); x.XOpenDisplay.restype = c.c_void_p; x.XDefaultRootWindow.argtypes = [c.c_void_p]; x.XDefaultRootWindow.restype = c.c_ulong
d = x.XOpenDisplay(None); w = c.c_ulong(); v = [c.c_int() for _ in range(4)]; m = c.c_uint()
x.XQueryPointer.argtypes = [c.c_void_p, c.c_ulong] + [c.c_void_p] * 7
x.XQueryPointer(d, x.XDefaultRootWindow(d), c.byref(w), c.byref(w), *[c.byref(i) for i in v], c.byref(m)); print(v[0].value, v[1].value)`;
const pointer = () => {
  try {
    const said = execFileSync(ssh, [...how, `pgrep -x Xorg >/dev/null && su trial -c 'DISPLAY=:0 XAUTHORITY=$HOME/.Xauthority python3 -'`], { input: POINTER, encoding: "utf8", timeout: 20000, stdio: ["pipe", "pipe", "ignore"] });
    const v = said.trim().split(" ").map(Number);
    return v.length === 2 && v.every(Number.isFinite) ? v : null;
  } catch { return null; }
};

await trial("a desktop", { url: "http://127.0.0.1:8080/", size: [1500, 950] }, async (p) => {
  await p.signIn(PASSWORD);
  await p.go(`/#/vm/${VM}`);
  await p.until("there is no screen", `return !!document.querySelector("canvas")?.width`, 40);
  await p.until("its keys are off", `const b = button("Keys"); return b && !b.disabled || /has the keyboard/.test(document.body.innerText)`, 40);
  for (const [width, height] of [[1500, 950], [1150, 820]]) {
    await p.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
    await p.js(`document.querySelector("canvas").scrollIntoView({ block: "center" })`);
    const seen = () => p.js(`const c = document.querySelector("canvas"), r = c.parentElement.getBoundingClientRect(), i = c.getBoundingClientRect();
      return { screen: [c.width, c.height], place: [Math.round(r.width), Math.round(r.height)], at: [i.x, i.y, i.width, i.height] }`);
    const near = (v) => Math.abs(v.screen[0] - v.place[0]) < 24 && Math.abs(v.screen[1] - v.place[1]) < 24;
    await sleep(3000);
    let v = await seen();
    for (let n = 0; n < 20 && !near(v); n++) { await sleep(1000); v = await seen(); }
    console.log(`SIZE ${JSON.stringify(v)}`);
    await sleep(12000);
    for (const [n, [across, down]] of PLACES.entries()) {
      const x = Math.round(v.at[0] + across * v.at[2]), y = Math.round(v.at[1] + down * v.at[3]);
      // The first press only gives it the keyboard.
      if (n === 0) { await p.tap(v.at[0] + v.at[2] / 2, v.at[1] + v.at[3] / 2); await sleep(1000); }
      await p.tap(x, y);
      await sleep(3500);
      const shot = `${NAME}-page-${width}-${n}.png`;
      await p.shot(shot);
      // What the machine has on its screen at that moment, by the node, to know whose fault it is if the page shows something else.
      const own = async (name) => writeFileSync(`${process.env.SHOTS}/${NAME}-${name}-${width}-${n}.png`, Buffer.from(await p.js(`const b = new Uint8Array(await (await fetch("/api/vms/${VM}/screen", { headers: { "x-oxhive": "1" } })).arrayBuffer());
        let s = ""; for (const x of b) s += String.fromCharCode(x); return btoa(s)`), "base64"));
      await own("node");
      await sleep(5000);
      await p.shot(`${NAME}-later-${width}-${n}.png`);
      await own("node-later");
      console.log(`PLACE ${JSON.stringify({ n, shot, pressed: [Math.round((x - v.at[0]) * v.screen[0] / v.at[2]), Math.round((y - v.at[1]) * v.screen[1] / v.at[3])], inside: pointer() })}`);
      await p.key("Escape");
      await sleep(1000);
    }
  }
  say((await p.text()).replace(/\s+/g, " ").slice(0, 600));
  // Before signing in it asks who it is, and that is refused.
  const wrong = p.errors.filter((e) => !(/401/.test(e) && /\/api\/me/.test(e)));
  p.check("the page has no errors", !wrong.length, wrong.join(" "));
});
