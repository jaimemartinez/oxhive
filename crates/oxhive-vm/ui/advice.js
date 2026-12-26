// Capacity: when something will run out, what is wasted, what if, and what each machine costs.
// Nothing is done from here without showing first what will be done.

import { api, attempt, btn, bytes, date, field, h, mib, openDialog, plural, run, select, state, svg } from "./lib.js";
import { everywhere } from "./users.js";
import { meter, showMenu, table } from "./widgets.js";

const day = (n) => new Date(n * 864e5).toLocaleDateString("en", { dateStyle: "medium", timeZone: "UTC" });
const enc = encodeURIComponent;
const NONE = "There is no news from the module that gives this";

/** Never fails: without the module there is simply no advice. With `fresh` it looks again before answering. */
export async function loadAdvice(N, fresh = false) {
  try {
    const a = await api(`${N.base}/advice${fresh ? "?fresh=true" : ""}`);
    const d = a?.data;
    if (a?.state === "ok" && !["advice", "resources", "unknown", "dismissed", "problems"].every((k) => Array.isArray(d?.[k]))) throw new Error("its answer is not understood");
    N.advice = a;
  } catch (e) {
    // A node of before this has none.
    N.advice = [403, 404].includes(e.status) ? { state: "absent" } : { state: "error", message: e.message };
  }
}

/** What the first screen says of this: what will stop working, and in one line what could be saved. */
export function adviceSigns(N) {
  if (N.advice?.state !== "ok") return [];
  const act = { label: "See capacity", href: `${N.link}/advice` }, all = N.advice.data.advice, rest = all.filter((a) => !a.needs);
  return [
    ...all.filter((a) => a.needs).slice(0, 2).map((a) => ({ key: `advice:${a.key}`, level: "warn", title: a.title, detail: a.why, act })),
    ...(rest.length ? [{ key: "advice:rest", level: "note", title: rest.length === 1 ? rest[0].title : `${plural(rest.length, "suggestion")} to use this node better`, detail: rest.length === 1 ? rest[0].why : `The first one: ${rest[0].title}`, act }] : []),
  ];
}

// ---- What can be done, saying first what it is ----

const lacks = (role, what) => (everywhere(role, what) ? null : `It needs ${role === "operator" ? "an operator" : "an administrator"} of the whole node`);
const steps = (...list) => h("ol", { class: "steps order" }, list.filter(Boolean).map((s) => h("li", {}, s)));
const checks = (name, items, text) => h("div", { class: "choices" }, items.map((x) => h("label", {}, h("input", { type: "checkbox", name, value: x.id ?? x, checked: true }), h("span", {}, text ? text(x) : x))));
const picked = (f, name) => { const all = f.getAll(name); if (!all.length) throw new Error("Choose at least one"); return all; };
/** All of them are tried, and those that fail are said. */
async function every(list, work) {
  const bad = [];
  for (const x of list) await work(x).catch((e) => bad.push(`${x}: ${e.message}`));
  if (bad.length) throw new Error(bad.join(". "));
}

/** Says which machine it is about: if its number is of another one by now, the server refuses. */
const of = (a, more) => { const q = [more, a.uid && `machine=${enc(a.uid)}`].filter(Boolean).join("&"); return q && `?${q}`; };

