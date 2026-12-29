// Oxhive console: the shell around the pages, what is asked to the server and how often.

import { passkeyLogin, passkeySecond, possible } from "./passkeys.js";
import { osMark } from "./marks.js";
import { api, attempt, btn, clock, field, h, icon, idleSecs, sleep, statusName, whenChanged, whenExpired } from "./lib.js";
import { WHERE, code as lines } from "./steps.js";
import { menuButton, palette } from "./widgets.js";
import { setUpPage } from "./signing.js";
import { changedSince, everywhere, limitTo, loadMe, me, sees } from "./users.js";
import { directoryChoice } from "./directory.js";
import { companyLogin, sayEnding } from "./oidc.js";
import { adopt, fleet, reached, waitingPage, whereabouts } from "./nodes.js";
import { loadStorage } from "./storage.js";
import { PAGES, pageAt, pageFor } from "./pages.js";
import { activity } from "./activity.js";
import { nav, pathFor, subnav } from "./nav.js";
import { nodePage } from "./overview.js";
import { vmPage } from "./machine.js";
import { containerActions, containerRows, mayContain, mayStart, newContainer } from "./containers.js";
import { makers, newVm } from "./create.js";
import { actions, go } from "./machines.js";

const root = document.getElementById("app");
/** Last data received; every view draws from here. One of these for each node: a function that takes
 * an `S` or an `N` is about that node, and `base` and `link` begin its requests and its addresses. */
const blank = () => ({ base: "", link: "#", home: "#/local", state: "ok", node: null, vms: [], tasks: [], backups: { items: [], unreadable: [], policy: {} }, cluster: { state: "absent" }, modules: { state: "absent" }, storage: [], alerts: null, containers: { state: "absent" }, nodes: { nodes: [], moves: [] } });
const S = blank();
fleet.begin(S, blank);

function commands() {
  const several = fleet.several(), N = page?.of ?? S;
  const places = PAGES.filter((p) => !p.hidden).flatMap((p) => (p.fleet ? [S] : fleet.list()).filter((n) => limitTo(n.limit, () => p.needs(n))).flatMap((n) => {
    const at = several && !p.fleet ? n.name : "", sign = p.icon ?? pageAt(p.under)?.icon ?? "open", here = pageAt(p.under)?.label;
    return [{ kind: "Pages", label: p.tab ?? p.label, hint: at || (here ?? ""), find: `${p.label} ${p.find ?? ""}`, icon: sign, keys: p.path === "/activity" && "Alt A", run: () => go(pathFor(p, n)) },
      ...(reached(n) ? limitTo(n.limit, () => p.acts?.(n) ?? []) : []).map((a) => ({ kind: "Actions", hint: at, icon: sign, ...a }))];
  }));
  const where = (v) => (several ? `${v.id}, ${v.home.name}` : String(v.id));
  const open = fleet.vms().map((v) => ({ kind: "Machines", label: v.settings.name, id: v.href, hint: [reached(v.home) ? statusName(v.status) : "Not reachable", where(v), ...(v.settings.tags ?? [])].join(", "), icon: "vm", mark: () => osMark(v), run: () => go(v.href) }));
  const acts = fleet.vms().flatMap((v) => Object.values(actions(v)).filter((a) => a.enabled).map((a) => ({ kind: a.danger ? "With loss" : "Actions", of: true, label: `${a.label.replace("…", "")}: ${v.settings.name}`, hint: where(v), icon: a.icon, run: a.run })));
  const make = makers().length ? [{ kind: "Actions", label: "New machine…", find: "create vm install", hint: "", keys: "Alt N", icon: "plus", run: () => newVm(N) }] : [];
  const boxes = fleet.list().flatMap(containerRows);
  open.push(...boxes.map((c) => ({ kind: "Machines", label: c.name, id: c.href, hint: `Container, ${where(c)}`, icon: "box", run: () => go(c.href) })));
  acts.push(...boxes.flatMap((c) => containerActions(c).filter((a) => !a.why).map((a) => ({ kind: a.danger ? "With loss" : "Actions", of: true, label: `${a.label.replace("…", "")}: ${c.name}`, hint: where(c), icon: a.icon, run: a.run }))));
  if (mayContain(N) || mayStart(N)) make.push({ kind: "Actions", label: "New container…", find: "create docker oci lxc", hint: "", icon: "plus", run: () => newContainer(N) });
  return [...make, ...places, ...open, ...acts, { kind: "Actions", label: "Log out", hint: "", icon: "exit", run: logout }];
}

// ---- Shell and refresh ----

