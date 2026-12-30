// Why a machine is slow, in one line and with what cures it. The charts have the figures; whoever comes because something is slow
// does not know yet which one to look at.

import { api, btn, bytes, h, pct, plural, redraw } from "./lib.js";
import { editResources } from "./resources.js";
import { editVm } from "./settings.js";
import { can, everywhere } from "./users.js";

/** One that lasts less is work and not a lack, and what appears and goes moves the page under the hand. */
const LASTS = 15e3, STAYS = 60e3;
/** A system that starts takes all that there is, and that says nothing of what it lacks. */
const STARTS = 120;

/** What holds it back now: a key, how it is said and the button. */
function found(vm) {
  const s = vm.share, r = vm.settings.resources ?? {}, cores = vm.settings.cores, out = [];
  const size = can("administrator", "vm-configure", vm.id), first = everywhere("administrator", "vm-priority");
  const held = s?.cpu_held ?? 0, waited = s?.cpu_waited ?? 0;
  if (r.cpu_limit && held > 20) out.push(["limit", () => [`Its limit of processor holds it back: it has reached it in ${pct(held)} of the time.`, first && btn("Change its limit…", () => editResources(vm), "plain")]]);
  else if (waited > 25) out.push(["others", () => [`Other machines of this node want the processor at the same time: this one waits for it ${pct(waited)} of the time. It goes better with more importance, or on another node.`, first && btn("Change its importance…", () => editResources(vm), "plain")]]);
  else if (vm.cpu_percent >= 90) out.push(["cores", () => [`It uses all of its processor, ${plural(cores, "core")}. In its system, top or the Task Manager says which program takes it. More cores help if that program does several things at once.`, size && btn("Give it more cores…", () => editVm(vm), "plain")]]);
  // Its own system says it, so there it is really short.
  if (s?.memory_available != null && s.memory_available < Math.min(2 ** 28, vm.settings.memory_mib * 2 ** 20 * .06)) out.push(["memory", () => [`Its programs have little memory left: ${bytes(s.memory_available)}. When there is none, its system stops one of them.`, size && btn("Give it more memory…", () => editVm(vm), "plain")]]);
  return out;
}

export function holdsPanel(find) {
  const el = h("ul", { class: "notes" }), since = new Map(), until = new Map(), said = new Map();
  let key = "", asked = false;
  /** Whoever opens the page because it is slow does not have to wait: the node knows how it was in the last minutes. */
  async function past(vm) {
    asked = true;
    const last = await api(`${vm.home.base}/history`), cpu = last.vms[vm.id]?.cpu ?? [];
    let n = 0;
    while (n < cpu.length && cpu.at(-1 - n) >= 90) n++;
    if (!since.has("cores") || !el.isConnected) return;
    since.set("cores", Math.min(since.get("cores"), Date.now() - n * last.interval * 1000));
    panel.update(find() ?? vm, true);
  }
  const panel = { el, update(vm, reached) {
    const now = Date.now(), on = vm.status === "running" && reached, all = on && !(now / 1000 - vm.started < STARTS) ? found(vm) : [];
    for (const k of since.keys()) if (!all.some(([x]) => x === k)) since.delete(k);
    for (const [k, say] of all) {
      if (!since.has(k)) since.set(k, now);
      if (k === "cores" && !asked) past(vm).catch(() => {});
      if (now - since.get(k) >= LASTS) { until.set(k, now + STAYS); if (!said.has(k)) said.set(k, say); }
    }
    for (const [k, t] of until) if (!on || t < now) { until.delete(k); said.delete(k); }
    // The figure is the one of when it was seen: one that moves all the time cannot be read.
    if (key === [...said.keys()].join()) return;
    key = [...said.keys()].join();
    redraw(el, [...said].map(([k, say]) => { const [text, act] = say(find() ?? vm); return h("li", { "data-key": k }, h("p", {}, text), act && h("div", { class: "line" }, act)); }));
  } };
  return panel;
}
