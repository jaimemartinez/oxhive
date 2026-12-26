// What a person sees and presses when a container was restored while its original may be on another node.
// It takes from its input, as JSON, `url` and `password` of the page, and `id`, the number of the container.
import { readFileSync } from "node:fs";
import { trial } from "./page.mjs";

const how = JSON.parse(readFileSync(0, "utf8"));

await trial("container apart", { url: how.url }, async (p) => {
  await p.signIn(how.password);
  await p.go(`#/containers/${how.id}`);
  await p.see("This container is not connected to its networks", 40);
  await p.see("far did not say whether it is there", 5);
  await p.shot("apart.png");
  await p.press("Connect to its networks…");
  await p.see("that one can stop being found at its address", 10);
  await p.press("Connect", { seconds: 40 });
  await p.closed(60);
  await p.gone("This container is not connected to its networks", 60);
});