let shell = null, page = null, busy = false, again = false, slow = 0, listing = null;
/** What the banner calls each thing that does not answer. */
const SLOW = { tasks: "activity", history: "usage", cluster: "the cluster", modules: "the modules", nodes: "the nodes", alerts: "alerts", fleet: "the other nodes" };

/** What there is for somebody whose role does not include that part: the rest of the page goes on. */
const WITHOUT = { ...blank(), node: { refused: true, memory_used: null, memory_total: Infinity, security: {} }, fleet: { nodes: [] } };
const without = (key) => (e) => { if (e.status !== 403) throw e; return WITHOUT[key]; };

/** Somebody may have given them something, or taken it away, while the page was open. It is asked for before the rest,
 * because what they no longer may see would be refused, and each refusal is recorded. */
async function newRights(mine) {
  try { await loadMe(AbortSignal.timeout(3000)); } catch { return false; /* the rest says what is wrong */ }
  if (mine !== shell) return false;
  const changed = me().must_set_up || changedSince(mine.rights, [...S.vms, ...(S.containers.data ?? [])].map((v) => v.id));
  mine.rights = me().rights;
  return changed;
}

/** One refresh at a time; if asked during one, it runs again when that ends. */
async function refresh() {
  if (!shell) return;
  if (busy) { again = true; return; }
  busy = true;
  const mine = shell, waiting = new Set();
  if (S.node && await newRights(mine)) {
    busy = again = false;
    // Everything is asked for again: neither what they saw before nor its buttons are of use.
    begin();
    start();
    return;
  }
  if (mine !== shell) { busy = again = false; refresh(); return; }
  // Only for what was asked and has no answer. A tab that was asleep finds the timer and the answers
  // at the same time, so the timer that comes late counts again.
  let late, told = false;
  const watch = () => {
    const due = Date.now() + 4000;
    late = setTimeout(() => {
      if (document.hidden || Date.now() - due > 1000) { watch(); return; }
      if (!waiting.size || mine !== shell || S.lost) return;
      told = true;
      offline(waiting.has("node") || waiting.has("vms") ? "The server is taking long to answer. What is shown may be a little old." : `Taking long to answer: ${[...waiting].map((k) => SLOW[k] ?? k).join(", ")}. What is shown may be a little old.`);
    }, 4000);
  };
  watch();
  // One that never answers must not stop the next ones.
  const get = (path) => api(path, { signal: AbortSignal.timeout(20000) });
  // Not only on the node of this page.
  S.whole = limitTo(null, everywhere);
  // Those of the other nodes only go to whoever has a built-in role here.
  const others = limitTo("viewer", everywhere), some = limitTo(null, sees);
  try {
    const side = Date.now() - slow > 6000;
    if (side) slow = Date.now();
    const keys = [...(some ? ["node", "vms", "tasks", "containers"] : []), ...(side && S.whole ? ["cluster", "modules", "nodes", "alerts"] : []), ...(others ? ["fleet"] : [])];
    // Without the drive of the backups everything else keeps working.
    if (side && some && !listing) {
      const read = get("/backups").catch((e) => ({ items: [], unreadable: [], policy: S.backups.policy, error: e.message })).then((b) => { if (listing === read) { listing = null; S.backups = b; } });
      listing = read;
    }
    const extra = listing;
    const got = await Promise.all(keys.map((k) => { waiting.add(k); return get(`/${k}`).catch(without(k)).finally(() => waiting.delete(k)); }));
    clearTimeout(late);
    // A disk that is slow to list them does not hold up the machines: they come when they come.
    if (extra && !await Promise.race([extra.then(() => true), sleep(1000)])) {
      if (!S.node) S.backups = { ...S.backups, late: true, error: "They have not answered yet" };
      extra.then(() => { if (mine === shell && S.node) return redraw(); }).catch(console.error);
    }
    // Not waited for: a drive that does not answer must not hold up the page.
    if (side) (some ? loadStorage(S).catch(() => {}) : Promise.resolve()).then(() => { if (mine === shell && S.node) { S.known = true; return redraw(); } }).catch(console.error);
    if (mine === shell) {
      if (!some) S.node = WITHOUT.node;
      keys.forEach((k, i) => { S[k] = got[i]; });
      adopt(S);
      const other = fleet.update(S.fleet?.nodes ?? []);
      S.lost = null;
      if (!told) shell.lost.hidden = true;
      // The first page changes with the nodes there are, and one of a node may no longer be there.
      if (other && page.of.base) route();
      else await redraw();
      loadPages(S);
      refreshFar(page.of);
    }
  } catch (e) {
    const gone = e.offline;
    if (mine === shell && shell && gone) {
      S.lost ??= Date.now();
      offline(`No connection to Oxhive since ${clock(S.lost / 1000)}. This is how it was then. Machines do not need this connection to run.`);
      if (S.node) await redraw().catch(console.error);
    } else if (mine === shell) console.error(e);
  }
  clearTimeout(late);
  busy = false;
  if (again) { again = false; refresh(); }
}