const DO = {
  resize: { label: "Change its size…", needs: () => lacks("administrator", "vm-configure"), async run(N, a, after) {
    const url = `${N.base}/vms/${a.vm}`, vm = await api(url + of(a)), on = vm.status !== "stopped", s = vm.settings;
    if (on && vm.status !== "running") throw new Error(`${s.name} is ${vm.status}. It has to be running, so that its system can shut down`);
    openDialog(`Change the size of ${s.name}`, [
      field("Processor", "cores", { type: "number", min: 1, max: 128, value: a.to_cores }, `cores, now ${s.cores}`),
      field("Memory", "memory", { type: "number", min: 64, max: 1048576, value: a.to_memory_mib }, `MiB, now ${s.memory_mib}`),
      on ? steps(`${s.name} is asked to shut down. If it does not within two minutes it stays on, and its new size waits for its next start.`, "It starts again with its new size.") : steps("Its size changes. The machine stays off."),
      on && vm.next && h("p", {}, "Other changes were already waiting for its next start. They are made too."),
      on && h("p", { class: "muted" }, "Whoever uses it is cut off for a moment. The server does it all: this page can be closed. To go back, change it again."),
    ], on ? "Restart and change" : "Change", async (f) => {
      // Somebody may have changed something else meanwhile.
      const now = await api(url + of(a)), body = { ...(now.next ?? now.settings), cores: Number(f.get("cores")), memory_mib: Number(f.get("memory")) };
      await run(`${url}${of(a, "at=next-start")}`, { method: "PUT", body });
      // From here on there is nothing to cancel, so the dialog closes and the task goes on in sight.
      attempt((async () => {
        try {
          if (now.status !== "stopped") await run(`${url}/power/reboot${of(a)}`, { method: "POST" });
        } catch (e) {
          const { status } = await api(url + of(a)).catch(() => ({}));
          throw new Error(status === "stopped" ? `${s.name} is off and did not start: ${e.message}. Its new size is kept` : `${e.message}. Its new size waits for its next start, and it can be forgotten on its page`);
        } finally { after(a.vm); }
      })());
    });
  } },
  shut_down: { label: "Shut down…", needs: () => lacks("operator", "vm-power"), async run(N, a, after) {
    openDialog(`Shut down ${a.name}`, h("p", {}, "The system inside is asked to close. Nothing is deleted, and it can be started again whenever it is needed."), "Shut down", async () => {
      attempt(run(`${N.base}/vms/${a.vm}/power/shutdown${of(a)}`, { method: "POST" }).finally(() => after(a.vm)));
    });
  } },
  remove: { label: "Delete the machine…", needs: () => lacks("administrator", "vm-delete"), async run(N, a, after) {
    const old = a.last_backup, copy = h("input", { type: "checkbox", name: "copy", checked: true });
    const box = openDialog(`Delete ${a.name}`, [
      h("p", {}, "The machine, its disks and its snapshots are deleted. This cannot be undone."),
      h("label", { class: "check" }, copy, h("span", {}, old ? `Make a backup before. The last good one is from ${date(old)}` : "Make a backup before. There is none")),
      h("p", { class: "muted" }, "If the backup fails, or this is closed before it ends, nothing is deleted. The backup stays until you delete it, and it takes space where backups are."),
      field(`Type ${a.name} to confirm`, "confirm", { autocomplete: "off" }),
    ], "Delete permanently", async (f) => {
      if (f.get("confirm") !== a.name) throw new Error("The name does not match");
      const now = await api(`${N.base}/vms/${a.vm}${of(a)}`);
      if (now.settings.name !== a.name || now.status !== "stopped") throw new Error("The machine is not as it was. Look at it before deleting it");
      if (f.get("copy")) await run(`${N.base}/vms/${a.vm}/backups${of(a)}`, { method: "POST" });
      // Whoever cancels meanwhile wants to keep it.
      if (!box.dlg.open) { after(a.vm); return; }
      await run(`${N.base}/vms/${a.vm}${of(a)}`, { method: "DELETE" });
      after();
    }, { danger: true });
  } },
  delete_snapshots: { label: "Delete snapshots…", needs: () => lacks("operator", "vm-snapshot"), async run(N, a, after) {
    openDialog(`Old snapshots of ${a.name}`, [
      h("p", {}, "The machine will not be able to go back to the ones you delete. Its disks stay as they are now."),
      checks("one", a.snapshots.map((s) => ({ id: s.name, ...s })), (s) => [s.name, h("span", { class: "muted" }, ` ${date(s.created)}`)]),
    ], "Delete", async (f) => {
      const names = picked(f, "one"), url = `${N.base}/vms/${a.vm}/snapshots`, now = await api(url + of(a));
      try {
        await every(names, async (s) => {
          const old = a.snapshots.find((x) => x.name === s), is = now.find((x) => x.name === s);
          if (is && is.created !== old.created) throw new Error("this one was made later, with the same name. It was not deleted");
          await run(`${url}/${enc(s)}${of(a)}`, { method: "DELETE" });
        });
      } finally { after(a.vm); }
    }, { danger: true });
  } },
  delete_volumes: { label: "Delete volumes…", needs: () => lacks("administrator", "storage-manage"), async run(N, a, after) {
    openDialog(`Volumes without a machine in ${a.location}`, [
      h("p", {}, "The volumes and what is in them are deleted. They may be the only copy of the disk of a machine. This cannot be undone."), checks("one", a.volumes),
    ], "Delete", async (f) => {
      try { await every(picked(f, "one"), (v) => run(`${N.base}/storage/${enc(a.location)}/unused/${enc(v)}`, { method: "DELETE" })); } finally { after(); }
    }, { danger: true });
  } },
  delete_isos: { label: "Delete images…", needs: () => lacks("administrator", "images-manage"), async run(N, a, after) {
    openDialog("ISO images that nobody uses", [h("p", {}, "To install from them again, they have to be uploaded again."), checks("one", a.names)], "Delete", async (f) => {
      try { await every(picked(f, "one"), (i) => api(`${N.base}/isos/${enc(i)}`, { method: "DELETE" })); } finally { after(); }
    }, { danger: true });
  } },
};

