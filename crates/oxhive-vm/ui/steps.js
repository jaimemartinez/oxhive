// What cannot be done from here because it changes how the node starts: the exact steps, with the
// values of the person already in them, ready to be copied.

import { btn, field, h, openDialog, select } from "./lib.js";

export async function copyText(text, near = document.body) {
  // The clipboard is only offered over https or on this computer.
  try { await navigator.clipboard.writeText(text); return true; } catch { /* the old way */ }
  const t = h("textarea", { class: "sr", value: text });
  near.append(t);
  t.select();
  const ok = document.execCommand("copy");
  t.remove();
  return ok;
}
/** It says that it did it in its own label. */
export const copyButton = (text, label = "Copy", props = {}) => {
  const b = btn(label, async () => {
    b.textContent = await copyText(typeof text === "function" ? text() : text, b.parentElement) ? "Copied" : "Select it and copy it";
    b.focus();
    setTimeout(() => { b.textContent = label; }, 2000);
  }, "plain", props);
  return b;
};
/** One line of a command, or a file, with its button. A long path of Windows is cut after its bars, and not in a word. */
export const code = (text) => h("div", { class: "code" }, h("pre", { tabindex: 0, class: !text.includes("\n") && "one" }, text.split(/(?<=\\)/).flatMap((t, i) => (i ? [h("wbr"), t] : [t]))), copyButton(text));
/** Each one is [what to do, what to type, what to write in the file that it opens]. */
export const steps = (list) => h("div", { class: "fields inner" }, list.some((l) => l && TYPED.test(l[1])) && h("p", { class: "muted" }, WHERE),
  h("ol", { class: "guide" }, list.filter(Boolean).map(([text, ...blocks]) => h("li", {}, h("p", {}, text), blocks.filter(Boolean).map(code)))));

// Whoever types is root, without the command that others put before: packaging/orders.py looks that it does not come back. What Oxhive has to read or
// change is made by its own user, or given to it: a file of root in its folder stops it.
export const WHERE = "In a terminal of the node, as root: at its own screen, or by SSH.";
const TYPED = /^(systemctl|journalctl|nano|apt|install|chown|runuser|\(umask) /;
export const CLUSTER = "runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data /var/lib/oxhive/cluster";

/** `fields` are [label, name, value, props] or [label, name, value, choices]; `make` gives the steps from their values. */
export function guide(title, intro, fields, make) {
  const out = h("div"), content = h("div", { class: "fields inner" }, intro.map((t) => h("p", {}, t)),
    fields.map(([label, name, value, more = {}]) => (Array.isArray(more) ? select(label, name, more, value) : field(label, name, { value, autocomplete: "off", spellcheck: "false", required: false, ...more }))), out);
  const draw = () => {
    const values = Object.fromEntries(fields.map(([, name, value]) => {
      const f = content.querySelector(`[name="${name}"]`);
      // An empty choice of a list is a choice, and not a field that nobody filled in.
      return [name, f.matches("select") ? f.value : f.value.trim() || value];
    }));
    out.replaceChildren(steps(make(values)));
  };
  content.addEventListener("input", draw);
  draw();
  openDialog(title, content, "Close", () => {}, { wide: true, only: true });
}

/** Where the package of Linux puts things. Without it, the same options go in the command that starts Oxhive. */
export const onLinux = (N) => !/windows/i.test(N.node?.os ?? "");
export const EDIT = "nano /etc/oxhive/oxhive.toml", quote = (t) => JSON.stringify(t);
export const RESTART = ["Restart Oxhive. The machines go on running.", "systemctl restart oxhive"];
/** The drive that the system mounts for a folder, with its unit. Undefined where the node does not say its drives. */
export const driveOf = (N, folder) => {
  const all = N.backups?.repositories?.drives?.points;
  return all && (all.filter((p) => folder === p.point || folder.startsWith(`${p.point}/`)).sort((a, b) => b.point.length - a.point.length)[0] ?? null);
};
/** Without its drive the service has to start all the same, and the machines with it: the place has a hyphen, and nothing requires the drive.
 *  It is where the drive is mounted and not a folder inside: the service would go on seeing the old one after it is pulled out and connected again. */
const lines = (N, folder) => { const d = driveOf(N, folder); return `${d ? `[Unit]\nAfter=${d.unit}\n` : ""}[Service]\nReadWritePaths=-${d?.point ?? folder}`; };
/** To start the server of the machines with more options; `args` is ["--option", "value", …]. */
export const withOptions = (N, args, folder) => (onLinux(N) ? [
  folder && ["Let the service write there. In the editor that opens, write these lines.", "systemctl edit oxhive", lines(N, folder)],
  [`Open the configuration and add this to the "args" of the module "vm".`, EDIT, args.map(quote).join(", ")], RESTART]
  : [["Close Oxhive and start it with these options. The machines go on running.", `oxhive-vm serve ${args.map((a) => (/\s/.test(a) ? quote(a) : a)).join(" ")}`]]);

/** A page of which the service is off: why it matters, what still works and how to turn it on. */
export const off = (title, why, works, list, ...tools) => h("div", { class: "missing" }, h("h2", {}, title), h("p", {}, why), works && h("p", { class: "muted" }, works), tools.length > 0 && h("div", { class: "line" }, tools), list && [h("h3", {}, "To turn it on"), steps(list)]);
