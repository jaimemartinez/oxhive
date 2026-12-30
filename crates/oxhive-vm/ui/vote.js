// The third vote of a cluster of two nodes, which is in a shared drive or in a witness. Without it, either node that fails
// stops what is protected on both, and it is said like that.

import { api, ask, attempt, btn, field, h, openDialog, redraw, state } from "./lib.js";
import { everywhere } from "./users.js";

const may = () => everywhere("administrator", "availability-manage");
const muted = (text) => h("p", { class: "muted" }, text);
const NEITHER = "With two nodes and nothing else, neither can know whether the other one failed or only the network between them did. So that no machine runs twice, both stop their protected machines when either one fails.";

const witnessDialog = (S, done) => openDialog("Use a witness", h("div", { class: "fields inner" },
  h("p", {}, "It is a very small program on another computer that is always on: a Raspberry Pi, a NAS that runs containers or a rented virtual server. It votes and nothing else: it has no machines and cannot read what it keeps."),
  h("p", {}, "It must not run on either of these two nodes, nor on a machine of theirs."),
  h("p", {}, "On that computer, ask it for a code with the address where both nodes reach it:"),
  h("pre", {}, "oxhive-witness code --address HOST:7443"),
  field("Name", "name", { value: "witness", autocomplete: "off", spellcheck: "false" }),
  field("Code", "code", { autocomplete: "off", spellcheck: "false", placeholder: "oxhw1-…" })),
"Use it", async (f) => { await api(`${S.base}/cluster/vote`, { method: "PUT", body: { witness: { name: f.get("name"), code: f.get("code") } } }); done(); }, { wide: true });

const driveDialog = (S, drives, done) => openDialog("Which drive has the third vote?", h("div", { class: "fields inner" },
  drives.map((p, i) => h("label", { class: "check" }, h("input", { type: "radio", name: "mark", value: p.mark, checked: i === drives.findIndex((x) => !x.why_not), disabled: Boolean(p.why_not) }), h("span", {}, p.name, p.why_not && h("small", { class: "muted" }, ` ${p.why_not}`)))),
  muted("The one where the disks of the protected machines are is the best one: without it they would not work anyway.")),
"Give it the vote", async (f) => { await api(`${S.base}/cluster/vote`, { method: "PUT", body: { drive: f.get("mark") } }); done(); }, { wide: true });

/** For the page of the cluster. */
export function votePanel(S) {
  const text = h("div", { class: "fields inner" }), el = h("section", { class: "panel", hidden: true }, h("div", { class: "bar" }, h("h2", {}, "Third vote")), text);
  let offers = null, asked = 0, busy = false, shown = "";
  const again = () => { asked = 0; shown = ""; };

  async function look() {
    if (busy || Date.now() - asked < 30000) return;
    busy = true;
    try { offers = await api(`${S.base}/cluster/vote`); } catch (e) { offers = { refused: e.message, drives: [] }; }
    asked = Date.now();
    busy = false;
  }

  const give = (p) => async ({ currentTarget: b }) => {
    b.disabled = true;
    await attempt(api(`${S.base}/cluster/vote`, { method: "PUT", body: { drive: p.mark } }).then(again));
    b.disabled = false;
  };

  /** What is proposed is the drive, if there is one that can: there is nothing to install. */
  function propose(change) {
    if (!may()) return muted("Somebody who manages availability can give the third vote to a shared drive or to a witness.");
    if (!offers) return muted("Looking at which drives could have it…");
    if (offers.refused) return muted(`It cannot be chosen now: ${offers.refused}.`);
    const good = offers.drives.filter((p) => !p.why_not), witness = btn("Use a witness…", () => witnessDialog(S, again), good.length ? "plain" : "primary");
    const no = offers.drives.filter((p) => p.why_not).map((p) => h("li", {}, `${p.name} cannot have it: ${p.why_not}.`));
    return [good.length ? !change && h("p", {}, `Both nodes have the drive ${good[0].name}, so it can have the third vote. There is nothing to buy or to install.`)
      : h("p", {}, "No drive that both nodes have can do it, so use a witness: a tiny program on any other computer that is always on."),
    no.length > 0 && h("ul", { class: "notes named" }, no),
    h("div", { class: "line" }, good.length > 0 && !change && btn(`Give the vote to ${good[0].name}`, give(good[0]), "primary"), (change ? good.length > 0 : good.length > 1) && btn("Choose a drive…", () => driveDialog(S, offers.drives, again), "plain"), witness)];
  }

  function now(t) {
    const where = t.kind === "drive" ? "It is a small file in that drive, where each node writes in its own half." : `It is at ${t.address}${t.answers ? `, and its last answer took ${t.took_ms} ms` : ""}.`;
    const how = t.rests ? state("stopped", "Not needed: it is only for two nodes") : t.spoilt ? state("failed", "It does not count any more") : !t.answers ? state("failed", "Does not answer this node") : !t.votes ? state("busy", "It is being given what the cluster knows") : state("running", "Votes");
    const off = () => ask(`Take the vote away from ${t.name}`, t.rests ? "It is not used now. If this cluster has two nodes again, they will have no third vote." : NEITHER, "Take it away", async () => { await api(`${S.base}/cluster/vote`, { method: "DELETE" }); again(); });
    return [h("p", {}, h("strong", {}, t.name), " ", how), t.why && !t.rests && h("p", { class: "error" }, `${t.why}.`), muted(where),
      t.spoilt && [h("p", {}, "Choose another one, or the same one again if what happened to it is over."), propose(true)],
      may() && h("div", { class: "line" }, !t.spoilt && !t.rests && btn("Change it…", () => { shown = ""; changing = true; asked = 0; update(last); }, "plain"), btn("Take it away…", off, "plain")), changing && !t.spoilt && propose(true)];
  }
  let changing = false, last = null;

  function update(d) {
    last = d;
    const t = d?.third ?? null, two = d?.nodes.length === 2;
    el.hidden = !(d && !d.removed && (t || two));
    if (el.hidden) return;
    if (may() && ((two && !t) || changing || t?.spoilt)) look().then(() => draw(t));
    draw(t);
  }

  function draw(t) {
    const key = JSON.stringify([t && { ...t, took_ms: 0 }, offers, changing, may()]);
    if (key === shown) return;
    if (shown && changing && t && JSON.parse(shown)[0]?.nonce !== t.nonce) changing = false;
    shown = key;
    redraw(text, t ? now(t) : [h("p", { class: "error" }, "If either node fails, the protected machines of both stop."), h("p", {}, NEITHER), propose(false)]);
  }
  return { el, update };
}
