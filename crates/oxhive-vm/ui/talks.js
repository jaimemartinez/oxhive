// Who talks to whom on the networks of the node, while somebody looks.

import { api, btn, bytes, h, plural } from "./lib.js";
import { table } from "./widgets.js";
import { placeOf } from "./machines.js";
import { guests } from "./users.js";

const EVERY = 5000;

export function conversations(S) {
  let last = new Map(), timer = null, on = false;
  const key = (t) => [t.network, t.from.ip, t.to.ip, t.service].join(" ");

  const machine = (e) => (e.vm?.startsWith("vm-") ? guests(S).find((v) => `vm-${v.id}` === e.vm) : null);
  const name = (e) => machine(e)?.settings.name ?? e.name ?? (e.node ? "" : e.vm ?? "");
  const text = (e) => [name(e), e.node && (name(e) ? `on ${e.node}` : `node ${e.node}`), e.ip].filter(Boolean).join(" ");
  const cell = (e) => {
    const v = machine(e), who = v ? h("a", { href: placeOf(v.id, S) }, v.settings.name) : e.node && !name(e) ? `Node ${e.node}` : [name(e), e.node].filter(Boolean).join(" on ");
    // One of IPv6 would be wider than a phone.
    const ip = e.ip.split(/(?<=:)/).flatMap((p) => [p, h("wbr")]);
    return who ? h("span", {}, who, " ", h("small", { class: "num" }, ip)) : h("span", { class: "num" }, ip);
  };
  const list = table({
    label: "Conversations", id: key,
    columns: [
      { id: "from", label: "From", value: (t) => text(t.from), cell: (t) => cell(t.from) },
      { id: "to", label: "To", value: (t) => text(t.to), cell: (t) => cell(t.to) },
      { id: "service", label: "Service", value: (t) => t.service },
      { id: "network", label: "Network", hide: "medium", value: (t) => t.network ?? "" },
      { id: "sent", label: "Sent", num: true, hide: "narrow", value: (t) => t.sent, cell: (t) => h("span", {}, bytes(t.sent)) },
      { id: "received", label: "Received", num: true, hide: "narrow", value: (t) => t.received, cell: (t) => h("span", {}, bytes(t.received)) },
      { id: "rate", label: "Now", num: true, value: (t) => t.rate ?? -1, cell: (t) => h("span", {}, t.rate === undefined ? "" : `${bytes(t.rate)}/s`) },
    ],
    empty: () => h("p", {}, "Nobody has said anything yet"),
  });
  const note = h("p", { class: "muted" });
  const box = h("div", { hidden: true }, note, list.el);
  const el = h("div", {}, box);

  const about = "It is only counted while this is open, and only what the rules let through. What is said is not read.";
  async function look() {
    if (!on) return;
    // Somebody went to another page.
    if (!el.isConnected) return stop();
    try {
      const a = await api(`${S.base}/networks/talks`), now = Date.now(), seen = new Map();
      if (!on) return;
      for (const t of a.talks) {
        const total = t.sent + t.received, before = last.get(key(t));
        if (before && total >= before.total) t.rate = (total - before.total) * 1000 / (now - before.now);
        seen.set(key(t), { total, now });
      }
      last = seen;
      list.set(a.talks);
      list.el.hidden = false;
      note.textContent = [about, a.full && "There are more than can be counted at once, so some are missing.", a.more && `${plural(a.more, "conversation")} that carried less ${a.more === 1 ? "is" : "are"} not shown.`].filter(Boolean).join(" ");
    } catch (e) {
      note.textContent = e.message;
      // An empty list would say that nobody talks.
      list.el.hidden = true;
    }
    if (on) timer = setTimeout(look, EVERY);
  }
  function stop() {
    on = false;
    clearTimeout(timer);
    last = new Map();
    box.hidden = true;
    tool.textContent = "Show them";
  }
  const tool = btn("Show them", () => {
    if (on) return stop();
    on = true;
    note.textContent = about;
    list.set([]);
    list.el.hidden = true;
    box.hidden = false;
    tool.textContent = "Stop";
    look();
  });
  return { el, tool };
}
