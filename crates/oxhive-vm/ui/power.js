// Restart or switch off the node, after seeing what goes with it.

import { api, attempt, h, openDialog, plural } from "./lib.js";
import { everywhere, limitTo, me } from "./users.js";
import { onLinux } from "./steps.js";
import { secondStep } from "./passkeys.js";

const names = (l) => { const n = l.slice(0, 6).map((m) => String(m.name)).join(", "); return l.length > 6 ? `${n} and ${l.length - 6} more` : n; };

export async function powerNode(N, how) {
  const off = how === "off", second = secondStep(me()), name = N.node?.name ?? "this node";
  const v = await api(`${N.base}/setup/power`).catch((e) => { throw N.base && e.status === 404 ? new Error("That node runs an older version, which cannot be told from here") : e; });
  const machines = Array.isArray(v.machines) ? v.machines : [], tasks = Array.isArray(v.tasks) ? v.tasks.map(String) : [];
  const go = machines.filter((m) => m.protected), stay = machines.filter((m) => !m.protected);
  const back = new Set(N.vms.filter((x) => x.settings.autostart).map((x) => x.id)), alone = stay.filter((m) => !back.has(m.id));
  const check = (field, text) => h("label", { class: "check" }, h("input", { type: "checkbox", name: field, required: true }), h("span", {}, text));
  openDialog(`${off ? "Switch off" : "Restart"} ${name}`, [
    h("p", {}, off ? "Afterwards nobody can switch it on from here: that takes its button, or the remote card of the computer." : "This page comes back when the node does, usually in some minutes."),
    stay.length > 0 && h("p", {}, h("strong", {}, plural(stay.length, "machine")), ` ${stay.length === 1 ? "shuts" : "shut"} down first, in order: ${names(stay)}. One that does not end in 90 seconds is cut off.`),
    alone.length > 0 && h("p", { class: "alert-text" }, `Nobody starts these again with the node: ${names(alone)}. For that, choose Together with the node in Automatic start, in the settings of each one.`),
    go.length > 0 && h("p", {}, h("strong", {}, plural(go.length, "protected machine")), ` shut down here and start on another node, if one can take them: ${names(go)}.`),
    !machines.length && h("p", {}, "No machine is on."),
    typeof v.cluster === "string" && [h("p", {}, `${v.cluster}.`), check("alone", "Do it although the cluster is left like that")],
    tasks.length > 0 && [h("p", {}, `This is half done, and would be cut: ${tasks.join(", ")}.`), check("anyway", "It does not matter")],
    second.fields,
  ], off ? "Switch off" : "Restart", async (f) => {
    const proof = await second.prove(f);
    await api(`${N.base}/setup/power`, { method: "POST", body: { how, anyway: f.has("anyway"), proof } });
  }, { danger: true });
}

/** For the menu of a node. Only an administrator of all of it. */
export const powerActions = (N) => (onLinux(N) && limitTo(N.limit, () => everywhere("administrator"))
  ? [{ label: "Restart the node…", icon: "reset", run: () => attempt(powerNode(N, "restart")) }, { label: "Switch off the node…", icon: "power", danger: true, run: () => attempt(powerNode(N, "off")) }] : []);
