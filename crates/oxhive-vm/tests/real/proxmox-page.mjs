// What a person does in the page to bring a machine from Proxmox VE: uploads its files, connects, compares
// the certificate, looks at the machine and brings it. `proxmox.py` starts it and gives what it needs by its input.

import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { tmpdir } from "node:os";

const o = JSON.parse(readFileSync(0, "utf8")), profile = mkdtempSync(join(tmpdir(), "oxhive-page-"));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const chrome = spawn(process.env.CHROME ?? "google-chrome", ["--headless=new", "--no-sandbox", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "about:blank"], { stdio: "ignore" });
const file = join(profile, "DevToolsActivePort");
for (let i = 0; i < 300 && !existsSync(file); i++) await sleep(100);
await sleep(500);
const port = readFileSync(file, "utf8").split("\n")[0];
const tab = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find((t) => t.type === "page");
const ws = new WebSocket(tab.webSocketDebuggerUrl), waits = new Map(), errors = [];
await new Promise((r) => { ws.onopen = r; });
let n = 0;
ws.onmessage = (m) => {
  const d = JSON.parse(m.data);
  if (d.id) { waits.get(d.id)(d); waits.delete(d.id); } else if (d.method === "Runtime.exceptionThrown") errors.push(d.params.exceptionDetails.exception?.description ?? d.params.exceptionDetails.text);
};
const cdp = async (method, params = {}) => {
  const d = await new Promise((r) => { waits.set(++n, r); ws.send(JSON.stringify({ id: n, method, params })); });
  if (d.error) throw new Error(`${method}: ${d.error.message}`);
  return d.result;
};
const js = async (text) => {
  const r = await cdp("Runtime.evaluate", { expression: `(async () => { const all = (s, e = document) => [...e.querySelectorAll(s)], button = (t, e = document) => all("button", e).find((b) => b.innerText.trim().startsWith(t) && !b.disabled); ${text} })()`, awaitPromise: true, returnByValue: true, userGesture: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  return r.result.value;
};
const until = async (what, text, secs = 60) => {
  for (const end = Date.now() + secs * 1000; Date.now() < end; await sleep(300)) { const v = await js(`return ${text}`).catch(() => null); if (v) return v; }
  throw new Error(`never: ${what}. The page says: ${await js("return document.body.innerText.slice(0, 2500)")}`);
};
const shot = async (name) => writeFileSync(join(o.out, `${name}.png`), Buffer.from((await cdp("Page.captureScreenshot", { format: "png" })).data, "base64"));
const fill = (values) => js(`for (const [k, v] of Object.entries(${JSON.stringify(values)})) { const i = document.querySelector("dialog").querySelector('[name="' + k + '"]'); i.value = v; i.dispatchEvent(new Event("input", { bubbles: true })); i.dispatchEvent(new Event("change", { bubbles: true })); if (i.value !== v) throw new Error("it does not take " + k); }`);
const press = (t, where = "document") => js(`const b = button(${JSON.stringify(t)}, ${where}); if (!b) throw new Error("there is no button " + ${JSON.stringify(t)}); b.click();`);

let good = false;
try {
  for (const d of ["Page", "Runtime", "DOM", "Network"]) await cdp(`${d}.enable`);
  await cdp("Emulation.setDeviceMetricsOverride", { width: 1280, height: 1000, deviceScaleFactor: 1, mobile: false });
  const [name, ...value] = o.cookie.split("=");
  await cdp("Network.setCookie", { name, value: value.join("="), url: o.url, httpOnly: true, sameSite: "Strict" });
  await cdp("Page.navigate", { url: `${o.url}/#/imports` });
  await until("the page of the images", `button("From another platform")`);
  for (const f of o.files) {
    const { root } = await cdp("DOM.getDocument"), { nodeId } = await cdp("DOM.querySelector", { nodeId: root.nodeId, selector: "main input[type=file]" });
    await cdp("DOM.setFileInputFiles", { files: [f], nodeId });
    await until(`${basename(f)} is uploaded`, `all("main tr").some((r) => r.innerText.includes(${JSON.stringify(basename(f))}) && button("Create machine", r))`, 600);
    console.log(`${basename(f)} is uploaded`);
  }
  await press("From another platform");
  await until("the form", `document.querySelector("dialog [name=address]")`);
  await fill({ kind: "proxmox", address: o.address, user: o.user, password: o.secret });
  await press("Connect", `document.querySelector("dialog")`);
  await until("it shows the certificate", `button("It is the same", document.querySelector("dialog"))`);
  const seen = await js(`return document.querySelector("dialog").innerText.replace(/\\u200b/g, "")`);
  if (!seen.includes(o.fingerprint)) throw new Error(`it shows another fingerprint: ${seen}`);
  await shot("page-certificate");
  await press("It is the same", `document.querySelector("dialog")`);
  await until("the list of its machines", `!document.querySelector("dialog") && all("main tr").some((r) => r.innerText.includes(${JSON.stringify(o.machine)}) && button("Look", r))`);
  console.log(await js(`return document.querySelector("main").innerText`));
  await shot("page-list");
  await press("Look", `all("main tr").find((r) => r.innerText.includes(${JSON.stringify(o.machine)}) && button("Look", r))`);
  await until("what will come", `document.querySelector("dialog [name=image0]")`);
  console.log(await js(`return document.querySelector("dialog").innerText`));
  await fill({ name: o.name, ...Object.fromEntries(o.files.map((f, i) => [`image${i}`, basename(f)])) });
  await shot("page-machine");
  await press("Bring", `document.querySelector("dialog")`);
  await until("it is here", `(await (await fetch("/api/vms")).json()).some((v) => v.settings.name === ${JSON.stringify(o.name)}) && all("nav, aside, main").some((e) => e.innerText.includes(${JSON.stringify(o.name)}))`, 900);
  await shot("page-done");
  await press("Disconnect");
  await sleep(1500);
  good = errors.length === 0;
} catch (e) {
  console.log(`FAILED ${e.message}`);
  await shot("page-failed").catch(() => {});
}
console.log("errors of the page:", errors);
await cdp("Browser.close").catch(() => {});
chrome.kill();
process.exit(good ? 0 : 1);
