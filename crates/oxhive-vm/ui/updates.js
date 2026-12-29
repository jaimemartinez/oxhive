// Updates: the version of a node, a new one, and how it goes module by module. The server restarts in
// the middle, so a silence is expected and is told as such.

import { api, attempt, btn, bytes, date, h, head, openDialog, redraw, state } from "./lib.js";
import { off, onLinux } from "./steps.js";
import { lostWithoutKeeper } from "./setup.js";

const UNDER_WAY = ["installing", "restarting", "undoing", "returning"];
const STEP = { waiting: ["stopped", "Waiting"], running: ["busy", "Under way"], ok: ["running", "Done"], failed: ["failed", "Failed"] };
const NAMES = { advice: "Capacity", files: "Files of the new version", check: "All of them, for a while", vm: "Machine manager", watch: "Alerts", cluster: "Cluster", ha: "Availability", far: "Backups of other servers", oxhive: "Supervisor", "oxhive-box": "Containers", "oxhive-front": "Services of several machines", "oxhive-keeper": "How the node is set up", "oxhive-net": "Networks", "oxhive-node": "Reader of the node", "oxhive-devices": "Devices for machines", "oxhive-shares": "Network drives", "oxhive-store": "Replicated disks", "oxhive-volumes": "Volumes", "oxhive-folders": "Folders of the node" };

/** The reasons begin with the name of a module, which a person knows by another one. */
const said = (w) => (w ?? "").replace(/^[a-z-]+(?= )/, (m) => NAMES[m] ?? m);

export async function loadUpdates(N) {
  try {
    const v = await api(`${N.base}/updates`, { signal: AbortSignal.timeout(15000) });
    N.updates = v.state === "ok" && !v.data?.job ? { state: "error", message: "The answer is not understood" } : v;
  } catch (e) {
    // In the middle of one, not answering is part of it.
    if (UNDER_WAY.includes(N.updates?.data?.job.phase) && ![401, 403].includes(e.status)) N.updates = { ...N.updates, silent: N.updates.silent ?? Date.now() };
    else N.updates = N.base && [403, 404].includes(e.status) ? { state: "old" } : { state: "error", message: e.message };
  }
}

export function updateSigns(N) {
  const j = N.updates?.data?.job, all = N.updates?.nodes, act = { label: "Open updates", href: `${N.link}/updates` };
  if (all?.state === "stopped" && all.nodes.some((n) => n.stage === "failed")) return { key: "updates", level: "bad", title: `The update of the nodes to ${all.version} stopped`, detail: `${all.why}. ${all.nodes.filter((n) => n.why).map((n) => `${n.name}: ${n.why}`).join(". ")}`, act };
  if (j?.phase === "stuck") return { key: "updates", level: "bad", title: "The update did not go well and needs a person", detail: said(j.why), act };
  if (j?.phase === "returned" && Date.now() / 1000 - (j.ended ?? 0) < 7 * 86400) return { key: "updates", level: "warn", title: `Version ${j.to?.version} did not work, and ${j.from?.version} is back`, detail: said(j.why), act };
  return null;
}

function send(N, pkg, signature, progress) {
  const x = new XMLHttpRequest();
  const done = new Promise((ok, no) => {
    x.open("PUT", `/api${N.base}/updates/package?${new URLSearchParams({ size: pkg.size, signature })}`);
    x.setRequestHeader("x-oxhive", "1");
    x.upload.onprogress = (e) => progress(e.loaded, e.total);
    x.onerror = () => no(new Error("The upload was interrupted"));
    x.onload = () => {
      if (x.status === 200) { ok(); return; }
      let m = "The upload was interrupted";
      try { m = JSON.parse(x.responseText).error; } catch { /* no response */ }
      no(new Error(m));
    };
    x.send(pkg);
  });
  return done;
}

