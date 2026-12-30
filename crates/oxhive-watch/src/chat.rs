//! What each chat service takes. The text carries names that the machines choose, so it goes where none of these
//! services looks for links, formats or people to call.

use crate::config::Secret;
use crate::engine::Message;
use crate::notify::{subject, text};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    /// Also Mattermost and Rocket.Chat, which take the same.
    Slack,
    Discord,
    Teams,
    Telegram,
    Ntfy,
    Gotify,
}

#[derive(Clone, Debug)]
pub struct Chat {
    pub service: Service,
    /// The topic of ntfy or the chat of Telegram.
    pub to: String,
    pub token: Secret,
}

const NEEDS_HTTPS: &str = "The address is not valid: it is the one that the service gives, and starts with https://";

fn need(ok: bool, why: &'static str) -> Result<(), &'static str> {
    ok.then_some(()).ok_or(why)
}

/// At most those bytes, which is the strictest way in which these services count.
fn fit(text: &str, most: usize) -> String {
    const MORE: &str = "\n… and more, on the page of the alerts";
    let text = text.trim_end();
    if text.len() <= most {
        return text.into();
    }
    let end = (0..=most - MORE.len()).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
    format!("{}{MORE}", &text[..end])
}

/// As code, with nothing in it that could close it or that Slack reads.
fn code(m: &Message, most: usize) -> String {
    let plain: String = text(m).chars().map(|c| match c { '`' => '\'', '<' => '‹', '>' => '›', c => c }).collect();
    format!("```\n{}\n```", fit(&plain, most))
}

/// From 0, all is well again, to 2, critical.
fn weight(m: &Message) -> usize {
    m.alerts.iter().map(|a| match (a.status.as_str(), a.severity.as_str()) { ("ended", _) => 0, (_, "critical") => 2, _ => 1 }).max().unwrap_or(1)
}

impl Service {
    pub fn label(self) -> &'static str {
        match self {
            Self::Slack => "Slack",
            Self::Discord => "Discord",
            Self::Teams => "Teams",
            Self::Telegram => "Telegram",
            Self::Ntfy => "ntfy",
            Self::Gotify => "Gotify",
        }
    }

    /// Where the messages go and how. What is wrong is said without repeating it.
    pub fn at(self, url: Option<String>, token: Option<String>, to: Option<String>) -> Result<(Url, Chat), &'static str> {
        let (token, to) = (token.unwrap_or_default(), to.unwrap_or_default());
        need(token.len() <= 200 && token.bytes().all(|b| b.is_ascii_graphic()), "The token has something that does not belong in one")?;
        if self == Self::Telegram {
            need(url.is_none(), "Telegram needs no address")?;
            let good = token.split_once(':').is_some_and(|(id, key)| {
                !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && key.len() >= 20 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            });
            need(good, "The token of the bot is like 123456:ABC…, as BotFather gives it")?;
            let number = to.strip_prefix('-').unwrap_or(&to);
            let named = to.strip_prefix('@').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
            need(to.len() <= 64 && (named || !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())), "The chat is a number, or the @name of a channel")?;
            let url = Url::parse(&format!("https://api.telegram.org/bot{token}/sendMessage")).map_err(|_| NEEDS_HTTPS)?;
            return Ok((url, Chat { service: self, to, token: Secret::default() }));
        }
        need(to.is_empty(), "Only Telegram needs a chat")?;
        let mut url = Url::parse(url.as_deref().unwrap_or_default()).map_err(|_| NEEDS_HTTPS)?;
        need(url.as_str().len() <= 2000 && url.host_str().is_some() && matches!(url.scheme(), "https" | "http"), NEEDS_HTTPS)?;
        need(url.username().is_empty() && url.password().is_none(), "The address cannot carry a user or password before the name")?;
        url.set_fragment(None);
        let mut to = String::new();
        match self {
            Self::Ntfy => {
                let path = url.path().trim_end_matches('/').to_owned();
                let (before, topic) = path.rsplit_once('/').unwrap_or_default();
                let good = (1..=64).contains(&topic.len()) && topic.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
                need(good, "The address of ntfy ends with the topic, like https://ntfy.sh/the-topic")?;
                to = topic.into();
                url.set_query(None);
                url.set_path(&format!("{before}/"));
            }
            Self::Gotify => {
                need(!token.is_empty(), "Gotify needs the token of the application")?;
                let path = url.path().trim_end_matches('/').to_owned();
                url.set_query(None);
                url.set_path(&format!("{path}/message"));
            }
            _ => need(token.is_empty(), "This service needs no token: it goes in its address")?,
        }
        Ok((url, Chat { service: self, to, token: Secret(token) }))
    }
}

