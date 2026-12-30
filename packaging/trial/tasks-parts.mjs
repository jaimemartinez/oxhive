// Networks and containers, which come off, turned on and off from the page as a person does it. Only for tasks.py, which says in which phase it is.
import { readFileSync } from "node:fs";
import { trial } from "./page.mjs";

const how = JSON.parse(readFileSync(0, "utf8"));
const PHASES = {
  /** Its service does not start. */
  async broken(p) {
    await p.press("Networks", { in: "nav" });
    await p.press("Turn on…", { seconds: 40 });
    await p.press("Turn on");
    await p.see("the trial broke it", 90);
    await p.shot("parts-broken.png");
    await p.press("Cancel");
    await p.see("Networks of your own are turned off");
  },
  async on(p) {
    await p.press("Networks", { in: "nav" });
    await p.see("Networks of your own are turned off", 40);
    await p.shot("parts-networks-off.png");
    p.check("no terminal is asked for", !(await p.text("main")).includes("systemctl"));
    await p.press("Turn on…");
    await p.see("the network of the node stays as it is");
    await p.shot("parts-networks-dialog.png");
    await p.press("Turn on");
    // Without reloading, and without looking for it.
    await p.see("Its machines get their address", 60);
    await p.write("Name", "inside");
    await p.write("Addresses", "10.10.0.0/24");
    await p.press("Continue");
    await p.press("Apply", { seconds: 40 });
    await p.closed(60);
    await p.see("Working", 60);
    await p.shot("parts-networks-on.png");
    await p.press("Overview", { in: "nav" });
    await p.press("New container…");
    await p.see("Containers use the kernel of the node");
    await p.shot("parts-containers-dialog.png");
    await p.press("Turn on");
    await p.see("An application of a registry", 60);
    await p.write("From", "An application of a registry");
    await p.write("Name", "public.ecr.aws/docker/library/redis:7-alpine");
    await p.press("Continue");
    if (await p.until("", `const t = document.querySelector("dialog[open]")?.innerText ?? ""; return t.includes("Data that should outlive it") ? "there" : t.includes("downloaded too much") && "much"`, 180) === "much") {
      await p.write("Name", "mirror.gcr.io/library/redis:7-alpine");
      await p.press("Continue");
    }
    await p.see("Data that should outlive it", 180);
    await p.press("Create", { in: "dialog" });
    await p.closed(180);
    await p.see("Running", 60);
    await p.shot("parts-container.png");
  },
  /** Neither goes while something uses it, and it says what. */
  async used(p) {
    await p.press("Networks", { in: "nav" });
    await p.press("More of networks", { seconds: 40 });
    await p.shot("parts-menu.png");
    await p.press("Turn off networks of your own…");
    await p.see("network inside", 40);
    await p.shot("parts-used.png");
    await p.press("Close");
    await p.press("Images", { in: "nav" });
    await p.press("Container images", { in: "nav|Container images" });
    await p.press("More of containers", { seconds: 40 });
    await p.press("Turn off containers…");
    await p.see("container redis", 40);
    await p.press("Close");
  },
  async off(p) {
    await p.press("Images", { in: "nav" });
    await p.press("Container images", { in: "nav|Container images" });
    await p.press("More of containers", { seconds: 40 });
    await p.press("Turn off containers…");
    await p.see("The images and the volumes stay", 40);
    await p.press("Turn off");
    await p.closed(60);
    await p.press("Networks", { in: "nav" });
    await p.press("More of networks", { seconds: 40 });
    await p.press("Turn off networks of your own…");
    await p.see("does not start any more", 40);
    await p.shot("parts-turn-off.png");
    await p.press("Turn off");
    await p.closed(60);
    await p.see("Networks of your own are turned off", 40);
  },
};
await trial(`parts, ${how.phase}`, { url: how.url, anyCertificate: true }, async (p) => {
  await p.signIn(how.password);
  await PHASES[how.phase](p);
});
