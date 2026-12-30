// The catalogue: machines for whoever does not know about them, who says yes, and until when each one is kept.

import { api, ask, attempt, btn, changed, date, ended, field, h, head, mib, openDialog, plural, redraw, select, state } from "./lib.js";
import { unlessChanged } from "./together.js";
import { menuButton, table } from "./widgets.js";
import { can, everywhere } from "./users.js";
import { readProjects } from "./projects.js";
import { networkNames } from "./networks.js";
import { readyStorage } from "./storage.js";

const sizeText = (s) => `${plural(s.cores, "core")}, ${mib(s.memory_mib)} of memory`;
const dayText = (d) => new Date(`${d}T12:00:00Z`).toLocaleDateString("en", { dateStyle: "medium", timeZone: "UTC" });
const money = (n, currency) => { try { return new Intl.NumberFormat("en", { style: "currency", currency }).format(n); } catch { return `${n.toFixed(2)} ${currency}`; } };
/** What the module of the advice cannot count is said, and never shown as zero. */
function priceText(p) {
  if (!p) return "Its cost is not known";
  const { month: m, currency, missing } = p;
  return `About ${money(m.total, currency)} a month, always on and with its disk full${missing?.length ? `. Not counted: ${missing.join("; ")}` : ""}`;
}
const why = (extra = {}) => field("What it is for", "why", { maxlength: 300, autocomplete: "off", ...extra });

/** It may start something, which is waited for, or stay waiting for somebody. */
async function done(N, path, body) {
  const r = await api(`${N.base}${path}`, { method: "POST", body });
  if (r?.task === undefined) return;
  try { await ended(N.base, r.task); } finally { changed(); }
}

// ---- Asking ----

function askFor(N, o, load) {
  const project = o.projects.length > 1 ? select("Project", "project", o.projects.map((p) => [p.tag, p.tag])) : null;
  const size = select("Size", "size", o.sizes.map((s) => [s.name, `${s.name}: ${sizeText(s)}`]), o.sizes[0].name);
  const cost = h("p", { class: "muted", role: "status" }), waits = h("p", { class: "muted" });
  const at = (el, only) => el?.querySelector("select").value ?? only;
  let turn = 0;
  const look = async () => {
    const mine = ++turn, tag = at(project, o.projects[0].tag), p = o.projects.find((x) => x.tag === tag);
    waits.textContent = p.approval ? "Somebody has to approve it first. You see here what they say." : "It is made at once.";
    let text, bad = false;
    try {
      const v = await api(`${N.base}/requests/price`, { method: "POST", body: { offer: o.id, project: tag, size: at(size) } });
      bad = Boolean(v.no_room);
      text = `${plural(v.disk_gib, "GiB", "GiB")} of disk. ${v.no_room ?? priceText(v.price)}`;
    } catch (e) { [text, bad] = [e.message, true]; }
    if (mine !== turn) return;
    cost.className = bad ? "error" : "muted";
    cost.textContent = text;
  };
  openDialog(o.name, [
    h("p", {}, o.about),
    field("Name of the machine", "name", { maxlength: 63, autocomplete: "off", placeholder: "demo-1" }), project, size,
    field("Until", "until", { type: "date", min: o.first, max: o.last, value: o.last }), why({ placeholder: "A demo for the sales team" }),
    o.key && field("Public SSH key", "key", { required: false, autocomplete: "off", placeholder: "ssh-ed25519 AAAA…" }),
    cost, waits,
    h("p", { class: "muted" }, `That day at ${o.hour} (${o.zone}) its system is asked to shut down, and then it does not start until it has more time. It is not deleted. You are told in this page beforehand.`),
  ], "Ask for it", async (f) => {
    const tag = f.get("project") ?? o.projects[0].tag;
    try { await done(N, "/requests", { offer: o.id, project: tag, size: f.get("size"), name: f.get("name").trim(), until: f.get("until"), why: f.get("why"), key: f.get("key")?.trim() || null }); } finally { await load(); }
  }, { wide: true });
  [project, size].forEach((el) => el?.addEventListener("change", look));
  look();
}

