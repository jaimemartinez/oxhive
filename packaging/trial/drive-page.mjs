// A drive of a server that is added in the page as a person does, and what the page says when that server goes away and comes back.
// It is the part `page` of separate-drives.py, which gives the address and the passwords, and says in its input when the server is back.
import { createInterface } from "node:readline";
import { trial } from "./page.mjs";

const { PAGE, PASSWORD, KIND, SERVER, FOLDER, ACCOUNT, SECRET } = process.env, blocks = KIND !== "smb";
const asked = createInterface({ input: process.stdin })[Symbol.asyncIterator](), question = "Does the server keep what it confirms if its power goes?";
const next = async (what) => { const { value } = await asked.next(); if (value !== what) throw new Error(`It was not told to go on with ${what}`); };

await trial(`a drive of a server, ${KIND}`, { url: PAGE }, async (p) => {
  const notes = async () => (await p.text("ul.notes"))?.replace(/\s+/g, " ") ?? "";
  const phone = async (name) => {
    await p.send("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
    await p.sleep(300);
    await p.shot(`${KIND}-${name}-phone.png`);
    p.check(`${name}: nothing goes out of a phone`, await p.js(`const d = document.querySelector("dialog[open]") ?? document.documentElement; return d.scrollWidth <= d.clientWidth + 1`));
    await p.send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    await p.sleep(300);
  };
  await p.signIn(PASSWORD);
  await p.sleep(1000);
  await p.go("/#/storage");
  await p.press("Add location", { seconds: 30 });
  await p.write("Name", "nas");
  await p.write("Kind", { smb: "Network drive (SMB)", iscsi: "Drive of a server (iSCSI)", nvme: "Drive of a server (NVMe over TCP)" }[KIND]);
  await p.write("Server", SERVER);
  await p.fill("dialog input[name=folder]", FOLDER);
  if (ACCOUNT) { await p.write("User", ACCOUNT); await p.write("Password", SECRET); }
  if (blocks) {
    p.check("before looking at it, there is nothing to answer", !(await p.text("dialog")).includes(question));
    await p.press("Look", { in: "dialog" });
    await p.see("looks empty", 150);
  }
  await p.see(question);
  await p.shot(`${KIND}-add.png`);
  await p.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] });
  await p.shot(`${KIND}-add-dark.png`);
  await p.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "light" }] });
  await phone("add");
  if (blocks) await p.press("Prepare it", { in: "dialog" });
  await p.press("Add", { in: "dialog" });
  await p.sleep(1500);
  p.check("without an answer it is not added", await p.js(`return !!document.querySelector("dialog[open] select[name=safe_writes]:invalid")`));
  await p.write(question, "I do not know");
  await p.press("Add", { in: "dialog" });
  await p.closed(180);
  await p.see("Nobody has said whether its server loses in a power cut", 60);
  p.check("nothing is said of a break that there was not", !(await notes()).includes("went away and came back"));
  console.log("READY");
  await next("back");
  await p.see("nas: Its server went away and came back, the last time at", 90);
  console.log(`   it says: ${await notes()}`);
  await p.shot(`${KIND}-back.png`);
  await phone("back");
  await p.press("Actions for nas");
  await p.press("Confirmed writes…");
  await p.write("Answer", "Yes, a battery protects its memory, or it uses none");
  await p.shot(`${KIND}-answer.png`);
  await p.press("Save", { in: "dialog" });
  await p.closed();
  await p.gone("Its server went away and came back", 60);
  p.check("with the answer that it keeps it, nothing is left to say", !(await notes()).includes("nas:"), await notes());
});
process.exit();