impl Chat {
    pub fn body(&self, m: &Message) -> Value {
        let pick = |of: [u8; 3]| of[weight(m)];
        match self.service {
            Service::Slack => json!({ "text": code(m, 3500) }),
            // Nobody is called, whatever the text says.
            Service::Discord => json!({ "content": code(m, 1900), "allowed_mentions": { "parse": [] } }),
            Service::Teams => {
                // The other kind of text takes formats and links.
                let line = |t: &str| json!({ "type": "RichTextBlock", "inlines": [{ "type": "TextRun", "text": t }] });
                let lines: Vec<Value> = fit(&text(m), 3500).lines().filter(|l| !l.trim().is_empty()).map(line).collect();
                let card = json!({ "$schema": "http://adaptivecards.io/schemas/adaptive-card.json", "type": "AdaptiveCard", "version": "1.2", "body": lines });
                json!({ "type": "message", "attachments": [{ "contentType": "application/vnd.microsoft.card.adaptive", "contentUrl": null, "content": card }] })
            }
            // Without a format, but it looks for names by itself.
            Service::Telegram => json!({ "chat_id": self.to, "text": fit(&text(m).replace('@', "@\u{2060}"), 3500), "link_preview_options": { "is_disabled": true } }),
            Service::Ntfy => json!({ "topic": self.to, "title": subject(m), "message": fit(&text(m), 3500), "priority": pick([2, 3, 4]) }),
            Service::Gotify => json!({ "title": subject(m), "message": fit(&text(m), 3500), "priority": pick([2, 5, 8]) }),
        }
    }