/** What the signs of the pages need, also while they are not open. Not waited for. */
function loadPages(N) {
  const first = !N.loaded, mine = shell, asked = [];
  N.loaded ??= {};
  for (const p of PAGES) {
    if (!p.load || Date.now() - (N.loaded[p.path] ?? 0) < (p.every ?? 60) * 1000 || !limitTo(N.limit, () => p.needs(N))) continue;
    N.loaded[p.path] = Date.now();
    asked.push(Promise.resolve(p.load(N)).catch(console.error));
  }
  // The first time they are written as soon as they are known: with the next answers, what is below them would go down under the hand of
  // whoever is already pressing something.
  if (first && asked.length) Promise.race([Promise.all(asked), sleep(1000)]).then(() => { if (mine === shell && S.node) return redraw(); }).catch(console.error);
}

function offline(text) {
  shell.lost.hidden = false;
  if (shell.lost.firstChild.textContent !== text) shell.lost.firstChild.textContent = text;
}

/** `path` is what follows the node in the address. */
function pageOf(N, path) {
  const vm = /^\/vm\/(\d+)$/.exec(path);
  if (vm) return vmPage(N, Number(vm[1]), (el) => shell.main.replaceChildren(el));
  const { page: p, args } = path === "/local" ? {} : pageFor(path);
  if (p?.needs(N)) return { ...p.make(N, ...args), entry: p };
  // An address that does not exist, or not for this person, goes to the first page. `asked`: what the node
  // has may not be known yet, as when the page is opened there.
  if (path !== "/local" && !N.base) return { ...pageAt("/").make(N), entry: pageAt("/"), asked: p };
  return { ...nodePage(N), under: "/nodes", asked: p };
}

/** What is done on another node is recorded here and there. */
function warnUnrecorded(N) {
  const deaf = [...new Set([S, N])].filter((x) => x.node?.audit_failing === true);
  shell.blind.hidden = !deaf.length;
  const text = `What is done now is not being recorded${fleet.several() ? ` on ${deaf.map((x) => x.name).join(" and ")}` : ""}: the audit log cannot be written.`;
  if (deaf.length && shell.blind.textContent !== text) shell.blind.textContent = text;
}

async function redraw() {
  if (page.asked && limitTo(page.of.limit, () => page.asked.needs(page.of))) return route();
  around();
  warnUnrecorded(page.of);
  try { await page.update(); } catch (e) {
    // What another node answers does not stop the rest.
    if (!page.of.base) throw e;
    console.error(e);
  }
  page.shown = true;
  if (!page.bare) { const t = shell.main.querySelector("h1")?.textContent; document.title = t && page.path !== "/" ? `${t} · Oxhive` : "Oxhive"; }
  shell.main.classList.remove("loading");
}

/** The node of the page is read like this one, but without anything waiting for it. */
async function refreshFar(N) {
  if (!N?.base || N.busy || !reached(N)) return;
  N.busy = true;
  const mine = shell, signal = AbortSignal.timeout(8000), began = Date.now();
  const take = (keys) => Promise.all(keys.map(async (k) => [k, await api(`${N.base}/${k}`, { signal })])).then((got) => { for (const [k, v] of got) N[k] = v; adopt(N); });
  try {
    await take(["node", "vms", "tasks"]);
    // One of an older version does not have them.
    N.containers = await api(`${N.base}/containers`, { signal }).catch(() => blank().containers);
    [N.read, N.at] = [began, Date.now()];
    if (began - (N.slow ?? 0) > 6000) {
      loadStorage(N).catch(() => {});
      const extra = api(`${N.base}/backups`, { signal }).catch((e) => ({ ...blank().backups, policy: N.backups.policy, error: e.message }));
      await take(["cluster", "modules", "nodes", "alerts"]);
      N.backups = await extra;
      N.slow = began;
    }
    adopt(N);
    if (mine === shell && page?.of === N) { loadPages(N); await redraw(); }
  } catch (e) { if (!e.offline && !e.status) console.error(e); /* whether it is there comes with the rest */ }
  N.busy = false;
}

