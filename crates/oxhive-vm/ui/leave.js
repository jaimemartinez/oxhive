// Taking a node out of the cluster for ever. What it would do is said before anything is asked for.

import { api, changed, date, field, h, openDialog, plural } from "./lib.js";
import { choices, gist } from "./ha.js";
import { me } from "./users.js";
import { passkeysPanel } from "./passkeys.js";
import { CLUSTER, WHERE } from "./steps.js";

const names = (l) => l.map((m) => `${m.name} (${m.id})`).join(", ");
const list = (items) => items.length > 0 && h("ul", { class: "notes named" }, items.map((x) => h("li", {}, x)));
const line = (what, text) => h("div", {}, h("dt", {}, what), h("dd", {}, text));
const stands = (votes) => { const f = Math.floor((votes - 1) / 2); return votes < 1 ? "none" : `${votes}, and it stands ${f ? plural(f, "failure") : "no failure"}`; };

/** The password and what goes with it, or nothing for who comes with a company account. */
async function identity() {
  const keys = passkeysPanel(me, () => {});
  if (!me().managed) await keys.update();
  return {
    fields: me().managed ? h("p", { class: "muted" }, "You must have signed in within the last 15 minutes: that proves that it is you.") : [field("Your password", "password", { type: "password", autocomplete: "current-password" }), keys.proof()],
    prove: async (f) => (me().managed ? {} : keys.prove(f)),
  };
}

function told(r) {
  const out = [];
  if (r.machines.length) out.push(r.answers ? `Protected machines there now: ${names(r.machines)}` : `Protected machines that it had: ${names(r.machines)}. They start on another node once its lease has ended, about 22 s after it was last heard, and not sooner`);
  if (r.waiting?.length) out.push(r.answers ? `Without a deadline now, because they are being moved or were just protected: ${names(r.waiting)}` : `${names(r.waiting)} had no deadline, so ${r.waiting.length > 1 ? "they" : "it"} may still run on ${r.name}. No other node starts ${r.waiting.length > 1 ? "them" : "it"}, now or after the removal: ${r.waiting.length > 1 ? "they wait" : "it waits"} until somebody says in Availability that ${r.waiting.length > 1 ? "they no longer run" : "it no longer runs"} there`);
  const lost = [...r.machines.filter((m) => !m.elsewhere), ...r.only_there];
  if (lost.length) out.push(`No other node can start ${names(lost)}. While it is like that, a failure leaves ${lost.length > 1 ? "them" : "it"} off`);
  if (r.off.length) out.push(`These do not answer either: ${r.off.join(", ")}. If one comes back with an earlier version of Oxhive, removing ${r.name} may have to be finished by another node, which happens by itself`);
  if (r.networks.length) out.push(`It stays in the networks between nodes ${r.networks.join(", ")}. Take it out of them on the page of networks if it is not coming back`);
  return out;
}

const facts = (r) => h("section", { class: "panel" }, h("dl", {},
  line("Nodes that vote now", stands(r.votes)), line("Afterwards", stands(r.votes_after)),
  line("Places taken by removed nodes", `${r.places_taken} of ${r.places}`)));
const stay = h("p", { class: "muted" }, "Its disks, its backups and the copies of other sites are not touched, and it stays paired with this node.");
const stop = (r, more) => openDialog(`Remove ${r.name} from the cluster`, [h("p", {}, "It cannot be removed now."), list([r.refused].flat()), more && h("p", {}, more), facts(r)], "Close", async () => {}, { wide: true, only: true });

