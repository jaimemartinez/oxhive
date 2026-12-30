// The alerts to a chat or to a phone: what each service needs, in its own words.

import { field, h } from "./lib.js";

export const SERVICES = [["slack", "Slack, Mattermost or Rocket.Chat"], ["teams", "Microsoft Teams"], ["discord", "Discord"], ["telegram", "Telegram"], ["ntfy", "ntfy"], ["gotify", "Gotify"]];

const HOW = {
  slack: { say: "In the service, add an incoming webhook to the channel and copy its address here. Whoever has that address can write there.", url: ["Address of the webhook", "https://hooks.slack.com/services/…"] },
  teams: { say: "In the channel, open Workflows, choose the template that sends webhook alerts to a channel, and copy its address here.", url: ["Address of the workflow", "https://…"] },
  discord: { say: "In the settings of the channel, open Integrations, add a webhook and copy its address here.", url: ["Address of the webhook", "https://discord.com/api/webhooks/…"] },
  telegram: { say: "Make a bot with BotFather, which gives its token, and write to the bot once or add it to the group. The chat is the number of that conversation.", token: ["Token of the bot", true], to: true },
  ntfy: { say: "In a public server like ntfy.sh, anybody who knows the topic reads it: choose one that nobody guesses, or use a server of yours.", url: ["Address of the topic", "https://ntfy.sh/…"], token: ["Token", false] },
  gotify: { say: "In your Gotify, make an application and copy its token here.", url: ["Address of the server", "https://gotify.example.com"], token: ["Token of the application", true] },
};

/** `show` says which service, or none; `read` gives what is sent of it. */
export function chatForm() {
  const box = h("fieldset", {});
  let now = null;
  return {
    box,
    show(service) {
      now = HOW[service] ? service : null;
      // A field that is off is neither asked for nor sent.
      box.hidden = box.disabled = !now;
      const { say, url, token, to } = HOW[service] ?? {};
      box.replaceChildren(...(now ? [
        h("p", { class: "muted" }, say),
        url && field(url[0], "chat_url", { type: "url", placeholder: url[1], maxlength: 2000, autocomplete: "off", spellcheck: "false" }),
        token && field(token[0], "chat_token", { type: "password", required: token[1], maxlength: 200, autocomplete: "new-password", placeholder: token[1] ? "" : "Only if the topic asks for it" }),
        to && field("Chat", "chat_to", { maxlength: 64, placeholder: "-1001234567890 or @channel", pattern: "-?[0-9]+|@[A-Za-z0-9_]+", autocomplete: "off", title: "A number, or the @name of a channel" }),
      ].filter(Boolean) : []));
    },
    read(f, inside) {
      const text = (n) => f.get(n)?.trim() || null, url = text("chat_url");
      // Before a code is spent on it.
      if (url && !inside && !/^https:/i.test(url)) throw new Error("Use https://, or accept that the address is inside your network");
      return { service: now, url, token: text("chat_token"), to: text("chat_to") };
    },
  };
}