export function keepLonger(N, e, load) {
  const t = new Date(`${e.end.date}T12:00:00Z`);
  t.setUTCDate(t.getUTCDate() + 1);
  const tomorrow = new Date(Date.now() + 86400000).toISOString().slice(0, 10), next = t.toISOString().slice(0, 10), first = next > tomorrow ? next : tomorrow;
  openDialog(`Keep ${e.name} longer`, [
    h("p", {}, e.end.ended ? `Its time ended on ${e.end.text}. It can start again once it has another day.` : `Its last day is ${dayText(e.end.date)}.`),
    field("Until", "until", { type: "date", min: first, max: e.last ?? "", value: e.last && e.last > first ? e.last : first }), why({ placeholder: "The demo was put off" }),
    h("p", { class: "muted" }, e.approval ? "Somebody has to approve it." : "It counts at once."),
  ], "Ask for more time", async (f) => { await api(`${N.base}/requests/longer`, { method: "POST", body: { vm: e.vm, until: f.get("until"), why: f.get("why") } }); await load(); });
}

// ---- Deciding ----

function approve(N, r, load) {
  openDialog(r.kind === "longer" ? `Give ${r.name} more time` : `Approve ${r.name}`, [
    h("p", {}, `${r.by} asks for it in ${r.project}: ${r.why}`),
    r.kind === "machine" && h("p", {}, `${r.offer}, ${r.size.name}: ${sizeText(r.size)}${r.disk_gib === null ? "" : `, ${r.disk_gib} GiB of disk`}. ${priceText(r.price)}.`),
    r.has?.length > 0 && h("p", {}, `They already have here: ${r.has.join(", ")}.`),
    field("Until", "until", { type: "date", max: r.until, value: r.until }),
    h("p", { class: "muted" }, "It may be an earlier day than the one they asked for."),
  ], "Approve", async (f) => { try { await done(N, `/requests/${r.id}/approve`, { until: f.get("until") === r.until ? null : f.get("until") }); } finally { await load(); } });
}
const refuse = (N, r, load) => openDialog(`Refuse ${r.name}`, [field("Why", "why", { maxlength: 300, autocomplete: "off" }), h("p", { class: "muted" }, `${r.by} reads it.`)], "Refuse",
  async (f) => { await api(`${N.base}/requests/${r.id}/refuse`, { method: "POST", body: { why: f.get("why") } }); await load(); }, { danger: true });

function stageOf(r) {
  const s = r.stage;
  switch (s.state) {
    case "waiting": return ["busy", "Waiting", r.decide ? "For you" : r.waits_for?.length ? `For ${r.waits_for.join(" or ")}` : "Nobody can approve it: tell an administrator"];
    case "making": return ["busy", "Being made", s.by && `Approved by ${s.by}`];
    case "done": return ["running", r.kind === "longer" ? "It has more time" : "Ready", [s.by && `Approved by ${s.by}`, r.machine === null && "The machine is not here any more"].filter(Boolean).join(". ")];
    case "refused": return ["failed", "Refused", `${s.by}: ${s.why}`];
    case "lapsed": return ["stopped", "Lapsed", s.why];
    case "failed": return ["failed", "Not made", s.why];
    default: return ["warn", s.state, s.why];
  }
}

// ---- Writing the catalogue ----