// ---- Advice ----

/** What was used each week and, if it goes on like that, until when. The upper edge is the limit. */
function trend(r) {
  const o = r.outlook, last = r.points.at(-1)?.[0] ?? 0, W = 170, H = 48;
  if (r.points.length < 2) return null;
  const from = r.points[0][0], ends = o.state === "ends", end = Math.max(last + 7, ends ? o.high ?? o.mid + 30 : last + 60);
  const x = (d) => (((Math.min(d, end) - from) / (end - from)) * W).toFixed(1), y = (v) => (H - 1 - Math.min(1, v / r.limit) * (H - 3)).toFixed(1);
  const path = (list, cls) => svg("path", { class: cls, d: list.map(([d, v], i) => `${i ? "L" : "M"}${x(d)} ${y(v)}`).join("") });
  return svg("svg", { class: "trend", viewBox: `0 0 ${W} ${H}`, "aria-hidden": "true" }, path([[from, r.limit], [end, r.limit]], "limit"),
    ...(ends && r.level < r.limit ? [svg("path", { class: "fan", d: `M${x(last)} ${y(r.level)}L${x(o.low)} ${y(r.limit)}L${x(o.high ?? end)} ${y(r.limit)}Z` })] : []), path(r.points, "stroke"));
}

/** Days of history that each thing needs. */
const LATER = [[14, "Which machines are short of processor"], [28, "When the drive, the memory and the processor run out"], [30, "Snapshots and ISO images that nobody uses"], [60, "Machines that nobody uses"], [95, "Machines that are larger than they need, with the end of a quarter in their history"]];

/** The machine of an advice that is no longer true, because it was already done here or elsewhere. */
function outdated(N, { key, action: a }) {
  const [kind, id] = key.split(":"), v = N.vms.find((x) => String(x.id) === id), s = v?.settings;
  if (!N.vms.length || !["large", "small", "silent", "off", "waits"].includes(kind)) return null;
  const same = v && (kind === "waits" ? v.next : a.do === "resize" ? !v.next && s.cores === a.cores && s.memory_mib === a.memory_mib : (v.status === "stopped") === (kind === "off"));
  return same ? null : Number(id);
}

