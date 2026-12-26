// What chapters 18 and 63 of the guide say to press about containers, pressed. By its first argument:
//   empty   empties a node for maintenance, with containers that stay
//   end     ends that maintenance
//   case    the whole case of chapter 18, from the network to the way back
// It takes from its input, as JSON, `url` and `password` of the page, and what each one needs: `node` and `names` of the containers that
// run in it, or `image` of the web and `site`, its address. Nothing secret is written in what it says.
import { randomBytes } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { say, sleep, trial } from "./page.mjs";

const step = process.argv[2], how = JSON.parse(readFileSync(0, "utf8"));

async function empty(p) {
  await p.go("#/availability");
  await p.see("Containers do not start on another node", 40);
  await p.press("Empty for maintenance…");
  await p.see("These containers cannot move to another node", 40);
  const said = await p.text("dialog[open]");
  p.check("the plan names each container that stays", how.names.every((n) => said.includes(n)), said);
  p.check("it says when they stop", said.includes("they stop when this node is switched off"), said);
  await p.shot("empty.png");
  // Without accepting it, it does not begin.
  await p.press("Start maintenance");
  await sleep(500);
  p.check("the risk has to be accepted", await p.js(`return !!document.querySelector("dialog[open]")`));
  await p.press("I accept these risks");
  await p.press("Start maintenance");
  await p.closed(40);
  await p.see(`No machines left, but ${how.names.length} containers still run here`, 240);
  await p.shot("emptied.png");
}

async function end(p) {
  await p.go("#/availability");
  await p.press("End maintenance", { seconds: 60 });
  await p.gone("No machines left, but", 90);
}

/** From a dialog of the networks to what is done, which is seen first. */
async function apply(p) {
  await p.press("Continue");
  await p.press("Apply", { seconds: 40 });
  await p.closed(60);
  await sleep(1000);
}

async function variables(p, list) {
  for (const [i, [name, value, secret]] of list.entries()) {
    await p.press("Add a variable");
    const row = `.row:nth-child(${i + 1}) [data-kind="env"]`;
    await p.fill(`${row} [name="name"]`, name);
    await p.fill(`${row} [name="value"]`, value);
    if (secret) await p.click(`${row} label.check`);
  }
}

/** The way to a container, by the list. */
async function open(p, name) {
  await p.go("#/");
  await p.press(name, { in: "table", seconds: 40 });
  await p.see("Automatic start", 40);
}

async function image(p, name) {
  await p.go("#/");
  await p.press("New container");
  await p.see("From");
  await p.write("From", "An application of a registry");
  await p.write("Name", name);
  await p.press("Continue");
  // What the dialog says that is wrong ends the wait: nobody looks at it for a quarter of an hour.
  const wrong = await p.until("the image does not come", `const e = document.querySelector("dialog[open] .error"); if (e && seen(e) && clean(e.innerText)) return { e: clean(e.innerText) };
    return clean(document.body.innerText).includes("Start again if it ends by itself") && {}`, 900);
  if (wrong.e) throw new Error(`The image of ${name} does not come: ${wrong.e}`);
}

/** Its output, until it says that. */
async function says(p, text, seconds) {
  await p.press("Output");
  await p.see(text, seconds);
}

/** A picture of the chapter: only that part, in a high window, and with the address that the chapter gives to the node. */
async function picture(p, file, css) {
  const size = (height) => p.send("Emulation.setDeviceMetricsOverride", { width: 1280, height, deviceScaleFactor: 1, mobile: false });
  await size(1120);
  await sleep(1500);
  const [x, y, width, height] = await p.js(`const own = ${JSON.stringify(new URL(how.site).hostname)}, all = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    while (all.nextNode()) if (all.currentNode.data.includes(own)) all.currentNode.data = all.currentNode.data.replaceAll(own, "192.0.2.10");
    const r = inside(${JSON.stringify(css)}).getBoundingClientRect(); return [r.x, Math.max(0, r.y), r.width, Math.min(r.bottom, innerHeight) - Math.max(0, r.y)];`);
  const { data } = await p.send("Page.captureScreenshot", { format: "png", clip: { x, y, width, height, scale: 1 } }), folder = process.env.SHOTS ?? ".";
  mkdirSync(folder, { recursive: true });
  writeFileSync(join(folder, file), Buffer.from(data, "base64"));
  await size(800);
  await sleep(500);
}

