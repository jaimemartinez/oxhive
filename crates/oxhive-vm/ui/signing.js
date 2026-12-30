// What is asked of everybody to sign in, and the page of whoever still has to set up their second factor.

import { api, attempt, btn, field, h, icon, openDialog, select } from "./lib.js";
import { newPasskey, possible, secondStep, usePasskey } from "./passkeys.js";

const IDLE = [[15, "15 minutes"], [30, "30 minutes"], [60, "1 hour"], [120, "2 hours"], [240, "4 hours"], ["", "Never"]];
const LONGEST = [[4, "4 hours"], [8, "8 hours"], [12, "12 hours"], [24, "24 hours"]];
/** One that was written in another way is kept. */
const among = (list, value, unit) => (list.some(([v]) => v === (value ?? "")) ? list : [[value, `${value} ${unit}`], ...list]);

/** `me` is who is at the page. */
export async function signInRules(me) {
  const now = await api("/sign-in"), second = secondStep(me);
  openDialog("Sign-in rules", [
    select("Second factor", "factor", [["nobody", "Each one decides"], ["administrators", "Required for administrators"], ["everybody", "Required for everybody"]], now.second_factor),
    h("p", { class: "muted" }, "Whoever has none sets it up at their next sign-in, and can do nothing else before. API tokens go on. For a company account, the company asks for it."),
    select("Ends without use", "idle", among(IDLE, now.idle_minutes, "minutes"), now.idle_minutes ?? ""),
    h("p", { class: "muted" }, "A page that is only open is not use. An upload or a download is, and an open console for 4 hours."),
    select("Lasts at most", "longest", among(LONGEST, now.longest_hours, "hours"), now.longest_hours),
    h("p", { class: "muted" }, "It is also for the sessions that are open now."), ...second.fields,
  ], "Save", async (f) => {
    await api("/sign-in", { method: "PUT", body: { second_factor: f.get("factor"), idle_minutes: f.get("idle") ? Number(f.get("idle")) : null, longest_hours: Number(f.get("longest")), proof: await second.prove(f) } });
  });
}

/** In the place of everything else. `done` is called with a second factor on. */
export function setUpPage(me, done, leave) {
  const form = h("form", {}), error = h("p", { class: "error", role: "alert" });
  let next = null;
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    error.textContent = "";
    const ok = form.querySelector(".primary");
    ok.disabled = true;
    try { await next(new FormData(form)); } catch (err) { error.textContent = err.message; }
    ok.disabled = false;
  });
  const step = (text, content, label, run) => {
    next = run;
    error.textContent = "";
    form.replaceChildren(h("h1", {}, icon("hive"), "Oxhive"), h("div", { class: "fields" }, h("p", {}, text), ...content.filter(Boolean)), error,
      h("div", { class: "actions" }, btn("Log out", leave, "plain"), h("button", { class: "btn primary" }, label)));
    form.querySelector("input")?.focus();
  };
  const codes = (list, lost) => step(`Recovery codes: each one replaces ${lost} once if you lose it. Keep them somewhere safe, because they are not shown again.`,
    [h("pre", { class: "secret" }, list.join("\n"))], "I have saved them", done);
  const app = async (password) => {
    const s = await api("/account/totp", { method: "POST", body: { password } });
    step("Enter this key in your authenticator app (time-based, 6 digits).", [
      h("p", {}, h("a", { href: s.uri }, "Open it on this device")), h("pre", { class: "secret" }, s.secret.match(/.{4}/g).join(" ")),
      field("Code it shows", "code", { inputmode: "numeric", autocomplete: "one-time-code", pattern: "\\s*\\d{6}\\s*", title: "Six digits" }),
    ], "Turn on", async (f) => codes((await api("/account/totp", { method: "PUT", body: { code: f.get("code").trim() } })).recovery, "the app"));
  };
  const passkey = async (password) => {
    const mine = await api("/account/passkeys");
    if (!mine.items.some((k) => k.here)) {
      const options = await api("/account/passkeys", { method: "POST", body: { password } });
      // Another one of theirs may have that name already.
      const name = ["First passkey", ...mine.items.map((_, n) => `Passkey ${n + 2}`)].find((n) => !mine.items.some((k) => k.name === n));
      await api("/account/passkeys", { method: "PUT", body: await newPasskey(options, name) });
    }
    // It has to be used once: nobody is left out by one that does not work.
    const used = await usePasskey(await api("/account/second-factor", { method: "POST" }));
    codes((await api("/account/second-factor", { method: "PUT", body: { password, passkey: used } })).recovery, "the passkey");
  };
  const keys = possible() && !me.managed;
  step(`${me.user}, a second factor is required here. Set yours up to go on.`, [
    keys && select("With", "with", [["passkey", "A passkey"], ["app", "An authenticator app"]], "passkey"),
    !me.managed && field("Your password", "password", { type: "password", autocomplete: "current-password" }),
  ], "Continue", (f) => (f.get("with") === "passkey" ? passkey : app)(f.get("password") ?? ""));
  return h("div", { class: "login" }, form);
}

export const rulesButton = (me) => btn("Sign-in rules…", () => attempt(signInRules(me())));