function advicePart(N, show, after) {
  const problems = h("ul", { class: "notes" }), list = h("ul", { class: "advice" }), none = h("p", { class: "calm" });
  const more = h("p", { class: "muted" }), ends = h("div", { class: "ends" }), away = h("details", { class: "source" }), unknown = h("section", {}), soon = h("section", { class: "later" });
  const rows = new Map(), asked = new Set();
  let sig = "";

  const putAway = (a) => openDialog("Put this away", [
    h("p", {}, a.title), h("p", { class: "muted" }, "Nobody will see it again unless it gets clearly worse: a quarter more, or a quarter sooner."),
    field("Why", "reason", { required: null, maxlength: 200, placeholder: "Optional, for the others", autocomplete: "off" }),
  ], "Put away", async (f) => { await run(`${N.base}/advice/${enc(a.key)}/dismiss`, { method: "POST", body: { reason: f.get("reason") } }); after(null, false); });

  function row(a) {
    const act = a.action, d = DO[act.do];
    const go = d ? btn(d.label, () => attempt(d.run(N, act, after)), "", { why: d.needs() })
      : act.path === "/advice/what-if" ? btn(act.label, () => show("what-if")) : h("a", { class: "btn", href: `${N.link}${act.path}` }, act.label);
    const worth = a.worth ? `, worth ${money(a.worth, N.advice.data.currency)} a month` : "";
    return h("li", {}, h("div", { class: "grow" },
      h("h3", {}, a.needs && state("paused", ""), a.title), h("p", {}, a.why), a.wins && h("p", { class: "wins" }, `${a.wins}${worth}`),
      h("details", {}, h("summary", {}, "The figures and the risk"), h("dl", {}, a.figures.map(([k, v]) => h("div", {}, h("dt", {}, k), h("dd", {}, v))),
        h("div", {}, h("dt", {}, "Said since"), h("dd", {}, date(a.since)))), a.risk && h("p", {}, a.risk))),
    h("div", { class: "line" }, btn("Put away…", () => putAway(a), "plain", { why: lacks("operator", "alerts-handle"), "aria-label": `Put away: ${a.title}` }), go));
  }

  function update(d) {
    // It looks by itself only now and then.
    const old = d.advice.map((a) => outdated(N, a)).find((id) => id !== null && !asked.has(`${d.at} ${id}`));
    if (old !== undefined && everywhere("operator")) { asked.add(`${d.at} ${old}`); after(old); }
    const now = JSON.stringify([d.advice, d.resources, d.unknown, d.dismissed, d.problems, d.reading, d.currency, d.since]);
    if (now === sig) return;
    sig = now;
    problems.replaceChildren(...d.problems.map((p) => h("li", {}, p)));
    // Each row is only made again if it changed: what is open stays open.
    const seen = new Set();
    d.advice.forEach((a, i) => {
      seen.add(a.key);
      const s = JSON.stringify(a);
      let r = rows.get(a.key);
      if (r?.s !== s) { const el = row(a), open = r?.el.querySelector("details").open; el.querySelector("details").open = !!open; r?.el.remove(); rows.set(a.key, r = { s, el }); }
      if (list.children[i] !== r.el) list.insertBefore(r.el, list.children[i] ?? null);
    });
    for (const [k, r] of rows) if (!seen.has(k)) { r.el.remove(); rows.delete(k); }
    none.hidden = d.advice.length > 0;
    // With little history, silence does not mean that all is well.
    const today = Math.floor(Date.now() / 864e5), since = d.since ?? today, later = LATER.filter(([n]) => since + n > today);
    none.textContent = d.reading ? "Nothing yet. The history is still being read." : !d.at ? "Nothing was read yet." : later.length ? "Nothing to say for now. This node has little history, and most advice needs more." : "Nothing needs to be done.";
    soon.hidden = !later.length;
    soon.replaceChildren(h("h2", {}, "What it will say, and from when"), h("dl", {}, later.map(([n, what]) => h("div", {}, h("dt", {}, day(since + n)), h("dd", {}, what)))),
      h("p", { class: "muted" }, "\"What if\" and the costs do not have to wait."));
    more.hidden = !d.more;
    more.textContent = `And ${plural(d.more, "more thing", "more things")} that matter less. They are in the spreadsheet.`;
    ends.replaceChildren(...d.resources.map((r) => {
      const amount = (v) => (r.unit === "bytes" ? bytes(v) : `${Math.round(v)}%`);
      const alarm = r.outlook.state === "ends";
      return h("div", {}, h("div", { class: "grow" }, h("h3", {}, r.name), h("p", { class: alarm ? "" : "muted" }, r.text)),
        r.points.length > 0 && h("span", { class: "use" }, h("span", {}, r.unit === "bytes" ? `${amount(r.level)} of ${amount(r.limit)}` : amount(r.level)), trend(r) ?? meter((r.level / r.limit) * 100)));
    }));
    const groups = new Map();
    // Those of above say it there.
    for (const u of d.unknown.filter((x) => !d.resources.some((r) => r.name === x.about))) { const g = groups.get(u.why) ?? { names: [], from: u.from }; g.names.push(u.about); g.from = Math.max(g.from ?? 0, u.from ?? 0) || null; groups.set(u.why, g); }
    unknown.hidden = !groups.size;
    unknown.replaceChildren(h("h2", {}, "Not known yet"), h("ul", {}, [...groups].map(([why, g]) => h("li", {}, h("b", {}, g.names.length > 4 ? `${g.names.slice(0, 3).join(", ")} and ${g.names.length - 3} more` : g.names.join(", ")),
      h("span", { class: "muted" }, `: ${why}${g.from ? `. ${g.names.length > 1 ? "All known" : "Known"} from ${day(g.from)}` : ""}`)))));
    away.hidden = !d.dismissed.length;
    away.replaceChildren(h("summary", {}, `${plural(d.dismissed.length, "thing")} put away`), h("ul", {}, d.dismissed.map((x) => h("li", { class: "line" }, h("span", { class: "grow" }, x.title, h("span", { class: "muted" }, ` by ${x.by}, ${date(x.at)}${x.reason ? `: ${x.reason}` : ""}`)),
      btn("Bring back", () => attempt(run(`${N.base}/advice/${enc(x.key)}/dismiss`, { method: "DELETE" }).then(() => after(null, false))), "plain", { why: lacks("operator", "alerts-handle") })))));
  }
  return { el: h("div", {}, problems, list, none, more, h("h2", {}, "What can run out"), ends, soon, unknown, away), update };
}

