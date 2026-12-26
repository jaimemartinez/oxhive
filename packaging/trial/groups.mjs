// What a person sees and presses when a restored machine is not in the groups of the firewall where it was: on its page, and in Networks.
// It takes from its input, as JSON, `url` and `password` of the page, `offered` and `unknown`, the numbers of a machine whose group is
// known and of one whose groups nobody knows, and `name`, that of the first.
import { readFileSync } from "node:fs";
import { trial } from "./page.mjs";

const how = JSON.parse(readFileSync(0, "utf8"));

await trial("restored groups", { url: how.url }, async (p) => {
  await p.signIn(how.password);
  await p.go(`#/vm/${how.unknown}`);
  await p.see("its backup does not say in which groups of the firewall it was", 40);
  await p.shot("groups-unknown.png");
  await p.press("Look at it in Networks");
  await p.see("It is in none now. If it was in some, add it to them", 40);
  await p.shot("groups-networks.png");
  await p.press("It was in none");
  await p.gone("If it was in some, add it to them", 40);
  await p.go(`#/vm/${how.unknown}`);
  await p.see("Automatic start", 40);
  p.check("its page does not say it any more", !(await p.text()).includes("in which groups of the firewall it was"));

  await p.go(`#/vm/${how.offered}`);
  await p.see("is not in the groups of the firewall where it was", 40);
  await p.shot("groups-offered.png");
  await p.press("Put it back in Networks");
  await p.see(`${how.name} was restored, and is not in the group where it was`, 40);
  await p.press("Put it back…");
  await p.press("Apply", { seconds: 40 });
  await p.closed(60);
  await p.gone("is not in the group where it was", 60);
  await p.go(`#/vm/${how.offered}`);
  await p.see("Automatic start", 40);
  p.check("the page of the first one says nothing either", !(await p.text()).includes("where it was: their rules"));
});
