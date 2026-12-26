// The HTTPS certificate of a node: what browsers are shown, and the authority that renews it.

import { api, attempt, btn, date, h, run, state } from "./lib.js";
import { copyButton, guide, off, onLinux, withOptions } from "./steps.js";

const FROM = { files: () => "Files of this node, read again when they change", authority: (a) => (a ? new URL(a.address).host : "An authority"), self: () => "Made by this node" };

/** Why the last try failed, for somebody who has not read the protocol. */
const WHY = {
  reach: () => "This node could not reach the authority. Check its address and that the node gets out to it.",
  address: (a) => `This node does not go to the address of the certificate authority, ${a.address}. Write in --https-acme the one that the authority publishes, and restart Oxhive. If it is right, see in the DNS where its name leads.`,
  account: () => "The authority does not accept this node yet.",
  order: () => "The authority does not accept these names.",
  listen: (a) => `This node could not listen at ${a.place}, where the authority comes to look.`,
  proof: (a) => `The authority could not check that ${a.names.length > 1 ? "every name leads" : `${a.names[0]} leads`} to this node. It has to arrive here through port ${a.encrypted ? 443 : 80} of the name.`,
  issue: () => "The names were proved, but the certificate that came could not be used.",
};

/** Only from a node that already serves HTTPS, so `--https` is there. */
const form = (S) => guide("A certificate from an authority", ["Browsers accept it without a warning. The authority comes to this node to check that the name leads here: a public one has to reach it from the Internet, and a private one from where it is."],
  [["Name", "name", "node.example.com"], ["Its address", "authority", "https://authority.example.com/directory", { title: "The ACME address that the authority publishes" }],
    ["Its terms", "agree", "", [["", "Not accepted"], ["yes", "Read and accepted"]]], ["It comes to", "port", "80", [["80", "Port 80 of the name"], ["443", "Port 443, which already leads to this HTTPS"]]]],
  ({ name, authority, agree, port }) => [port === "80" && onLinux(S) && ["Open port 80 for the check. Nobody answers there the rest of the time.", "sudo systemctl enable --now oxhive-acme.socket"],
    ...withOptions(S, ["--https-name", name, "--https-acme", authority, ...(agree ? ["--https-acme-agree"] : []), ...(port === "80" ? ["--https-acme-http", onLinux(S) ? "/run/oxhive/acme.sock" : "0.0.0.0:80"] : [])])]);

export function certificatePage(S) {
  const title = h("p", { class: "muted" }, "What browsers check when they open this node. Each node has its own"), notes = h("ul", { class: "notes" }), out = h("div"), tools = h("div", { class: "tools" });
  let shown = null, looked = 0;
  const line = (k, ...v) => h("div", {}, h("dt", {}, k), h("dd", {}, v));

  const load = async () => {
    looked = Date.now();
    const v = await api(`${S.base}/https`);
    const now = JSON.stringify(v);
    // The state also changes with time.
    if (now === shown) return;
    shown = now;
    draw(v);
  };
  const renew = async () => {
    try { await run(`${S.base}/https/renew`, { method: "POST" }); } finally { await load(); }
  };

  function draw(v) {
    const c = v?.certificate, a = v?.authority, now = Date.now() / 1000;
    tools.replaceChildren(...(a?.due ? [btn(a.asking ? "Asking…" : "Try now", () => { const r = attempt(renew()); setTimeout(() => attempt(load()), 500); return r; }, "", { disabled: a.asking })] : v?.by === "self" && !a ? [btn("Use an authority…", () => form(S))] : []));
    notes.replaceChildren(...[
      v?.problem && h("li", { class: "bad" }, `HTTPS: ${v.problem}.`),
      a?.error && h("li", {}, h("div", {}, (WHY[a.error.step] ?? (() => "The authority gave no certificate."))(a)), h("div", { class: "muted" }, `${date(a.tried)}: ${a.error.text}`)),
    ].filter(Boolean));
    if (!v) {
      out.replaceChildren(off("This node does not serve HTTPS", "It only answers to browsers of this same computer, or through a proxy in front that has a certificate of its own.", "The machines work all the same.", withOptions(S, ["--https", "0.0.0.0:8443"])));
      return;
    }
    const kind = !c ? ["busy", "None yet"] : c.ends <= now ? ["bad", "Expired"] : c.starts > now ? ["bad", "Not valid yet"] : c.self_signed ? ["warn", "Browsers warn"] : ["running", "Good"];
    out.replaceChildren(
      h("section", { class: "panel" }, h("dl", {}, line("State", state(...kind)), line("From", FROM[v.by](a)),
        ...(c ? [line("Names", c.names.map((n) => h("div", {}, n))), line("Valid until", date(c.ends)), line("SHA-256", h("span", { class: "secret" }, c.fingerprint), copyButton(c.fingerprint))] : []))),
      ...(c?.self_signed ? [h("p", { class: "muted" }, "Nobody else vouches for this certificate, so the browser warns the first time. Accept it only if it shows the same SHA-256.")] : []),
      ...(a ? [h("div", { class: "bar" }, h("h2", {}, "Authority")), h("section", { class: "panel" }, h("dl", {}, line("Address", a.address), line("Asked for", a.names.map((n) => h("div", {}, n))),
        line("It comes to", `Port ${a.encrypted ? 443 : 80} of ${a.names.length > 1 ? "each name" : "the name"}`), line(a.due ? "Next try" : "Renewal", a.asking ? "Now" : a.next ? date(a.next) : "In a few seconds")))] : []));
  }
  return {
    el: [h("header", { class: "head" }, h("div", { class: "grow" }, h("h1", {}, "Certificate"), title), tools), notes, out],
    async update() { if (Date.now() - looked > 10_000) await load(); },
  };
}