/** For the menu of a node in the page of the cluster of `S`. `ha` is whether high availability runs on it. */
export async function removeNode(S, n) {
  if (S.base) return openDialog(`Remove ${n.name} from the cluster`, h("p", {}, `This asks for your password, so it is done on the page of ${S.name} itself or of another node of the cluster, and not from here.`), "Close", async () => {}, { only: true });
  let r = await api(`/cluster/nodes/${n.id}/removal`);
  if (r.refused && !r.busy) return stop(r);
  if (r.here) {
    const ha = (await api("/ha")).ha.state;
    if (ha === "ok") return emptied(await api("/cluster/leave/plan", { method: "POST" }));
    if (r.busy) return stop(r, "High availability does not answer on this node, and it is what empties it.");
  } else if (r.busy) {
    return stop(r, `Open the page of ${r.name} and remove it there: it moves its machines first, and then leaves by itself.`);
  }
  const who = await identity();
  openDialog(`Remove ${r.name} from the cluster`, [
    h("p", {}, r.answers ? "It leaves for ever. It has no protected machines, and what runs on it goes on running." : "It leaves for ever. Do this if it is not coming back, or if it has to join again as a new node."),
    r.seen && !r.answers && h("p", { class: "muted" }, `${r.name}: ${r.seen}`),
    facts(r), list(told(r)),
    !r.answers && h("p", {}, "If it is only cut off, it stops its protected machines by itself, as in any cut. If it comes back, nobody listens to it, and its page says how it can come in again."), stay,
    field(`Write ${r.name} to confirm`, "name", { autocomplete: "off", spellcheck: false }), who.fields,
  ], "Remove", async (f) => {
    if (f.get("name").trim() !== r.name) throw new Error(`Write ${r.name} to confirm`);
    await api(`/cluster/nodes/${n.id}`, { method: "DELETE", body: { name: f.get("name").trim(), proof: await who.prove(f) } });
    changed();
  }, { danger: true, wide: true });
}

/** This node, which answers: it is emptied first. */
async function emptied(r) {
  const p = r.plan, who = await identity(), risky = p.risks.length > 0, each = choices(p, r.name, true);
  if (p.blockers.length) return stop({ ...r, refused: p.blockers }, "It has to be emptied first, and this is in the way.");
  const { form, ok } = openDialog(`Remove ${r.name} from the cluster`, [
    h("p", {}, `${gist(p)}.`), h("p", {}, "It is emptied first, as for maintenance. When no protected machine is left on it, it leaves for ever."),
    each.fields, p.steps.length ? each.steps : !p.undecided?.length && h("p", {}, "No machine has to move."),
    facts(r), list([...p.risks, ...p.warnings, ...told({ ...r, machines: [], waiting: [] })]),
    risky && h("label", { class: "check" }, h("input", { type: "checkbox", name: "accept", required: true }), h("span", {}, "I accept these risks")),
    h("p", {}, "It goes on if you close this page. Until it is out you can cancel it by ending its maintenance."), stay, who.fields,
  ], "Empty it and leave", async (f) => {
    await api("/cluster/leave", { method: "POST", body: { plan: p.id, accept_risk: risky && f.get("accept") === "on", ...each.body(f), proof: await who.prove(f) } });
    changed();
  }, { danger: true, wide: true });
  each.watch(form, ok);
}

/** On the page of one that was taken out: what it means and how to come in again. */
export const out = (g, linux) => h("div", { class: "missing" },
  h("h2", {}, `This node was removed from the cluster on ${date(g.at)} by ${g.by}`),
  h("p", {}, "The other nodes do not listen to it. Its machines that are not protected go on as they were. The protected ones do not start here, because this node cannot know what the others did with them."),
  h("p", {}, "What was changed here while it was cut off from the others, such as access taken away from somebody, never reached them. Do it again there."),
  h("p", {}, "To come in again it joins as a new one, with an invitation of a node that is in the cluster. If it is going to be alone, begin a new cluster on it: its machines stop being protected, and you can start them once it is seen that no other node has them."),
  linux && h("p", { class: "muted" }, WHERE),
  h("ul", { class: "steps" }, ["join - --name NAME --address HOST:8700", "init --name NAME --address HOST:8700"].map((c) => h("li", {}, h("code", {}, `${linux ? CLUSTER : "oxhive-cluster"} ${c}`)))),
  h("p", { class: "muted" }, "Stop the cluster service first, and start it again afterwards. Machines and disks are not touched."));