// ---- What if? ----

const ASKS = [["fail", "A node fails"], ["add", "I add machines"], ["replace", "I replace a node"], ["move", "I move a machine"]];

function whatIfPart(N) {
  const out = h("div", { class: "outcome", role: "status" }), fields = h("div", { class: "fields" });
  const form = h("form", { class: "ask", onsubmit: (e) => { e.preventDefault(); attempt(answer(new FormData(form))); } });
  let names = "", kind = "fail";
  const nodes = () => N.advice?.data?.nodes ?? [];
  const here = () => N.advice?.data?.node;
  const number = (label, name, value, unit, max) => field(label, name, { type: "number", min: name === "disk" ? 0 : 1, max, value }, unit);

  function draw() {
    const all = nodes().map((n) => [n.name, n.name]), node = (label, name, value) => select(label, name, all, value ?? here());
    const vms = N.vms.filter((v) => !v.template);
    const like = () => {
      const s = select("Like", "like", [["", "Another size"], ...vms.map((v) => [v.id, v.settings.name])], "");
      s.addEventListener("change", (e) => {
        const v = vms.find((x) => String(x.id) === e.target.value);
        if (v) for (const [k, n] of [["cores", v.settings.cores], ["memory", v.settings.memory_mib / 1024], ["disk", v.disks.reduce((a, d) => a + d.size_gib, 0)]]) form.elements[k].value = n;
      });
      return s;
    };
    const big = nodes().find((n) => n.name === here());
    fields.replaceChildren(...{
      fail: () => [node("Node", "node")],
      add: () => [number("How many", "count", 10, "", 200), like(), number("Processor", "cores", 2, "cores each", 128), field("Memory", "memory", { type: "number", min: 0.0625, max: 1024, step: "any", value: 4 }, "GiB each"), number("Disk", "disk", 32, "GiB each", 16384)],
      replace: () => [node("Node", "node"), number("Processor", "cores", big?.cores ?? 16, "cores", 1024), field("Memory", "memory", { type: "number", min: 1, max: 65536, step: "any", value: Math.round((big?.memory_mib ?? 65536) / 1024) }, "GiB")],
      move: () => [select("Machine", "vm", vms.map((v) => [v.id, v.settings.name]), vms[0]?.id), node("To", "to", all.find(([n]) => n !== here())?.[0])],
    }[kind]());
    out.replaceChildren();
  }
  const ask = select("What if", "what", ASKS, kind);
  ask.addEventListener("change", (e) => { kind = e.target.value; draw(); });
  const send = h("button", { class: "btn primary" }, "Answer");
  form.append(ask, fields, h("div", {}, send));

  async function answer(f) {
    const n = (k) => Number(f.get(k)), gib = (k) => Math.round(n(k) * 1024);
    const body = { what: kind, ...{ fail: () => ({ node: f.get("node") }), add: () => ({ count: n("count"), cores: n("cores"), memory_mib: gib("memory"), disk_gib: n("disk") }),
      replace: () => ({ node: f.get("node"), cores: n("cores"), memory_mib: gib("memory") }), move: () => ({ vm: n("vm"), node: here(), to: f.get("to") }) }[kind]() };
    out.replaceChildren(h("p", { class: "muted" }, "Looking at the nodes and the machines again"));
    send.disabled = true;
    let a;
    try { a = await api(`${N.base}/advice/what-if`, { method: "POST", body }); } catch (e) { out.replaceChildren(); throw e; } finally { send.disabled = false; }
    const share = (v, of) => h("span", { class: "use" }, h("span", {}, v), meter(of));
    const count = {};
    for (const p of a.placed) (count[p.node] ??= []).push(p.name);
    const some = (l) => (l.length > 12 ? `${l.slice(0, 10).join(", ")} and ${l.length - 10} more` : l.join(", "));
    out.replaceChildren(h("h2", {}, state(a.fits ? "running" : "failed", a.text)),
      a.old && h("p", {}, state("paused", `This is old: it could not look again, and answers with what it saw at ${date(a.at)}. ${a.old}`)),
      a.left.length > 0 && h("section", {}, h("h3", {}, "Without room"), h("ul", {}, a.left.slice(0, 20).map((l) => h("li", {}, h("b", {}, l.name), h("span", { class: "muted" }, ` ${l.why}`))), a.left.length > 20 && h("li", {}, `And ${a.left.length - 20} more`))),
      a.placed.length > 0 && h("section", {}, h("h3", {}, "Where they would go"), h("ul", {}, Object.entries(count).map(([node, l]) => h("li", {}, h("b", {}, node), h("span", { class: "muted" }, ` ${some(l)}`))))),
      h("div", { class: "scroll" }, h("table", { "aria-label": "How each node would be" }, h("thead", {}, h("tr", {}, ["Node", "Memory now", "Memory then", "Cores now", "Cores then"].map((t, i) => h("th", { class: i % 2 ? "narrow" : "" }, t)))),
        h("tbody", {}, a.nodes.map((x) => h("tr", {}, h("td", {}, x.name, x.away && h("span", { class: "muted" }, `, ${x.away}`)), h("td", { class: "narrow" }, share(`${mib(x.memory_before)}`, (x.memory_before / x.memory_mib) * 100)),
          h("td", {}, share(`${mib(x.memory_after)} of ${mib(x.memory_mib)}`, (x.memory_after / x.memory_mib) * 100)), h("td", { class: "narrow num" }, x.cores_before), h("td", { class: "num" }, `${x.cores_after} of ${x.cores}`)))))),
      h("ul", { class: "muted but" }, a.at && !a.old && h("li", {}, `With what there was at ${date(a.at)}.`), a.but.map((b) => h("li", {}, b)), h("li", {}, "What counts is what each machine has assigned and what its QEMU takes besides, with four virtual cores on each real one, as high availability does.")));
    for (const x of [...out.childNodes]) if (x.nodeType === 3) x.remove();
  }
  return { el: h("div", {}, form, out), update() {
    const now = JSON.stringify([nodes().map((n) => n.name), N.vms.map((v) => [v.id, v.settings.name])]);
    if (now === names || !nodes().length || form.contains(document.activeElement)) return;
    // With a single node there is nowhere to go when it fails.
    if (!names && nodes().length === 1) { kind = "add"; ask.querySelector("select").value = kind; }
    names = now;
    draw();
  } };
}