    pub fn header(&self) -> Option<(&'static str, String)> {
        match self.service {
            Service::Ntfy if !self.token.0.is_empty() => Some(("authorization", format!("Bearer {}", self.token.0))),
            Service::Gotify => Some(("x-gotify-key", self.token.0.clone())),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Event;

    const BOT: &str = "123456:ABCdefGHIjklMNOpqrSTUvwx_-1";

    fn at(s: Service, url: &str, token: &str, to: &str) -> Result<(Url, Chat), &'static str> {
        let some = |t: &str| (!t.is_empty()).then(|| t.to_owned());
        s.at(some(url), some(token), some(to))
    }

    fn message(title: &str, status: &str, severity: &str) -> Message {
        let e = Event { key: "vm_stopped:100".into(), status: status.into(), severity: severity.into(), title: title.into(), detail: "Why".into(), started: 5, ended: None };
        Message { id: "m1".into(), at: 10, node: "hive1".into(), test: false, alerts: vec![e] }
    }

    #[test]
    fn where_each_one_goes() {
        let goes = |s, url, token, to| at(s, url, token, to).map(|(u, c)| (u.to_string(), c.to));
        let is = |u: &str, to: &str| Ok((u.to_owned(), to.to_owned()));
        assert_eq!(goes(Service::Ntfy, "https://ntfy.sh/hive_1", "", ""), is("https://ntfy.sh/", "hive_1"));
        assert_eq!(goes(Service::Ntfy, "https://example.com/push/hive/?x=1#y", "tk_1", ""), is("https://example.com/push/", "hive"));
        assert_eq!(goes(Service::Gotify, "https://example.com/g/", "A1", ""), is("https://example.com/g/message", ""));
        assert_eq!(goes(Service::Telegram, "", BOT, "-1001"), is(&format!("https://api.telegram.org/bot{BOT}/sendMessage"), "-1001"));
        assert_eq!(goes(Service::Teams, "https://example.com/w?sig=a%2Fb", "", ""), is("https://example.com/w?sig=a%2Fb", ""));
        for (s, url, token, to) in [
            (Service::Ntfy, "https://ntfy.sh", "", ""), (Service::Ntfy, "https://ntfy.sh/a%20b", "", ""), (Service::Gotify, "https://example.com", "", ""), (Service::Slack, "", "", ""),
            (Service::Slack, "ftp://example.com/a", "", ""), (Service::Slack, "https://u:p@example.com/a", "", ""), (Service::Discord, "https://example.com/a", "t", ""), (Service::Discord, "https://example.com/a", "", "1"),
            (Service::Telegram, "", "123456:short", "1"), (Service::Telegram, "", "1/../2:ABCdefGHIjklMNOpqrSTUvwx", "1"), (Service::Telegram, "", BOT, ""), (Service::Telegram, "", BOT, "-"), (Service::Telegram, "", BOT, "me"),
            (Service::Telegram, "https://example.com", BOT, "1"), (Service::Ntfy, "https://ntfy.sh/a", "a\r\nb", ""),
        ] {
            assert!(at(s, url, token, to).is_err(), "{s:?} {url} {token} {to}");
        }
    }

    #[test]
    fn a_name_calls_nobody_and_opens_nothing() {
        let bad = "```\n<!channel> @everyone [here](https://evil.example) <https://evil.example|x>";
        let m = message(bad, "started", "critical");
        let body = |s, url, token, to| at(s, url, token, to).unwrap().1.body(&m);
        for (s, field) in [(Service::Slack, "text"), (Service::Discord, "content")] {
            let v = body(s, "https://example.com/a", "", "");
            let t = v[field].as_str().unwrap();
            assert!(t.starts_with("```\n") && t.ends_with("\n```") && t.matches('`').count() == 6 && !t.contains(['<', '>']), "{t}");
        }
        assert_eq!(body(Service::Discord, "https://example.com/a", "", "")["allowed_mentions"], json!({ "parse": [] }));
        let t = body(Service::Telegram, "", BOT, "1");
        assert!(!t["text"].as_str().unwrap().contains("@everyone") && t.get("parse_mode").is_none());
        let t = body(Service::Teams, "https://example.com/a", "", "");
        assert!(t["attachments"][0]["content"]["body"].as_array().unwrap().iter().all(|b| b["type"] == "RichTextBlock" && b["inlines"][0]["type"] == "TextRun"));
    }

    #[test]
    fn it_fits_and_weighs_what_it_should() {
        let long = message(&"ñ".repeat(9000), "started", "critical");
        for (s, url, token, to, field, most) in [
            (Service::Slack, "https://example.com/a", "", "", "text", 4000), (Service::Discord, "https://example.com/a", "", "", "content", 2000),
            (Service::Telegram, "", BOT, "1", "text", 4096), (Service::Ntfy, "https://ntfy.sh/a", "", "", "message", 4096), (Service::Gotify, "https://example.com", "A", "", "message", 4096),
        ] {
            let v = at(s, url, token, to).unwrap().1.body(&long);
            let t = v[field].as_str().unwrap();
            assert!(t.len() <= most && t.contains("and more"), "{s:?} {}", t.len());
        }
        let ntfy = at(Service::Ntfy, "https://ntfy.sh/a", "tk_1", "").unwrap().1;
        for (status, severity, want) in [("started", "critical", 4), ("started", "warning", 3), ("notice", "note", 3), ("ended", "critical", 2)] {
            assert_eq!(ntfy.body(&message("x", status, severity))["priority"], want);
        }
        assert_eq!(ntfy.header(), Some(("authorization", "Bearer tk_1".into())));
        assert!(!format!("{ntfy:?}").contains("tk_1"));
    }
}
