// Images that the node downloads by itself from their address: the dialog, and those under way.

import { api, ask, attempt, btn, bytes, field, h, icon, openDialog, pct, say } from "./lib.js";
import { unlessChanged } from "./together.js";
import { everywhere } from "./users.js";
import { meter, table } from "./widgets.js";

const may = () => everywhere("administrator", "images-manage");
const at = (S, name, more = "") => `${S.base}/downloads/${encodeURIComponent(name)}${more}`;
const host = (url) => { try { return new URL(url).host; } catch { return ""; } };
const isDisc = (name) => name.toLowerCase().endsWith(".iso");

/** Whether what is inside was checked, for the lists of images. */
export const checkedAs = (d) => (!d ? "" : d.sum ? "Published sum" : "Not checked");
/** Where there is no room for that column, only the bad news. */
export const unchecked = (d) => d && !d.sum && h("small", { class: "only-narrow muted" }, "Not checked");

const STATES = {
  queued: () => "Waiting for its turn",
  downloading: (d) => (d.size ? `${pct((d.done / d.size) * 100)} of ${bytes(d.size)}` : bytes(d.done)),
  waiting: (d) => `${d.problem ?? "It was cut"}. Trying again by itself`,
  checking: (d) => (d.size ? `Checking, ${pct((d.done / d.size) * 100)}` : "Checking"),
  stopped: (d) => d.problem ?? "Stopped",
};

/** Asks for an address, says what is there and downloads it. `after` is called once it has begun. */
export function downloadDialog(S, after) {
  let seen = null, allowed = null;
  const found = h("div", { class: "fields inner", role: "status" });
  const address = field("Address", "url", { type: "url", placeholder: "https://example.com/system.iso", maxlength: 2000, autocomplete: "off", spellcheck: "false", oninput: () => { if (seen) { seen = null; found.replaceChildren(); ok.textContent = "Look"; } } });
  const { ok, form, error } = openDialog("Download an image", [address, found], "Look", async (f) => {
    if (!seen) { await look(f.get("url").trim()); throw new Error(""); }
    const sum = f.get("sum")?.trim(), way = f.get("way") ?? "own";
    await api(`${S.base}/downloads`, { method: "POST", body: { url: seen.url, name: f.get("name").trim(), ...(way === "found" ? { sums: seen.sums } : way === "none" ? { unchecked: true } : /^https:/.test(sum) ? { sums: sum } : { sum }) } });
    after();
  }, { wide: true });

  async function look(url) {
    found.replaceChildren(h("p", { class: "muted" }, "Looking at what is there…"));
    let a;
    try { a = await api(`${S.base}/downloads/look`, { method: "POST", body: { url } }); } catch (e) { found.replaceChildren(); throw e; }
    if (a.inside) { found.replaceChildren(...inside(a.inside, a.never)); return; }
    seen = { ...a, url };
    draw();
  }

  function inside(place, itself) {
    const never = itself || allowed === place, able = everywhere("administrator") && !S.base;
    return [h("p", {}, never ? `${place} is this node itself, or an address that is never asked.` : `${place} is not a public address: it is inside your network.`),
      !never && h("p", { class: "muted" }, able ? "Whoever manages images here could then ask that server for things through this node. Only that name and port are allowed, and it stays in the audit log."
        : S.base ? "An administrator can allow it on the page of that node." : "An administrator of everything can allow it."),
      !never && able && h("div", { class: "line" }, btn("Allow it and look again", async (e) => {
        const b = e.currentTarget;
        b.disabled = true;
        error.textContent = "";
        try {
          const now = await api("/downloads");
          await unlessChanged(now.revision, () => {})((q) => api(`/downloads/inside${q}`, { method: "PUT", body: { places: [...new Set([...now.inside, place])] } }));
          allowed = place;
          await look(form.elements.url.value.trim());
        } catch (x) { error.textContent = x.message; }
        b.disabled = false;
      }))].filter(Boolean);
  }

  function draw() {
    const s = seen, ways = [s.sums && ["found", `Its published sum, from ${host(s.sums)}`], ["own", "A sum that I give"], s.encrypted && ["none", "Do not check it"]].filter(Boolean);
    const way = h("select", { name: "way", onchange: () => sync() }, ways.map(([v, t]) => h("option", { value: v }, t)));
    const sum = field("SHA-256 or SHA-512", "sum", { maxlength: 2000, autocomplete: "off", spellcheck: "false", placeholder: "The sum, or the https:// address of the list that has it" });
    const why = h("p", { class: "muted" });
    const sync = () => {
      const own = way.value === "own";
      sum.hidden = !own;
      sum.querySelector("input").disabled = !own;
      why.textContent = way.value === "found" ? (host(s.sums) === host(s.url) ? "It comes from the same server: it proves that the file arrived whole, not that the server is who it should be." : "")
        : own ? (s.encrypted ? "It is published by whoever makes the image, usually beside it." : `${host(s.url)} is asked without encryption, so the sum has to come from another place.`)
          : "A damaged file, or one changed on its server, would not be noticed.";
    };
    sync();
    const short = s.size && s.size > s.free;
    found.replaceChildren(...[
      field("Name on this node", "name", { value: s.name, maxlength: 128, autocomplete: "off", title: "It ends in .iso for a disc, or in .qcow2, .img, .raw, .vmdk, .vdi, .vhd, .vhdx or .ova for a disk" }),
      h("p", { class: short ? "error" : "muted" }, [s.size ? bytes(s.size) : "Its server does not say how large it is", `from ${s.host}`, short ? `it does not fit: ${bytes(s.free)} can be used here, and 1 GiB is always left free` : `${bytes(s.free)} can be used here`, !s.resumes && "after a cut it would begin again"].filter(Boolean).join(", ")),
      h("label", {}, h("span", {}, "Check it with"), h("span", { class: "control" }, way)), sum, why,
    ]);
    ok.textContent = "Download";
    found.querySelector("input").focus();
  }
}

