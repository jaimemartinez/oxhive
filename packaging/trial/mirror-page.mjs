// A drive of the system that failed is changed in the page, as a person does it, until the node is safe again. It leaves the pictures of
// the guide in SHOTS. packaging/iso/trial_mirror.py calls it, with a node that lacks one of its drives and has another one:
//
//   PAGE=https://127.0.0.1:8443 PASSWORD=… node packaging/trial/mirror-page.mjs GONE NEW
//
// GONE and NEW are the serial numbers of the one that is not there and of the one that takes its place, that has something on it.
import { sleep, trial } from "./page.mjs";

const [GONE, NEW] = process.argv.slice(2), panel = ".panel|Drives of the system";
await trial("a drive of the system is changed in the page", { url: process.env.PAGE, anyCertificate: true, size: [1280, 620] }, async (p) => {
  await p.signIn(process.env.PASSWORD);
  await p.go(`${process.env.PAGE}/#/drives`);
  await p.see("Only one drive is left", 60);
  await p.see(GONE);
  await sleep(1500);
  await p.shot("28-gone.png", "main");
  await p.press("Replace", { in: `li|${GONE}` });
  await p.see("Choose the new drive");
  await p.press(NEW, { in: "dialog" });
  await p.see("All of it is erased");
  await p.write("The last four characters", NEW.slice(-4), { in: "dialog" });
  await p.shot("28-replace.png", "dialog");
  await p.write("The last four characters", "0000", { in: "dialog" });
  await p.press("Erase it and copy the system", { in: "dialog" });
  await p.see("Nothing was erased", 60);
  p.check("another number is not accepted", true);
  await p.write("The last four characters", NEW.slice(-4), { in: "dialog" });
  await p.press("Erase it and copy the system", { in: "dialog" });
  await p.closed();
  await p.see("Copying to the new drive", 240);
  await sleep(6000);
  await p.shot("28-filling.png", "main");
  await p.press("Go as fast as it can", { in: panel });
  await p.see("Either drive can fail", 2400);
  await p.see("and it has everything");
  await sleep(1500);
  await p.shot("28-safe.png", "main");
  await p.press("Blink", { in: `li|${NEW}` });
  await p.see("Its light goes on and off", 30);
  await p.press("Compare both now", { in: panel });
  await p.see("Comparing both drives", 60);
  await p.press("Stop using", { in: `li|${NEW}` });
  await p.see("if that one fails meanwhile, everything is lost");
  await p.press("Cancel", { in: "dialog" });
});