// ---- Costs ----

const money = (v, currency) => `${v.toLocaleString("en", { minimumFractionDigits: 2, maximumFractionDigits: 2 })} ${currency}`;

function settingsDialog(N, data, after) {
  const s = data.settings, p = s.prices, price = (label, name, unit) => field(label, name, { type: "number", min: 0, step: "any", required: null, value: p[name] ?? "" }, unit);
  const part = (title, ...x) => h("fieldset", {}, h("legend", {}, title), x);
  openDialog("Prices, groups and weekly summary", [
    part("Prices", h("p", { class: "muted" }, "Only what you fill in is counted. What is empty is said to be missing."),
      field("Currency", "currency", { maxlength: 8, required: null, value: p.currency, placeholder: "EUR", autocomplete: "off" }),
      price("The node cost", "hardware"), price("And lasts", "years", "years"), price("Energy", "energy_kwh", "for each kWh"), price("Space", "space_tib", "for each TiB a month")),
    part("Power", h("p", { class: "muted" }, "Only if the node cannot measure what it uses. Then the energy is an estimate."), price("At rest", "idle_watts", "W"), price("All cores busy", "busy_watts", "W")),
    part("Groups", h("p", { class: "muted" }, "To add up the cost of several machines. One on each line, with the names of its machines; * is anything."),
      h("textarea", { name: "groups", rows: 4, "aria-label": "Groups", placeholder: "Web: web-*, shop\nAccounts: erp", spellcheck: "false" }, s.groups.map((g) => `${g.name}: ${g.machines.join(", ")}`).join("\n"))),
    part("Weekly summary", h("label", { class: "check" }, h("input", { type: "checkbox", name: "weekly", checked: s.weekly }), h("span", {}, "Send it each Monday, where the alerts go")),
      !data.alerts && h("p", { class: "muted" }, "The alerts are not running on this node, so nothing would be sent.")),
  ], "Save", async (f) => {
    const n = (k) => (f.get(k) === "" ? null : Number(f.get(k)));
    const groups = f.get("groups").split("\n").map((l) => l.trim()).filter(Boolean).map((l) => {
      const at = l.indexOf(":");
      if (at < 1) throw new Error(`This line needs a name, a colon and its machines: ${l}`);
      return { name: l.slice(0, at).trim(), machines: l.slice(at + 1).split(",").map((x) => x.trim()).filter(Boolean) };
    });
    await run(`${N.base}/advice/settings`, { method: "PUT", body: { prices: { currency: f.get("currency").trim(), ...Object.fromEntries(["hardware", "years", "energy_kwh", "space_tib", "idle_watts", "busy_watts"].map((k) => [k, n(k)])) }, groups, weekly: f.has("weekly") } });
    after(null, false);
  }, { wide: true });
}