export function updatesPage(N) {
  const out = h("div", { class: "versions" });
  let shown = "", timer = 0;
  const again = async () => { await loadUpdates(N); draw(); };

  function choose() {
    const files = h("input", { type: "file", name: "files", multiple: true, accept: ".deb,.minisig", required: true }), progress = h("p", { class: "muted", role: "status" });
    openDialog("Choose a new version", [
      h("p", {}, "It is two files: the package (.deb) and its signature (.minisig). Choose both at once. Nothing is installed yet."),
      h("label", {}, h("span", {}, "Files"), files), progress], "Upload", async () => {
      const list = [...files.files], pkg = list.find((f) => /\.deb$/i.test(f.name)), sig = list.find((f) => /\.minisig$/i.test(f.name));
      if (!pkg || !sig) throw new Error("Both files are needed: the one that ends in .deb and the one that ends in .minisig");
      await send(N, pkg, await sig.text(), (a, b) => { progress.textContent = a < b ? `${bytes(a)} of ${bytes(b)}` : "Checking who signed it and whether it fits this node"; });
      await again();
    });
  }
  const begin = (path, body) => async () => { await api(`${N.base}/updates/${path}`, { method: "POST", body }); await again(); };
  async function install(d) {
    const shared = await api(`${N.base}/networks/services`).then((v) => v.fronts.length > 0, () => false);
    const r = d.ready, stays = r.data === d.installed?.data, others = N.modules?.data?.modules?.some((m) => m.name === "ha");
    openDialog(`Update to ${r.version}`, [
      h("p", {}, "The machines go on running. The modules change one by one, and this page stops answering for some seconds."),
      shared && h("p", {}, "The connections that are open with its services of several machines have 5 minutes to end. What is still open then is cut. New ones do not notice."),
      others && h("p", {}, "This node protects machines with high availability. Put it in maintenance first, so that none depends on it meanwhile."),
      h("p", {}, stays ? `If one of them does not work, ${d.installed.version} is put back by itself.` : `Version ${r.version} changes the format of the data, and ${d.installed?.version} could not read it: there is no way back, not even if something does not work. Make a backup of the node first.`)],
    stays ? "Update" : "Update without a way back", begin("start", { version: r.version, no_return: !stays }), { danger: !stays });
  }
  /** The others that are managed from here. This one goes last, because it is the one that asks. */
  const others = () => (N.base ? [] : (N.nodes?.nodes ?? []).filter((n) => n.address));
  function installAll(d) {
    const v = d.ready.version, pick = others().map((n) => h("label", { class: "check" }, h("input", { type: "checkbox", name: "node", value: n.fingerprint, checked: true }), h("span", {}, n.name)));
    const losing = h("div", {}, h("p", { class: "muted" }, "Asking each node who would lose some machine…"));
    openDialog(`Update several nodes to ${v}`, [
      h("p", {}, "One after another, this one last. It stops at the first one that does not go well, and those after it are not touched. Before the first one, all of them are looked at."),
      h("fieldset", {}, h("legend", {}, "Nodes"), pick, h("label", { class: "check" }, h("input", { type: "checkbox", checked: true, disabled: true }), h("span", {}, "This node, the last one"))),
      h("label", { class: "check" }, h("input", { type: "checkbox", name: "maintenance", checked: true }), h("span", {}, "Empty each node first, where there is high availability. Its machines move to the others and do not come back by themselves.")),
      losing,
    ], "Update the nodes", async (f) => {
      await api("/updates/nodes", { method: "POST", body: { version: v, nodes: f.getAll("node"), maintenance: f.has("maintenance") } });
      await again();
    }, { wide: true });
    Promise.all([...others(), { name: "This node" }].map((n) => api(`${n.fingerprint ? `/at/${n.fingerprint}` : ""}/ha/plan`, { method: "POST" })
      .then((p) => p.people ?? ["Its Oxhive is older and does not say who would lose a machine"], (e) => [`It is not known who would lose a machine. ${e.message}`]).then((l) => l.map((x) => h("li", {}, `${n.name}: ${x}.`)))))
      .then((l) => losing.replaceChildren(...(l.flat().length ? [h("p", {}, "Who has a machine is written in each node. If they are emptied as they are now:"), h("ul", { class: "notes named" }, l.flat())] : [h("p", { class: "muted" }, "As they are now, nobody would lose a machine by emptying them.")])));
  }
  const STAGE = { waiting: ["stopped", "Waiting"], sending: ["busy", "Receiving the package"], emptying: ["busy", "Moving its machines away"], updating: ["busy", "Updating"], ending: ["busy", "Ending its maintenance"], done: ["running", "Done"], failed: ["failed", "Did not go well"] };
  function several(r) {
    if (!r) return null;
    const on = r.state === "running" || r.state === "stopping";
    const title = { running: `Updating the nodes to ${r.version}`, stopping: "Stopping after the node that is being updated", stopped: `The update of the nodes to ${r.version} stopped`, done: `All the nodes have ${r.version}` }[r.state];
    return h("div", {}, h("h2", {}, title), h("p", { class: "muted" }, on ? `${r.user} began it. It goes on even if you close this page.` : `Ended ${date(r.ended)}`),
      r.why && h("ul", { class: "notes" }, h("li", { class: r.nodes.some((n) => n.stage === "failed") ? "bad" : "" }, `${r.why}.`)),
      h("dl", { class: "facts" }, r.nodes.map((n) => h("div", {}, h("dt", {}, n.name), h("dd", {}, state(...(STAGE[n.stage] ?? STAGE.waiting)), n.why && h("p", {}, `${n.why}.`), n.people?.length > 0 && h("p", {}, `When it was emptied: ${n.people.join(". ")}.`))))),
      r.state === "running" && h("div", { class: "line" }, btn("Stop after this node", () => api("/updates/nodes", { method: "DELETE" }).then(again, (e) => openDialog("It could not be stopped", h("p", {}, e.message), "Close", () => {}, { only: true })))));
  }
  /** What the version before would not read, if it can be known. */
  function lost(version, u) {
    if (!u) return null;
    const names = (l) => h("ul", {}, l.map((m) => h("li", {}, `${m.name} (${m.id})`)));
    return [asleep(version, u.suspended ?? []), leaving(version, u.exits), copied(version, u.copied ?? []), unread(version, u), u.plainer?.length > 0 && [h("p", {}, `Some limits or guarantees that ${version} does not know would not count there, and would have to be chosen again:`), names(u.plainer)],
      u.held?.length > 0 && [h("p", {}, "These go on running, but could not move to another node until they are switched off and started again, because that version does not know the processor that they have, or that they give their free memory back, or how they are told that they were put back in time:"), names(u.held)]].flat(2).filter(Boolean);
  }
  // Nothing said is not the same as none.
  const leaving = (version, l) => (l === null ? h("p", {}, `It is not known whether there are rules for what may leave the machines, because the network service does not answer. Version ${version} would not apply them.`)
    : l?.length ? [h("p", {}, `Version ${version} does not know the rules for what may leave the machines. The networks would go on working, and the machines could begin anything. If the networks are changed there, these rules are lost:`), h("ul", {}, l.map((r) => h("li", {}, r)))] : []);
  const asleep = (version, l) => (l.length ? [h("p", {}, `${l.length === 1 ? "This machine is suspended, and" : "These machines are suspended, and"} version ${version} does not know what that is. It would start ${l.length === 1 ? "it from its disks, and its" : "them from their disks, and their"} memory could not be used any more. Resume ${l.length === 1 ? "it" : "them"} first:`), h("ul", {}, l.map((m) => h("li", {}, `${m.name} (${m.id})`)))] : []);
  const copied = (version, l) => (l.length ? [h("p", {}, `Version ${version} does not know what a copy of a machine that was running is. It would not start those that still share their disks, it would let the original be deleted, and it would connect those that still pass for it. Separate them, connect them or delete them first:`), h("ul", {}, l.map((m) => h("li", {}, `${m.name} (${m.id})`)))] : []);
  function unread(version, u) {
    if (!u.known) return h("p", {}, `Version ${version} does not say which settings of a machine it understands, so it cannot be known here. If a machine has one that is newer than it, the page may not open there until a version that knows it is back. The machines would go on running.`);
    if (!u.machines.length) return h("p", {}, `Version ${version} can read all the machines of this node.`);
    return [h("p", {}, `Version ${version} would not read ${u.machines.length === 1 ? "this machine" : "these machines"}, because of settings that are newer than it. What runs goes on running, but it could not be changed, started or backed up there until a newer version is back:`),
      h("ul", {}, u.machines.map((m) => h("li", {}, `${m.name} (${m.id})`, m.suspended && h("small", {}, "It is also suspended, which that version does not know either. Its memory waits with it, and it goes on once a newer version is back"))))];
  }
  /** The services of several machines that it does not know of. They are kept, and only stop. */
  function stopping(version, u) {
    if (!u || u.services?.length === 0) return null;
    if (!u.services) return h("p", {}, `If this node gives services of several machines, they may stop with version ${version}. Which ones cannot be known now, because the network module does not answer.`);
    return [h("p", {}, `Version ${version} does not give services of several machines. ${u.services.length === 1 ? "This one stops" : "These stop"}, and ${u.services.length === 1 ? "comes" : "come"} back with a version that does. The networks and their rules go on as they are:`),
      h("ul", {}, u.services.map((s) => h("li", {}, s)))];
  }
  /** What the roles would not give there. */
  function less(version, u) {
    if (!u?.roles?.length) return null;
    return [h("p", {}, `Version ${version} does not know something that these roles give, so nobody would have it there. The rest of each role stays. It comes back with a newer version, if no group, role or tag that gives access is changed meanwhile:`),
      h("ul", {}, u.roles.map((r) => h("li", {}, `${r.role}: ${r.permissions.join("; ")}`)))];
  }
  const back = async (d) => openDialog(`Return to ${d.previous.version}`, [lost(d.previous.version, N.updates.unread_by_previous), stopping(d.previous.version, N.updates.unread_by_previous), less(d.previous.version, N.updates.unread_by_previous), await lostWithoutKeeper(N, d.previous.version), h("p", {}, `It is changed in the same way, module by module. The machines go on running, and ${d.installed.version} has to be uploaded again to have it back.`)].flat().filter(Boolean), "Return", begin("back", { version: d.previous.version }));

  function result(j) {
    const to = j.to?.version, from = j.from?.version;
    return { done: [`Version ${to} is working`, ""], returned: [`Version ${to} did not work, and ${from} is back`, "warn"], stuck: ["The update did not go well and needs a person", "bad"],
      installing: [`Installing ${to}`, ""], restarting: [`Changing to ${to}`, ""], undoing: [`Going back to ${from}`, "warn"], returning: [`Going back to ${from}`, "warn"] }[j.phase];
  }
  function job(d, silent) {
    const j = d.job, r = result(j);
    if (!r) return null;
    const why = [j.why && `${said(j.why)}.`, ...j.notes.map((n) => `${n}.`), silent && "The server is restarting. If it does not answer in a few minutes, open this page again."].filter(Boolean);
    return [h("h2", {}, r[0]), h("p", { class: "muted" }, UNDER_WAY.includes(j.phase) ? "It goes on even if you close this page." : `Ended ${date(j.ended)}`),
      why.length > 0 && h("ul", { class: "notes" }, why.map((w) => h("li", { class: r[1] === "bad" ? "bad" : "" }, w))),
      j.phase === "stuck" && h("p", {}, "The machines go on running. The logs say what each part answered; make a report and send it to whoever helps you, or install a version by hand on the node.", " ", h("a", { href: `${N.link}/logs` }, "Open logs")),
      h("dl", { class: "facts" }, j.steps.map((s) => h("div", {}, h("dt", {}, NAMES[s.name] ?? s.name), h("dd", {}, state(...(STEP[s.state] ?? STEP.waiting))))))];
  }

  function draw() {
    const v = N.updates, key = JSON.stringify(v);
    clearTimeout(timer);
    const all = N.base ? null : v?.nodes, moving = all && ["running", "stopping"].includes(all.state);
    if (moving || UNDER_WAY.includes(v?.data?.job.phase)) timer = setTimeout(() => { if (out.isConnected) again(); }, 2000);
    if (!v || key === shown) return;
    shown = key;
    if (v.state !== "ok") {
      out.replaceChildren(v.state === "old" ? off("That node is not updated from here", "It runs an older version. Update it once by hand.", "Its machines are not affected.")
        : v.state === "absent" ? (onLinux(N) ? off("This node is not updated from here", `It runs version ${v.running}. A service of the package of Oxhive changes the version, and it is not running.`, "The machines are not affected.", [["Start it. It needs the package of Oxhive.", "systemctl enable --now oxhive-update"]])
          : off("Not on Windows yet", `This node runs version ${v.running}. Close Oxhive, replace its programs and open it again: the machines go on running.`, ""))
        : off("The updates are not known", v.message, "The machines are not affected."));
      return;
    }
    const d = v.data, busy = moving || UNDER_WAY.includes(d.job.phase);
    redraw(out, [h("dl", { class: "facts" }, h("div", {}, h("dt", {}, "Installed"), h("dd", {}, d.installed?.version ?? "Not known"))),
      !busy && d.keys === 0 && h("ul", { class: "notes" }, h("li", {}, "This node trusts no key yet, so it cannot know who made a package, and it takes none. The key comes with the package of whoever publishes Oxhive; a key of your own goes in /etc/oxhive/update-keys.")),
      !busy && d.ready && h("div", {}, h("h2", {}, `Version ${d.ready.version} is ready`), h("p", { class: "muted" }, "It is signed by a key that this node trusts, and this system has what it needs."),
        h("div", { class: "line" }, btn("Update this node…", () => install(d), "primary"), others().length > 0 && d.ready.data === d.installed?.data && btn("Update several nodes…", () => installAll(d)), btn("Discard", () => api(`${N.base}/updates/package`, { method: "DELETE" }).then(again, (e) => openDialog("It could not be discarded", h("p", {}, e.message), "Close", () => {}, { only: true }))))),
      !busy && h("div", { class: "line" }, btn("Choose a new version…", choose, "", { disabled: d.keys === 0 }), d.previous && btn(`Return to ${d.previous.version}…`, () => attempt(back(d)))),
      !busy && d.no_return && h("p", { class: "muted" }, `There is no way back to ${d.job.from?.version}: ${d.no_return}.`),
      several(all), ...(job(d, v.silent) ?? [])]);
  }
  return {
    el: [head("Updates", h("p", { class: "muted" }, "The version of Oxhive on this node. The machines go on running while it changes")), out],
    async update() {
      if (!N.updates) { out.replaceChildren(h("p", { class: "muted" }, "Reading")); await loadUpdates(N); }
      draw();
    },
  };
}
