// What goes by the card of one machine, to a file that deletes itself.

import { api, ask, attempt, btn, bytes, date, field, h, openDialog, select, state } from "./lib.js";
import { table } from "./widgets.js";

const EVERY = 2000;
const END = { time: "Its time ended", size: "It got to its size", asked: "Stopped", off: "The machine was switched off" };

export function captures(S) {
  let timer = null, asked = 0;
  const url = `${S.base}/networks/captures`, at = (c) => `${url}/${encodeURIComponent(c.id)}`;
  const name = (c) => S.vms.find((v) => v.id === c.machine)?.settings.name ?? `Machine ${c.machine}`;
  const minutes = (c) => Math.max(1, Math.round((c.until - Date.now() / 1000) / 60));
  const actions = (c) => h("span", { class: "line" },
    c.state === "running" && btn("Stop", () => attempt(api(`${at(c)}/stop`, { method: "POST" }).then(look)), "plain"),
    c.state === "ready" && h("a", { class: "btn plain", href: `/api${at(c)}`, download: "" }, "Download"),
    c.state !== "running" && btn("Delete…", () => ask("Delete the capture", "It cannot be brought back.", "Delete", () => api(at(c), { method: "DELETE" }).then(look)), "plain"));
  const list = table({
    label: "Captures", id: (c) => c.id,
    columns: [
      { id: "machine", label: "Machine", value: name },
      { id: "network", label: "Network", hide: "narrow", value: (c) => c.network },
      { id: "what", label: "What", hide: "medium", value: (c) => (c.whole ? "Whole packets" : "Only headers") },
      { id: "by", label: "By", hide: "medium", value: (c) => c.by },
      { id: "began", label: "Began", hide: "narrow", value: (c) => c.began, cell: (c) => h("span", {}, date(c.began)) },
      { id: "state", label: "State", value: (c) => c.state, cell: (c) => (c.state === "running" ? state("running", "Capturing")
        : h("span", {}, c.state === "failed" ? c.error : `${END[c.result.end] ?? "Ended"}, ${bytes(c.result.bytes)}`, " ", h("small", { class: "muted" }, c.state === "ready" && `Deletes itself in ${minutes(c)} min`))) },
      { id: "actions", label: "", value: () => 0, cell: actions },
    ],
    empty: () => h("p", {}, "There are no captures"),
  });
  const note = h("p", { class: "muted", role: "status" }), el = h("div", {}, note, list.el);

  async function look() {
    const mine = ++asked;
    clearTimeout(timer);
    try {
      const all = await api(url);
      if (mine !== asked) return;
      note.textContent = "";
      list.set(all);
      list.el.hidden = !all.length;
      // Until somebody goes to another page.
      if (el.isConnected && all.length) timer = setTimeout(look, all.some((c) => c.state === "running") ? EVERY : 30000);
    } catch (e) {
      if (mine !== asked) return;
      note.textContent = e.message;
      list.el.hidden = true;
    }
  }

  const cards = () => S.vms.filter((v) => v.status !== "stopped").flatMap((v) => v.settings.networks.filter((n) => n.mode === "named").map((n) => [`${v.id} ${n.network}`, `${v.settings.name}, on ${n.network}`]));
  const tool = btn("Capture…", () => {
    const some = cards();
    if (!some.length) return openDialog("Capture the traffic of a machine", h("p", {}, "No machine that is on has a card on a network of Oxhive."), "Close", () => {}, { only: true });
    const warning = h("p", { class: "blind", hidden: true }, "Whole packets can hold passwords and what other people say to the machine. Whoever has the file can read them.");
    const what = select("What to keep", "whole", [["", "Only the headers: who, when and how much"], ["1", "Whole packets"]], "");
    what.addEventListener("change", (e) => { warning.hidden = !e.target.value; });
    openDialog("Capture the traffic of a machine", [
      select("Card", "card", some, some[0][0]), what, warning,
      field("For at most", "seconds", { type: "number", min: 1, max: 300, value: 60 }, "seconds"),
      field("Up to", "mib", { type: "number", min: 1, max: 100, value: 20 }, "MiB"),
      h("p", { class: "muted" }, "If a lot goes by that card, it goes slower while it is captured: up to 30 % in a busy test machine, and not measured on a real one."),
      h("p", { class: "muted" }, "Who starts it and who downloads it is written in the audit log. The file deletes itself after an hour."),
    ], "Start", async (f) => {
      const [machine, network] = f.get("card").split(" ");
      await api(url, { method: "POST", body: { machine: Number(machine), network, seconds: Number(f.get("seconds")), mib: Number(f.get("mib")), whole: Boolean(f.get("whole")) } });
      look();
    });
  });
  return { el, tool, look };
}
