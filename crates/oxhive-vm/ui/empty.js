// All the machines of a node to another one, when it has to be switched off and there is no high availability that does it by itself.

import { api, attempt, btn, bytes, h, openDialog, plural, run, select, state } from "./lib.js";
import { containerRows } from "./containers.js";
import { fleet } from "./nodes.js";
import { powerNode } from "./power.js";
import { onLinux } from "./steps.js";
import { everywhere, limitTo } from "./users.js";

/** A check asks both nodes, and it may read the disks: a few at a time. */
const AT_ONCE = 3;

export async function emptyNode(N) {
  // Asked for now: what the page has of another node may be some seconds old, and one that has just arrived would not be there.
  const [peers, there] = await Promise.all([api(`${N.base}/nodes`), api(`${N.base}/vms`)]);
  const nodes = peers.nodes.filter((n) => n.address), coming = there.filter((v) => v.migration), all = there.filter((v) => !v.migration).map((v) => ({ id: v.id, name: v.settings.name, on: v.status !== "stopped", url: `${N.base}/vms/${v.id}` }));
  if (!nodes.length) throw new Error(`${N.name} is not paired with any node that its machines could go to. Pair it with one in Nodes`);
  if (!all.length && coming.length) throw new Error(`${coming.map((v) => v.settings.name).join(", ")} ${coming.length === 1 ? "is" : "are"} still on the way. Wait until that move ends, and ask again`);
  if (!all.length) { over(N); return; }
  const to = select("To", "node", nodes.map((n) => [n.fingerprint, fleet.find(n.fingerprint)?.name ?? n.name]), nodes[0].fingerprint), where = () => to.querySelector("select").value;
  const rows = new Map(all.map((m) => {
    const box = h("input", { type: "checkbox", name: "vm", value: m.id, checked: true, onchange: () => count() }), says = h("small", {}), mark = h("span");
    return [m.id, { m, box, says, mark, el: h("label", { class: "check" }, box, h("span", {}, m.name, " ", mark, says)) }];
  }));
  let turn = 0, left = null;
  const { form, ok, dlg } = openDialog(`Move the machines of ${N.name}`, [
    h("p", {}, "One after another. Those that run go on running, and each one stays where it is if something fails."), to, h("div", { class: "fields inner" }, [...rows.values()].map((r) => r.el)),
  ], "Move", async (f) => {
    const wanted = f.getAll("vm").map(Number), node = where(), bad = [];
    form.querySelectorAll("input, select").forEach((x) => { x.disabled = true; });
    for (const [i, id] of wanted.entries()) {
      if (!dlg.open) return;
      const r = rows.get(id);
      ok.textContent = `Moving ${i + 1} of ${wanted.length}`;
      r.mark.replaceChildren(state("busy", "Moving"));
      try {
        await run(`${r.m.url}/migrate`, { method: "POST", body: { node, ...(r.can && "stay" in r.can && { disks: r.can.stay ? "stay" : "copy" }) } });
        r.mark.replaceChildren(state("running", "Moved"));
        r.box.checked = false;
        r.done = true;
      } catch (e) { bad.push(r.m.name); r.mark.replaceChildren(state("failed", "Stays here")); r.says.textContent = e.message; }
    }
    to.querySelector("select").disabled = false;
    for (const r of rows.values()) r.box.disabled = Boolean(r.done);
    count();
    if (bad.length) throw new Error(`${bad.join(", ")} did not move. The reason is beside each one`);
    left = all.length - [...rows.values()].filter((r) => r.done).length;
  }, { wide: true, onclose: () => left === 0 && over(N) });
  function count() {
    const n = [...rows.values()].filter((r) => r.box.checked && !r.box.disabled).length;
    ok.textContent = n ? `Move ${n}` : "Move";
    ok.disabled = !n;
  }
  async function check() {
    const mine = ++turn, wait = [...rows.values()].filter((r) => !r.done), node = where();
    for (const r of wait) { r.box.disabled = true; r.says.textContent = "Being checked in both nodes"; }
    count();
    const one = async () => {
      for (let r; (r = wait.shift()) && mine === turn;) {
        let can;
        try { can = await api(`${r.m.url}/migrate/check`, { method: "POST", body: { node } }); } catch (e) { can = { reasons: [e.message] }; }
        if (mine !== turn) return;
        // What it would lose there is read and accepted in its own window, one by one.
        const costs = [can.loses, can.risk].filter(Boolean), no = can.reasons.length > 0 || costs.length > 0;
        Object.assign(r, { can });
        r.box.disabled = no;
        r.box.checked = !no;
        r.says.textContent = can.reasons.length ? `Cannot move now. ${can.reasons.join(". ")}.` : costs.length ? `Only from its own page, with Migrate…, because you have to accept this: ${costs.join(". ")}.`
          : `${can.live ? "Goes on running" : "It is off, and stays off there"}. ${can.stay ? "Its disks are not copied." : `${bytes(can.used)} to copy.`}`;
        count();
      }
    };
    await Promise.all(Array.from({ length: AT_ONCE }, one));
  }
  to.addEventListener("change", check);
  await check();
}

/** What comes next, once none is left. */
function over(N) {
  const boxes = containerRows(N).filter((c) => c.status !== "stopped");
  const { dlg } = openDialog(`${N.name} has no machines`, [
    boxes.length > 0 && h("p", {}, `${plural(boxes.length, "container")} still ${boxes.length === 1 ? "runs" : "run"} there, and containers do not move: ${boxes.map((c) => c.name).join(", ")}. ${boxes.length === 1 ? "It stops" : "They stop"} with the node, and ${boxes.length === 1 ? "starts" : "start"} with it if so chosen.`),
    onLinux(N) && limitTo(N.limit, () => everywhere("administrator")) && h("div", { class: "line" }, btn("Switch off the node…", () => { dlg.close(); return attempt(powerNode(N, "off")); }, "")),
    h("p", {}, "When it is back, bring its machines with the same action of the other node."),
  ], "Close", () => {}, { only: true, wide: true });
}