async function editOffer(N, o, load) {
  const [projects, nets] = await Promise.all([readProjects(), networkNames(N), readyStorage(N)]);
  const templates = N.vms.filter((v) => v.template);
  const keep = unlessChanged(o?.revision, async () => (await api(`${N.base}/catalogue`)).offers.find((x) => x.id === o.id)?.revision);
  if (!templates.length) throw new Error("There is no template yet. Prepare a machine, shut it down and turn it into one from its menu");
  if (!projects.length) throw new Error("There is no project yet. A project is a tag with limits, and is made in Users, Roles and groups");
  const sizes = h("div", { class: "fields inner" }), places = h("div", { class: "fields inner" });
  // One has to stay.
  const only = () => [...sizes.children].forEach((r) => { r.lastChild.hidden = sizes.children.length < 2; });
  const addSize = (s) => {
    if (sizes.children.length >= 6) return;
    const row = h("div", { class: "fields inner" }, field("Size", "size", { maxlength: 30, value: s?.name ?? "", placeholder: "Small" }), field("Processor", "cores", { type: "number", min: 1, value: s?.cores ?? 1 }, "cores"),
      field("Memory", "memory", { type: "number", min: 0, step: "any", value: (s?.memory_mib ?? 1024) / 1024 }, "GiB"), h("div", { class: "line" }, btn("Remove this size", () => { row.remove(); only(); }, "plain")));
    sizes.append(row);
    only();
  };
  (o?.sizes ?? [undefined]).forEach(addSize);
  // The names of what is not here any more stay to be seen: nothing changes by opening this.
  const withOld = (list, v) => (v && !list.some(([x]) => x === v) ? [...list, [v, `${v} (not available)`]] : list);
  for (const tag of new Set([...projects.map((p) => p.tag), ...Object.keys(o?.places ?? {})])) {
    const p = o?.places[tag];
    const more = h("div", { class: "fields inner", hidden: !p },
      select("Network", `net:${tag}`, withOld([["", "Without a network"], ...nets.map((n) => [n, n])], p?.network), p ? p.network ?? "" : nets[0] ?? ""),
      select("Disks in", `loc:${tag}`, withOld([["", "The data folder"], ...N.storage.filter((l) => l.name).map((l) => [l.name, l.name])], p?.location), p?.location ?? ""),
      select("Each request", `yes:${tag}`, [["yes", "Waits for somebody to approve it"], ["", "Is made at once if it fits in the limits"]], !p || p.approval ? "yes" : ""));
    places.append(h("label", { class: "check" }, h("input", { type: "checkbox", name: "project", value: tag, checked: Boolean(p), onchange: (e) => { more.hidden = !e.target.checked; } }), tag), more);
  }
  openDialog(o ? `Change ${o.name}` : "New card", [
    field("Name", "name", { maxlength: 60, autocomplete: "off", value: o?.name ?? "", placeholder: "Web server" }),
    field("What it is", "about", { maxlength: 200, autocomplete: "off", value: o?.about ?? "", placeholder: "Debian with nginx" }),
    select("Template", "template", templates.map((v) => [v.id, `${v.settings.name} (${v.id})`]), templates.some((v) => v.id === o?.template.id) ? o.template.id : templates[0].id),
    h("h3", {}, "Sizes"), sizes, h("div", { class: "line" }, btn("Another size", () => addSize(), "plain")),
    field("For at most", "days", { type: "number", min: 1, max: 3660, value: o?.days ?? 30 }, "days"),
    field("Time zone", "zone", { autocomplete: "off", value: o?.zone ?? Intl.DateTimeFormat().resolvedOptions().timeZone ?? "UTC" }),
    h("h3", {}, "Projects that see it"), places,
    h("p", { class: "muted" }, "What a machine gets comes from here and never from whoever asks: its template, its size, its network and the place of its disks. People need a role with the permission to ask, over the tag of the project."),
  ], o ? "Save" : "Add it", async (f) => {
    const [names, cores, memory] = ["size", "cores", "memory"].map((k) => f.getAll(k)), chosen = f.getAll("project");
    if (!chosen.length) throw new Error("Choose at least one project");
    const name = f.get("name").trim();
    const id = o?.id ?? newId(name, (await api(`${N.base}/catalogue`)).offers.map((x) => x.id));
    await keep((q) => api(`${N.base}/catalogue/${encodeURIComponent(id)}${q}`, { method: "PUT", body: {
      name, about: f.get("about").trim(), template: Number(f.get("template")), days: Number(f.get("days")), zone: f.get("zone").trim(),
      sizes: names.map((n, i) => ({ name: n.trim(), cores: Number(cores[i]), memory_mib: Math.round(Number(memory[i]) * 1024) })),
      projects: Object.fromEntries(chosen.map((t) => [t, { network: f.get(`net:${t}`) || null, location: f.get(`loc:${t}`) || null, approval: f.get(`yes:${t}`) === "yes" }])),
    } }));
    await load();
  }, { wide: true });
}
/** From its name, one that no other card has. */
function newId(name, taken) {
  const base = name.toLowerCase().normalize("NFD").replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 34) || "card";
  for (let i = 1; ; i++) { const id = i === 1 ? base : `${base}-${i}`; if (!taken.includes(id)) return id; }
}