function costsPart(N, after) {
  let data = null, sig = "";
  const lead = h("div", {}), edit = btn("Prices, groups and summary…", () => settingsDialog(N, data, after), "", { why: lacks("administrator") });
  const bar = h("div", { class: "bar" }, h("span", { class: "grow" }), edit);
  const part = (id, label, hide) => ({ id, label, num: true, hide, value: (m) => m.month[id], cell: (m) => money(m.month[id], "") });
  const list = table({ label: "Cost of each machine", id: (m) => m.id, sort: "name", columns: [
    { id: "name", label: "Machine", value: (m) => m.name, cell: (m) => h("a", { class: "name", href: `${N.link}/vm/${m.id}` }, m.name) }, { id: "group", label: "Group", hide: "narrow", value: (m) => m.group ?? "" },
    part("hardware", "Hardware", "narrow"), part("energy", "Energy", "narrow"), part("space", "Space", "narrow"), part("total", "A month")], empty: () => h("p", {}, "There are no machines.") });
  const how = h("div", { class: "source" });
  const el = h("div", {}, bar, lead, list.el, how);
  return { el, async load() {
    const a = await api(`${N.base}/advice/costs`).catch((e) => ({ state: "error", message: e.message }));
    const now = JSON.stringify(a);
    if (now === sig) return;
    sig = now;
    bar.hidden = a.state !== "ok" || !a.data.costs;
    if (a.state !== "ok") { list.el.hidden = true; lead.replaceChildren(h("p", {}, a.message ?? NONE)); return; }
    data = a.data;
    const c = data.costs;
    list.el.hidden = !c;
    how.replaceChildren();
    if (!c) { lead.replaceChildren(h("p", { class: "calm" }, "No prices yet. With what the node cost and what you pay for energy, this says what each machine costs in a month."), btn("Set the prices…", () => settingsDialog(N, data, after), "primary", { why: lacks("administrator") })); return; }
    const one = (name, p) => h("div", {}, h("dt", {}, name), h("dd", {}, money(p.total, c.currency)));
    lead.replaceChildren(h("dl", { class: "sums" }, one("The node, a month", c.node), one("Not in use by any machine", c.spare), Object.entries(c.groups).map(([n, p]) => one(n, p))));
    list.set(c.machines);
    how.replaceChildren(h("p", {}, "The hardware and the energy at rest are shared by the memory of each machine while it is on; the rest of the energy, by the processor that each one used in 30 days; the space, by what its disks take."),
      ...(c.watts ? [h("p", {}, c.measured ? `The node measured ${Math.round(c.watts)} W on average.` : `The energy is an estimate: ${Math.round(c.watts)} W on average, from its power at rest and with all its cores busy.`)] : []), ...c.missing.map((m) => h("p", {}, `Not counted. ${m}.`)));
  } };
}

