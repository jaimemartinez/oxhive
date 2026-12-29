// What is wrong in the page that is open, for whoever has a finger, a small window or large letters. It runs in the page (phones.mjs)
// and gives a list of faults. `finger` asks for the sizes that a finger needs.
const out = new Set(), add = (what, e, more = "") => out.add(`${what}: ${e ? name(e) : ""}${more && ` ${more}`}`);
const name = (e) => `${e.tagName.toLowerCase()}${typeof e.className === "string" && e.className ? `.${e.className.trim().split(/\s+/).join(".")}` : ""} "${(e.getAttribute("aria-label") || e.textContent || e.name || "").trim().replace(/\s+/g, " ").slice(0, 40)}"`;
const seen = (e) => e.checkVisibility({ visibilityProperty: true, opacityProperty: true }) && e.getClientRects().length > 0 && !e.closest(".sr, .skip, .probe");
const style = (e) => getComputedStyle(e), root = document.documentElement, view = globalThis.visualViewport ?? { width: innerWidth, height: innerHeight, offsetLeft: 0, offsetTop: 0, scale: 1 };
const dialog = [...document.querySelectorAll("dialog[open]")].at(-1), box = dialog ?? document.querySelector("#app");

/** How close the page itself asked to be seen, for whoever has larger letters. */
const close = Number(/initial-scale=([\d.]+)/.exec(document.querySelector("meta[name=viewport]").content)[1]);
if (Math.abs(view.scale - close) > .02) add("IT ZOOMED BY ITSELF", null, `${view.scale.toFixed(2)} and not ${close}`);
if (root.scrollWidth > innerWidth + 1) add("THE PAGE GOES SIDEWAYS", null, `${root.scrollWidth} > ${innerWidth}`);
if (scrollX || scrollY) add("THE WINDOW IS NOT WHERE IT WAS", null, `${scrollX}, ${scrollY}`);
for (const e of [document.querySelector("main"), dialog].filter(Boolean)) if (e.scrollWidth > e.clientWidth + 1) {
  // Also what is not seen, and letters that leave their box.
  const edge = e.getBoundingClientRect().left + e.clientWidth, far = [...e.querySelectorAll("*")].map((x) => { const t = document.createRange(); t.selectNodeContents(x); return [Math.max(x.getBoundingClientRect().right, t.getBoundingClientRect().right), x]; }).filter(([r]) => r > edge + 1).slice(-4);
  add("IT GOES SIDEWAYS", e, `${e.scrollWidth} > ${e.clientWidth}, by ${far.map(([r, x]) => `${name(x)} to ${Math.round(r)}`).join(", ")}`);
}
if (dialog) { const r = dialog.getBoundingClientRect(); if (r.left < 0 || r.right > innerWidth + 1 || r.top < -1 || r.bottom > innerHeight + 1) add("THE DIALOG DOES NOT FIT", dialog, `${Math.round(r.top)} to ${Math.round(r.bottom)} of ${innerHeight}`); }
/** Whether something that scrolls, or that cuts on purpose, holds it. The page and a dialog only do it up and down. */
const held = (e) => { for (let x = e.parentElement; x && !x.matches("body, main, dialog"); x = x.parentElement) if (style(x).overflowX !== "visible") return true; return false; };
for (const e of box.querySelectorAll("*")) {
  if (!seen(e) || e.closest("svg") && e.tagName !== "svg") continue;
  const r = e.getBoundingClientRect(), s = style(e), text = [...e.childNodes].some((n) => n.nodeType === 3 && n.data.trim()), field = e.matches("input:not([type=checkbox], [type=radio], [type=file]), select, textarea");
  const edge = (e.closest("dialog, main")?.getBoundingClientRect().right ?? innerWidth) + 1;
  if ((r.right > edge || r.left < -1) && !held(e)) add("OUT OF THE WINDOW", e, `${Math.round(r.left)} to ${Math.round(r.right)}`);
  if (text && s.overflowX !== "visible" && s.overflowX !== "auto" && e.scrollWidth > e.clientWidth + 1 && !e.closest("[title], .search, .doing, nav, .side, .read, #found")) add("CUT", e, `${e.scrollWidth} > ${e.clientWidth}`);
  if (e.matches("button, .btn, th button, [role=option]") && (e.scrollHeight > e.clientHeight + 3 || e.scrollWidth > e.clientWidth + 3) && !e.closest(".search, .doing, .side, #found")) add("ITS TEXT DOES NOT FIT", e, `${e.scrollWidth}x${e.scrollHeight} in ${e.clientWidth}x${e.clientHeight}`);
  if (finger && field && parseFloat(s.fontSize) < 16) add("A FIELD THAT iOS WOULD ENLARGE", e, s.fontSize);
  if (e.matches("button, a[href], input, select, textarea, summary, [tabindex='0']")) {
    const label = e.closest("label"), t = label && e.matches("[type=checkbox], [type=radio]") ? label.getBoundingClientRect() : r;
    if (finger && (t.height < 43.5 || t.width < 28) && !(e.tagName === "A" && e.parentElement.textContent.trim() !== e.textContent.trim()) && !e.matches(".typing")) add("SMALL FOR A FINGER", e, `${Math.round(t.width)}x${Math.round(t.height)}`);
    if (!(e.getAttribute("aria-label") || e.textContent.trim() || label?.textContent.trim() || e.title || e.labels?.length)) add("WITHOUT A NAME", e, e.outerHTML.slice(0, 90));
  }
}
const titles = document.querySelectorAll("main h1").length;
if (document.querySelector("main") && titles !== 1) add("THE PAGE HAS NOT ONE TITLE", null, String(titles));
const ids = [...document.querySelectorAll("[id]")].map((e) => e.id), twice = ids.filter((x, i) => ids.indexOf(x) !== i);
if (twice.length) add("THE SAME id TWICE", null, twice.join(", "));
// That the node took too long is told in the page, and a simulator stops now and then.
for (const w of wrong.splice(0)) if (!w.startsWith("AbortError")) add("SAID IN THE CONSOLE", null, w.split("\n").slice(0, 3).join(" ").slice(0, 300));
return [...out];