// ---- The page ----

export async function loadRequests(N) { N.asked = await api(`${N.base}/requests`).catch(() => N.asked ?? null); }
export function requestSigns(N) {
  const n = N.asked?.requests.filter((r) => r.decide).length ?? 0;
  const over = N.asked?.ends.filter((e) => e.longer && !e.end.ended && !e.end.paused && e.end.at !== null && e.end.at * 1000 - Date.now() < 7 * 86400000) ?? [];
  return [n > 0 && { key: "/requests:decide", level: "note", title: `${plural(n, "request")} waiting for you`, detail: "Somebody asks for a machine, or to keep one longer" },
    ...over.map((e) => ({ key: `/requests:${e.vm}`, level: "note", title: `The time of ${e.name} ends on ${e.end.text}`, detail: "Then it is shut down, and it does not start until it has more time" }))].filter(Boolean);
}

export function requestsPage(N) {
  const wrong = h("p", { class: "alert-text error", role: "alert", hidden: true }), tools = h("span"), asks = can("operator", "vm-ask"), rules = everywhere("administrator");
  let requests = [], ends = [], at = 0;
  const cards = h("ul", { class: "offers" });
  let drawn = "";
  function drawCards(offers) {
    const now = JSON.stringify(offers);
    if (now === drawn) return;
    drawn = now;
    redraw(cards, offers.length ? offers.map((o) => h("li", { "data-key": o.id },
      h("div", { class: "grow" }, h("h3", {}, o.name), h("p", {}, o.about),
        h("p", { class: "muted" }, `${o.sizes.map((s) => `${s.name}: ${sizeText(s)}`).join(". ")}. For up to ${plural(o.days, "day")}.`),
        rules && h("p", { class: "muted" }, `From the template ${o.template.name}, for ${Object.keys(o.places).join(", ")}`), o.wrong && h("p", { class: "error" }, o.wrong)),
      h("div", { class: "line" }, asks && btn("Ask for one…", () => askFor(N, o, load), "primary", { why: o.wrong ? "It gives nothing now" : !o.projects.length && "It is for no project of yours" }),
        rules && menuButton(() => [{ label: "Change…", icon: "edit", run: () => attempt(editOffer(N, o, load)) }, null,
          { label: "Remove…", icon: "trash", danger: true, run: () => ask(`Remove ${o.name}`, "The machines that came from it stay, each one with its last day. What was asked for and is waiting cannot be approved.", "Remove", async () => { await api(`${N.base}/catalogue/${encodeURIComponent(o.id)}`, { method: "DELETE" }); await load(); }) }], `Actions for ${o.name}`))))
      : [h("li", {}, h("p", { class: "muted" }, rules ? "The catalogue is empty. A card gives a whole machine to somebody who only has to choose it: you decide its template, its sizes and for which projects." : "There is nothing in the catalogue for you yet"))]);
  }
  const menu = (r) => [
    r.decide && { label: "Approve…", icon: "check", run: () => approve(N, r, load) }, r.decide && { label: "Refuse…", icon: "trash", danger: true, run: () => refuse(N, r, load) },
    r.mine && r.stage.state === "waiting" && { label: "Take it back", icon: "past", run: () => attempt(api(`${N.base}/requests/${r.id}`, { method: "DELETE" }).then(load)) },
    r.machine != null && { label: "Open the machine", icon: "open", run: () => { location.hash = `${N.link}/vm/${r.machine}`; } },
  ].filter(Boolean);
  const asked = table({
    label: "Requests", id: (r) => r.id, sort: "asked", name: (r) => r.name, menu,
    columns: [
      { id: "name", label: "What", value: (r) => r.name, sig: (r) => JSON.stringify([r.name, r.offer, r.until, r.why, r.price]), cell: (r) => h("div", { class: "alert-text" }, r.kind === "longer" ? `More time for ${r.name}` : r.name,
        h("small", {}, [r.kind === "machine" && `${r.offer}, ${r.size.name}`, `until ${dayText(r.until)}`].filter(Boolean).join(", ")), h("small", {}, r.why)) },
      { id: "state", label: "State", value: (r) => stageOf(r)[1], sig: (r) => stageOf(r).join(), cell: (r) => { const [k, t, more] = stageOf(r); return h("div", { class: "alert-text tight" }, state(k, t), more && h("small", {}, more)); } },
      { id: "by", label: "By", value: (r) => r.by, hide: "narrow" }, { id: "project", label: "Project", value: (r) => r.project, hide: "narrow" },
      { id: "asked", label: "Asked", value: (r) => -r.asked, hide: "medium", sig: (r) => r.asked, cell: (r) => h("span", { class: "num" }, date(r.asked)) },
      { id: "more", label: "", value: () => 0, sig: (r) => JSON.stringify(menu(r).map((x) => x.label)), cell: (r) => (menu(r).length ? menuButton(() => menu(requests.find((x) => x.id === r.id) ?? r), `Actions for ${r.name}`) : "") },
    ],
    empty: () => h("p", {}, "Nobody has asked for anything"),
  });
  const kept = table({
    label: "Machines with a last day", id: (e) => String(e.vm), sort: "day", name: (e) => e.name,
    columns: [
      { id: "name", label: "Machine", value: (e) => e.name, cell: (e) => h("a", { href: `${N.link}/vm/${e.vm}` }, e.name) },
      { id: "project", label: "Project", value: (e) => e.project, hide: "narrow" },
      { id: "day", label: "Until", value: (e) => e.end.at ?? 0, sig: (e) => JSON.stringify(e.end), cell: (e) => h("div", { class: "alert-text tight" }, e.end.text, e.end.paused ? h("small", {}, "An administrator paused it: it is not shut down") : e.end.ended && h("small", { class: "error" }, "Its time has ended")) },
      { id: "more", label: "", value: () => 0, sig: (e) => String(e.longer), cell: (e) => (e.longer ? btn("Keep it longer…", () => keepLonger(N, ends.find((x) => x.vm === e.vm) ?? e, load), "plain") : "") },
    ],
    empty: () => h("p", {}, "None"),
  });
  const last = h("section", { hidden: true }, h("div", { class: "bar" }, h("h2", {}, "Machines with a last day")), kept.el);
  async function load() {
    at = Date.now();
    try {
      const [c, r] = await Promise.all([api(`${N.base}/catalogue`), api(`${N.base}/requests`)]);
      N.asked = r;
      [requests, ends, wrong.hidden] = [r.requests, r.ends, true];
      drawCards(c.offers); asked.set(requests); kept.set(ends);
      last.hidden = !ends.length;
    } catch (e) { [wrong.hidden, wrong.textContent] = [false, e.message]; }
  }
  redraw(tools, [rules ? btn("New card…", () => attempt(editOffer(N, null, load))) : ""]);
  return { el: [head("Catalogue", h("p", { class: "muted" }, "Machines that are already prepared, for as long as they are needed"), tools), wrong, cards, h("div", { class: "bar" }, h("h2", {}, "Requests")), asked.el, last],
    async update() { if (Date.now() - at > 8000) await load(); } };
}