/** What is around the page. */
function around() {
  shell.el.classList.toggle("one", !fleet.several());
  shell.side.update();
  shell.doing.update();
  shell.where.update(page.of, page.entry);
  const { entry: p, of: N } = page, key = p && fleet.several() + pathFor(p, N) + N.limit;
  if (key && shell.tabs.dataset.key !== key) shell.tabs.replaceChildren(...[subnav(p, N)].filter(Boolean));
  // On a phone they do not all fit: the one that is open has to be seen.
  if (key && shell.tabs.dataset.key !== key) shell.tabs.querySelector("[aria-current]")?.scrollIntoView({ block: "nearest", inline: "center" });
  if (!key) shell.tabs.replaceChildren();
  shell.tabs.dataset.key = key ?? "";
}

function route() {
  if (!shell) return;
  page?.stop?.();
  // `#/node/NAME/…` is the page `#/…` of another node.
  const far = /^#\/node\/([^/]+)(\/.*)?$/.exec(location.hash), N = far ? fleet.byName(far[1]) : S;
  const path = far ? far[2] ?? "/local" : location.hash.slice(1) || "/";
  limitTo(N?.limit);
  if (far && !N?.node) page = waitingPage(far[1], route);
  else page = pageOf(N, path);
  page.of = N ?? S;
  page.path = path;
  shell.el.classList.toggle("bare", Boolean(page.bare));
  shell.main.replaceChildren(...page.el);
  shell.main.scrollTop = 0;
  shell.drawn(false);
  shell.doing.close();
  if (!S.node) { shell.main.classList.add("loading"); refresh(); return; }
  around();
  warnUnrecorded(page.of);
  slow = page.of.slow = 0;
  attempt(Promise.resolve(page.update())).then(refresh);
}

const logout = async () => { await api("/logout", { method: "POST" }).catch(() => {}); showLogin(); };

const theirs = () => [{ label: "My account", icon: "user", run: () => go("#/account") }, null, { label: "Log out", icon: "exit", run: logout }];

function start() {
  if (me().must_set_up) {
    root.replaceChildren(setUpPage(me(), async () => { await loadMe(); start(); }, logout));
    root.querySelector("input")?.focus();
    return;
  }
  const side = nav(() => ({ N: page?.of ?? S, path: page?.entry?.path ?? page?.under ?? page?.path ?? "/" })), doing = activity(), main = h("main", { tabindex: -1 });
  const blind = h("div", { class: "lost blind", role: "status", hidden: true });
  const where = whereabouts(), lost = h("div", { class: "lost", role: "alert", hidden: true }, h("span", { class: "grow" }, " "), btn("Try now", () => refresh(), "plain"));
  const tabs = h("div", { class: "tabline" });
  const drawer = btn(icon("menu"), () => drawn(!el.classList.contains("open")), "plain square drawer", { "aria-label": "Menu", "aria-controls": "side", "aria-expanded": "false" });
  const user = menuButton(theirs, `Account of ${me().user}`);
  user.classList.add("user", "plain");
  user.replaceChildren(icon("user"), h("span", {}, me().user));
  const el = h("div", { class: "shell" }, h("a", { class: "skip", href: "#", onclick: (e) => { e.preventDefault(); main.focus(); } }, "Skip to the page"),
    h("div", { class: "top" }, drawer, h("a", { class: "brand", href: "#/" }, icon("hive"), h("span", {}, "Oxhive")),
      h("button", { type: "button", class: "search", onclick: () => palette(commands) }, icon("search"), h("span", { class: "grow" }, "Search or run an action"), h("kbd", {}, "Ctrl K")),
      doing.button, user), side.el, h("div", { class: "center" }, lost, blind, where.el, tabs, main), doing.panel, doing.told);
  /** On a phone the menu covers the page. */
  function drawn(open) {
    el.classList.toggle("open", open);
    drawer.setAttribute("aria-expanded", String(open));
    if (open) side.el.querySelector("a")?.focus();
  }
  el.addEventListener("pointerdown", (e) => { if (el.classList.contains("open") && !side.el.contains(e.target) && !drawer.contains(e.target)) drawn(false); });
  el.addEventListener("keydown", (e) => { if (e.key === "Escape" && el.classList.contains("open")) { drawn(false); drawer.focus(); } });
  shell = { el, side, doing, main, lost, blind, where, tabs, drawn, rights: me().rights };
  root.replaceChildren(el);
  sayEnding();
  route();
}

/** Nothing stays of what was read: whoever comes next may see less. */
function begin() {
  listing = null;
  page?.stop?.();
  page = shell = null;
  Object.assign(S, blank(), { loaded: {}, lost: null, known: null });
  fleet.forget();
  limitTo(null);
}