/** The button, and the downloads that are not finished. `ready` is called when one is. */
export function downloads(S, ready, mine) {
  let items = [], able = may();
  const pick = btn([icon("save"), "From an address…"], () => downloadDialog(S, () => attempt(update())), "", { hidden: !able });
  const forget = async (d) => { await api(at(S, d.name), { method: "DELETE" }); await update(); };
  const remove = (d) => (d.done > 2 ** 27 ? ask(`Remove ${d.name}`, `What was downloaded, ${bytes(d.done)}, is deleted.`, "Remove", () => forget(d)) : attempt(forget(d)));
  const list = table({
    label: "Downloads", id: (d) => d.name, sort: "name",
    columns: [
      { id: "name", label: "Downloading", value: (d) => d.name, cell: (d) => [h("span", { class: "name", title: d.name }, d.name), h("small", { class: "muted" }, ` from ${host(d.url)}`)] },
      { id: "state", label: "State", value: (d) => STATES[d.state]?.(d) ?? d.state, cell: (d) => (d.size && ["downloading", "checking"].includes(d.state)
        ? h("span", { class: "use" }, STATES[d.state](d), meter((d.done / d.size) * 100, true)) : h("div", { class: `alert-text${d.state === "stopped" ? " error" : ""}` }, STATES[d.state]?.(d) ?? d.state)) },
      { id: "act", label: "", value: () => 0, sig: (d) => `${d.state === "stopped"} ${d.done > 0}`, cell: (d) => [
        d.state === "stopped" && btn(d.done ? "Go on" : "Try again", (e) => { const b = e.currentTarget; attempt(api(at(S, d.name, "/resume"), { method: "POST" }).then(update).then(() => say(b, d.done ? "It goes on" : "It begins again"))); }, "plain"),
        btn(d.state === "stopped" ? "Remove" : "Cancel", () => remove(items.find((x) => x.name === d.name) ?? d), "plain")] },
    ],
    empty: () => "",
  });
  list.el.hidden = true;
  async function update() {
    if (!able) return;
    let now;
    // One with an older Oxhive does not have it.
    try { now = await api(`${S.base}/downloads`); } catch (e) { if (e.status === 404 || e.status === 403) { able = false; pick.hidden = true; return; } throw e; }
    const before = items;
    items = now.items.filter((d) => mine(d.name));
    const going = items.filter((d) => d.state !== "ready");
    list.el.hidden = !going.length;
    list.set(going);
    if (items.some((d) => d.state === "ready" && before.find((b) => b.name === d.name)?.state !== "ready")) await ready();
  }
  return { pick, el: list.el, update, of: (name) => items.find((d) => d.name === name && d.state === "ready") };
}
export const discs = isDisc;
export const disks = (name) => !isDisc(name);