// ---- The page ----

export function advicePage(N) {
  const detail = h("p", { class: "muted" }), absent = h("p", { class: "calm", hidden: true });
  let read = 0, at = "advice", busy = false, looking = false, gone = false;
  const again = async () => {
    if (busy) return;
    busy = true;
    read = Date.now();
    // Said only if it takes long enough to be read.
    const slow = setTimeout(() => { looking = true; update(); }, 300);
    try { await Promise.all([loadAdvice(N, true), at === "costs" && parts.costs.load()]); } finally { clearTimeout(slow); busy = looking = false; }
    if (!gone) update();
  };
  /** After something was done, it looks again only at what changed. */
  const after = (vm, look = true) => attempt((async () => { if (look && everywhere("operator", "alerts-handle")) await run(`${N.base}/advice/refresh`, { method: "POST", body: vm ? { vm } : {} }); read = 0; await again(); })());
  const show = (name) => {
    at = name;
    for (const [k, p] of Object.entries(parts)) p.el.hidden = k !== at;
    for (const b of tabs.children) b.setAttribute("aria-pressed", String(b.dataset.k === at));
    if (at === "costs") parts.costs.load();
    if (at === "what-if") again();
  };
  const parts = { advice: advicePart(N, show, after), "what-if": whatIfPart(N), costs: costsPart(N, after) };
  const tabs = h("div", { class: "ranges", role: "group", "aria-label": "Show" }, [["advice", "Advice"], ["what-if", "What if"], ["costs", "Costs"]].map(([k, t]) => btn(t, () => show(k), "plain", { "data-k": k })));
  const save = (what) => h("a", { href: `/api${N.base}/advice/report?what=${what}`, download: "" }).click();
  /** On paper goes everything but the questions, with what was folded. */
  const print = async () => {
    await parts.costs.load();
    const folded = [...parts.advice.el.querySelectorAll("details:not([open])")], was = at;
    folded.forEach((d) => { d.open = true; });
    parts.advice.el.hidden = parts.costs.el.hidden = false;
    parts["what-if"].el.hidden = true;
    window.print();
    folded.forEach((d) => { d.open = false; });
    show(was);
  };
  const tools = h("div", { class: "tools" }, btn("Print", () => attempt(print())), btn("Spreadsheet", (e) => {
    const r = e.currentTarget.getBoundingClientRect();
    showMenu(r.right - 200, r.bottom + 4, [["Machines, use and cost", "machines"], ["Advice", "advice"]].map(([label, what]) => ({ label, icon: "save", run: () => save(what) })), e.currentTarget);
  }, "", { "aria-haspopup": "menu" }));
  const body = h("div", { class: "capacity" }, tabs, Object.values(parts).map((p) => p.el));

  function update() {
    const a = N.advice, d = a?.state === "ok" ? a.data : null;
    absent.hidden = !a || !!d;
    absent.textContent = a?.state === "absent" ? "The service that gives advice is not running on this node. Nothing else depends on it." : a?.message ? `${NONE}: ${a.message}` : "";
    body.hidden = tools.hidden = !d;
    detail.textContent = d ? [d.reading ? `Reading the history, ${d.reading.done} of ${d.reading.all}` : d.at ? `As of ${date(d.at)}` : "Reading for the first time", looking ? "looking again" : d.old && "it could not look again", N.lost && "not in touch now"].filter(Boolean).join(", ") : "When things run out, what is wasted and what it costs";
    if (d) { parts.advice.update(d); parts["what-if"].update(); }
  }
  show("advice");
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Capacity"), detail), tools), absent, body],
    update() {
      update();
      // While it reads, it is worth looking more often.
      const wait = !N.advice ? 0 : N.advice.data?.reading || (N.advice.state === "ok" && !N.advice.data.at) ? 5000 : 60000;
      if (Date.now() - read >= wait || !N.advice) again();
    },
    stop() { busy = gone = true; },
  };
}