function showLogin(why = "") {
  begin();
  document.querySelectorAll("dialog").forEach((d) => d.close());
  const error = h("p", { class: "error", role: "alert" }, why);
  const code = field("Code", "code", { required: false, autocomplete: "one-time-code", maxlength: 24, title: "From your authenticator, or a recovery code" });
  code.hidden = true;
  let options = null, asked = false;
  const place = directoryChoice();
  const send = (more) => {
    const f = new FormData(form);
    return api("/login", { method: "POST", body: { user: f.get("user"), password: f.get("password"), directory: place.chosen(), ...more } });
  };
  const enter = async (passkey) => {
    await send(passkey ? { passkey } : { code: new FormData(form).get("code") });
    await loadMe();
    start();
  };
  // Each challenge is worth one try: for the next one the password brings another.
  const fresh = async () => {
    const o = options;
    options = null;
    if (o) return o;
    try { await send({}); } catch (e) { if (e.data?.passkey) return e.data.passkey; throw e; }
    throw new Error("Your user has changed: reload the page and log in again");
  };
  const second = passkeySecond(fresh, enter, error);
  second.hidden = true;
  const form = h("form", {
    onsubmit: async (e) => {
      e.preventDefault();
      try { await enter(); } catch (err) {
        error.textContent = err.message;
        if (!err.data?.second_factor) return;
        code.hidden = false;
        code.querySelector("input").focus();
        options = err.data.passkey;
        second.hidden = !options || !possible();
        // One button about passkeys at a time.
        if (alone) alone.hidden = !second.hidden;
        // The first time it is asked for at once: a code can still be written.
        if (!second.hidden && !asked) { asked = true; second.click(); }
      }
    },
  }, h("h1", {}, icon("hive"), "Oxhive"), h("div", { class: "fields" }, place.el,
    field("User", "user", { value: "admin", autocomplete: "username" }),
    field("Password", "password", { type: "password", autocomplete: "current-password", autofocus: true }), code),
  error, h("div", { class: "actions" }, second, h("button", { class: "btn primary" }, "Log in")));
  const lost = h("details", {}, h("summary", {}, "I cannot log in"),
    h("p", {}, "Without the phone: one of your recovery codes goes in the place of the code, once each."),
    h("p", {}, "Without them, or without the password: an administrator gives you another one in Users, and turns off your second factor there."),
    h("p", {}, "If nobody can, this asks for a new password for the user that you write, and turns off its second factor. ", WHERE),
    lines("runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin --drop-second-factor"));
  form.append(lost);
  root.replaceChildren(h("div", { class: "login" }, form));
  form.querySelector("[type=password]").focus();
  const alone = passkeyLogin(form, error, async () => { await loadMe(); start(); });
  companyLogin(form, error, async () => { await loadMe(); start(); });
}

whenExpired(() => {
  const idle = me().idle_secs, unused = shell && idle && idleSecs() >= idle;
  if (shell || !root.hasChildNodes() || me().must_set_up) showLogin(unused ? "You were logged out because nobody was using the page" : "");
});
whenChanged(() => { slow = 0; refresh(); });
addEventListener("keydown", (e) => {
  // The place of the key and not its letter: with Alt, some keyboards write something else.
  const alt = e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey && shell && !e.target.closest?.(".console") && !document.querySelector("dialog");
  if (alt && e.code === "KeyN" && makers().length) { e.preventDefault(); newVm(page?.of ?? S); }
  if (alt && e.code === "KeyA") { e.preventDefault(); go("#/activity"); }
  if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "k" && shell && !e.target.closest?.(".screen")) { e.preventDefault(); palette(commands); }
});
addEventListener("hashchange", route);
setInterval(() => { if (!document.hidden) refresh(); }, 2500);
document.addEventListener("visibilitychange", () => { if (!document.hidden) refresh(); });
/** Safari of a phone does not tell the page that somebody has larger letters in the whole system, but it does say how large its own are to
 * whoever asks for them by their name. The page is brought closer by as much, up to twice, and has the shape of one in a smaller window. */
function closer() {
  if (!CSS.supports?.("-webkit-touch-callout", "none")) return;
  const e = h("span");
  e.style.font = "-apple-system-body";
  document.body.append(e);
  const times = Math.min(2, parseFloat(getComputedStyle(e).fontSize) / 17);
  e.remove();
  const meta = document.querySelector("meta[name=viewport]"), now = times > 1.05 ? `initial-scale=${times.toFixed(2)}` : "width=device-width, initial-scale=1";
  if (meta.content !== now) meta.content = now;
}
closer();
document.addEventListener("visibilitychange", () => { if (!document.hidden) closer(); });
loadMe().then(start, () => { if (!root.hasChildNodes()) showLogin(); });