async function theCase(p) {
  const [db, session] = [randomBytes(16), randomBytes(32)].map((b) => b.toString("hex"));
  const web = async (path, options = {}) => fetch(`${how.site}${path}`, { redirect: "manual", signal: AbortSignal.timeout(20000), ...options });
  const health = async () => { const r = await web("/api/healthz"); return { well: r.status === 200, says: await r.text() }; };
  const answers = (seconds) => p.until("the web does not answer", async () => (await health()).well, seconds);
  // What the chapter copies of the web, told as it is.
  const told = (what, text) => say(`${what}:\n${text}`);

  // 1. The network
  await p.go("#/networks");
  await p.press("New network");
  await p.write("Name", "shop");
  await p.write("Reaches", "Only this node");
  await p.write("Addresses", "198.51.100.0/24");
  await apply(p);
  await p.see("Working", 60);

  // 2. The database
  await image(p, "postgres:16");
  await p.see("Keep /var/lib/postgresql/data in a volume");
  await p.write("Name", "db");
  await p.write("Connection", "Network shop");
  await p.write("Address", "198.51.100.20");
  await variables(p, [["POSTGRES_USER", "gitea"], ["POSTGRES_DB", "gitea"], ["POSTGRES_PASSWORD", db, true]]);
  await p.write("Then wait", "10");
  await picture(p, "18-new.png", "dialog[open]");
  await p.press("Create");
  await p.closed(300);
  await says(p, "database system is ready to accept connections", 120);
  const about = await p.text();
  p.check("its secret is not shown", about.includes("Secret") && !about.includes(db));

  // 3. The web
  await image(p, how.image);
  await p.write("Name", "web");
  await p.write("Processor", "2");
  await p.write("Memory", "1024");
  // Two ports: that of Git by SSH, which is taken away, and that of the web.
  p.check("it proposes the port of Git by SSH", await p.value("Port of the node") === "2222");
  await p.press("Remove from published ports");
  p.check("it proposes to publish its port", await p.value("Port of the node") === "3000" && await p.value("Port in the container") === "3000");
  await p.write("Who reaches it", "Everybody");
  await p.press("Add card");
  await p.fill(`.card:nth-child(2) [name="net"]`, "Network shop");
  await p.fill(`.card:nth-child(2) [name="address"]`, "198.51.100.10");
  await p.write("Order", "1");
  await p.see("Keep /var/lib/gitea in a volume");
  await p.see("Keep /etc/gitea in a volume");
  await variables(p, [["GITEA__server__ROOT_URL", `${how.site}/`], ["GITEA__database__DB_TYPE", "postgres"], ["GITEA__database__HOST", "198.51.100.20:5432"],
    ["GITEA__database__NAME", "gitea"], ["GITEA__database__USER", "gitea"], ["GITEA__database__PASSWD", db, true], ["GITEA__security__SECRET_KEY", session, true],
    ["GITEA__security__INSTALL_LOCK", "true"], ["GITEA__service__DISABLE_REGISTRATION", "true"]]);
  await p.press("Create");
  await p.closed(300);
  // Two folders that end the same have volumes with different names.
  for (const volume of ["web-var-lib-gitea", "web-etc-gitea"]) await p.see(volume, 40);
  await says(p, "ORM engine initialization attempt #1/10", 120);
  told("What the web says without the rule", (await p.text(".box-log")).split("\n").slice(-6).join("\n"));

  // 4. The rule
  await p.go("#/networks");
  for (const name of ["web", "db"]) {
    await p.press("New group");
    await p.write("Name", name);
    await p.click(`.choices label|${name}`);
    await apply(p);
  }
  await p.press("New rule");
  await p.write("Who", "web");
  await p.write("May reach", "db");
  await p.write("On", "tcp/5432");
  await apply(p);
  for (const [service, text] of [["tcp/5432", "Yes"], ["tcp/22", "No rule allows it and inbound traffic is denied by default"]]) {
    await p.write("From", "web");
    await p.write("To", "db");
    await p.write("Service", service);
    await p.press("Check");
    await p.until(`it does not say "${text}" of ${service}`, async () => (await p.text(".answer")).includes(text));
  }
  const ruled = Date.now();
  await answers(420);
  say(`the web answers ${Math.round((Date.now() - ruled) / 1000)} s after the rule`);
  told("How it is", (await health()).says);

  // 5. Enter the web
  await open(p, "web");
  await p.press("Terminal");
  await p.until("the terminal has no prompt", async () => /[$#]\s*$/.test((await p.text(".box-term")) ?? ""), 30);
  await p.click(".box-term");
  await p.type("gitea admin user create --admin --username shop --email shop@example.com --random-password\n");
  const first = await p.until("the terminal does not show the first password", async () => (await p.text(".box-term"))?.match(/generated random password is '([^'\s]+)'/)?.[1], 40);
  await p.see("New user 'shop' has been successfully created!", 30);
  told("What the terminal said", (await p.text(".box-term")).replaceAll(first, "(taken out)").trim());
  await p.type("clear; id; grep -c '^PASSWD' /etc/gitea/app.ini\n");
  await p.until("its settings do not have the password of the database", async () => /^1\s*$/m.test(await p.text(".box-term")), 15);
  await p.type("clear; id; touch /var/lib/gitea/x && echo written && rm /var/lib/gitea/x\n");
  await p.until("the web cannot write in its volume", async () => /^written\s*$/m.test(await p.text(".box-term")), 15);
  await picture(p, "18-web.png", "main");
  // In the web itself, as whoever uses it.
  await p.go(`${how.site}/user/login`);
  await p.fill("#user_name", "shop");
  await p.fill("#password", first);
  await p.click("form button|Sign In");
  await p.until("the first password does not let in", `return !document.querySelector("#password") && location.pathname !== "/user/login"`, 30);
  await p.go(`${how.site}/repo/create`);
  await p.fill("#repo_name", "tasks");
  await p.click("form button|Create Repository");
  await p.until("the repository is not made", `return location.pathname === "/shop/tasks"`, 60);
  const publish = async (title) => {
    await p.go(`${how.site}/shop/tasks/issues/new`);
    await p.fill("#issue_title", title);
    await p.click("form button|Create Issue");
    await p.until(`"${title}" is not written`, `return /^\\/shop\\/tasks\\/issues\\/[0-9]+$/.test(location.pathname) && clean(document.body.innerText).includes(${JSON.stringify(title)})`, 60);
  };
  await publish("Before the backup");
  await p.shot("site.png");

  // 6. A backup
  for (const name of ["db", "web"]) {
    await open(p, name);
    await p.press("Back up now");
    await p.see("Verified", 300);
    told(`The backup of ${name}`, (await p.text()).split("\n").filter((l) => /Verified|MB|GB|MiB|GiB/.test(l)).join("\n"));
  }
  await publish("After the backup");

  await p.go("#/isos");
  await p.press("Container images");
  await p.see("web-etc-gitea", 40);
  await picture(p, "18-images.png", "main");

  // 7. The loss
  await open(p, "db");
  await p.press("Shut down");
  await p.see("Stopped", 60);
  await p.click("header.head [aria-haspopup]");
  await p.press("Delete…");
  await p.see("Its volume stays: db-data");
  await p.write("Type db to confirm", "db");
  await p.press("Delete permanently");
  await p.closed(60);
  await p.go("#/isos");
  await p.press("Container images");
  await p.see("db-data", 40);
  await p.js(`const row = [...document.querySelectorAll("tr")].find((r) => r.innerText.includes("db-data")); row.querySelector("[aria-haspopup]").click()`);
  await p.press("Delete…");
  await p.write("Type db-data to confirm", "db-data");
  await p.press("Delete", { in: "dialog[open]" });
  await p.closed(60);

  // It may say so or stay silent, which is as much a fault: what it must not say is that it is well.
  const lost = await p.until("the web says that it is well without its database", async () => { const h = await health().catch((e) => ({ well: false, says: `nothing in 20 s (${e.name})` })); return !h.well && h.says; }, 90);
  told("How it is without its database", lost);

  // 8. The way back
  await p.go("#/backups");
  await p.see("Verified", 40);
  await p.js(`const row = [...document.querySelectorAll("tr")].find((r) => /^\\s*db\\b/.test(r.innerText)); row.querySelector("[aria-haspopup]").click()`);
  await p.press("Restore…");
  await p.press("Restore", { in: "dialog[open]" });
  await p.closed(300);
  await open(p, "db");
  await p.see("Write again the value of POSTGRES_PASSWORD: a backup does not keep secrets", 60);
  await picture(p, "18-restored.png", "main");
  await p.press("Edit");
  await p.fill(`.row:nth-child(3) [data-kind="env"] [name="value"]`, db);
  p.check("it keeps how it starts", await p.value("Then wait") === "10");
  await p.press("Save");
  await p.closed(60);
  await p.go("#/networks");
  await p.press("Put it back…", { seconds: 40 });
  await p.press("Apply", { seconds: 40 });
  await p.closed(60);
  await open(p, "db");
  await p.press("Start");
  await p.see("Running", 60);
  await answers(420);
  // Whoever looks at the web tries it until what was written is there, and that cannot be long.
  const began = Date.now();
  const now = await p.until("the web does not find its database again", async () => { const r = await web("/api/v1/repos/shop/tasks/issues", { signal: AbortSignal.timeout(5000) }); return r.ok && await r.text(); }, 180);
  const took = Math.round((Date.now() - began) / 1000);
  p.check("the web finds its database again in 15 s", took <= 15, `it took ${took} s`);
  told("How it is again", (await health()).says);
  p.check("the web is as it was in the backup", now.includes("Before the backup") && !now.includes("After the backup"));
  const errors = p.errors.filter((e) => !/40[0-9]|50[0-9]/.test(e) && !e.includes(how.site));
  p.check("the page had no errors of its own", !errors.length, errors.join("\n"));
}

const steps = { empty, end, case: theCase };
if (!steps[step]) throw new Error(`Say one of ${Object.keys(steps).join(", ")}`);
await trial(step, { url: how.url }, async (p) => { await p.signIn(how.password); await steps[step](p); });
