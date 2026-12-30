//! Sends one message to one destination. Queue and retries belong to the engine.

use crate::chat::Chat;
use crate::config::{Email, Secret, Tls, Webhook};
use crate::engine::{Failure, Message};
use crate::guard::{Reach, Resolver, reachable};
use crate::utc;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use hmac::{Hmac, KeyInit, Mac};
use lettre::message::Mailbox;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Certificate, Tls as SmtpTls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use std::sync::Arc;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(15);

pub enum Sender {
    Webhook { client: reqwest::Client, url: reqwest::Url, secret: Secret, chat: Option<Chat> },
    Email { server: Box<Server>, from: Mailbox, to: Vec<Mailbox> },
}

pub struct Server {
    host: String,
    port: u16,
    tls: SmtpTls,
    login: Option<Credentials>,
    /// `None` for the one that root wrote.
    reach: Option<Reach>,
}

impl Server {
    /// The certificate is always the one of the name, also when what is given is one of its addresses.
    fn at(&self, host: &str) -> AsyncSmtpTransport<Tokio1Executor> {
        let mut t = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host).port(self.port).tls(self.tls.clone()).timeout(Some(TIMEOUT));
        if let Some(c) = &self.login {
            t = t.credentials(c.clone());
        }
        t.build()
    }

    async fn transport(&self) -> Result<AsyncSmtpTransport<Tokio1Executor>, Failure> {
        let Some(reach) = self.reach else { return Ok(self.at(&self.host)) };
        let found = reachable(&self.host, self.port, reach).await.map_err(|e| Failure { text: clip(&format!("cannot connect: {e}")), refused: false })?;
        let mut at = found[0];
        // The first may be of a kind that this network does not have. After the greeting it is too late to try another: it could arrive twice.
        for a in found.iter().take(4).filter(|_| found.len() > 1) {
            if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_secs(4), tokio::net::TcpStream::connect(a)).await {
                at = *a;
                break;
            }
        }
        Ok(self.at(&at.ip().to_string()))
    }
}

/// As in the Standard Webhooks specification, so that receivers can use existing libraries.
pub fn sign(secret: &Secret, id: &str, at: u64, body: &[u8]) -> String {
    let key = secret.0.strip_prefix("whsec_").and_then(|k| BASE64.decode(k).ok()).unwrap_or_else(|| secret.0.clone().into_bytes());
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&key).expect("any length is valid");
    mac.update(format!("{id}.{at}.").as_bytes());
    mac.update(body);
    format!("v1,{}", BASE64.encode(mac.finalize().into_bytes()))
}

fn clip(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(300).collect()
}

/// The causes too, because "error sending request" helps nobody. Never the address.
fn why(e: reqwest::Error) -> String {
    if e.is_timeout() {
        return "no answer in time".into();
    }
    let e = e.without_url();
    let mut last: &dyn std::error::Error = &e;
    while let Some(s) = last.source() {
        last = s;
    }
    clip(&format!("cannot connect: {last}"))
}

pub fn subject(m: &Message) -> String {
    let what = match m.alerts.as_slice() {
        [a] if a.status == "ended" => format!("Ended: {}", a.title),
        [a] => a.title.clone(),
        all => {
            let ended = all.iter().filter(|a| a.status == "ended").count();
            let started = all.len() - ended;
            let parts = [(started, "started"), (ended, "ended")];
            let parts: Vec<_> = parts.iter().filter(|p| p.0 > 0).map(|(n, w)| format!("{n} {}", w)).collect();
            format!("{} alerts: {}", all.len(), parts.join(", "))
        }
    };
    clip(&format!("[Oxhive {}] {what}", m.node))
}

pub fn text(m: &Message) -> String {
    let mut out = String::new();
    for a in &m.alerts {
        if a.status == "notice" {
            out += &format!("{}\n\n{}\n\n", a.title, a.detail);
            continue;
        }
        let head = if a.status == "ended" { "ENDED" } else if a.severity == "critical" { "CRITICAL" } else { "WARNING" };
        out += &format!("{head}: {}\n{}\nSince {}", a.title, a.detail, utc(a.started));
        if let Some(t) = a.ended {
            out += &format!(", until {}", utc(t));
        }
        out += "\n\n";
    }
    out + &format!("Node {}, {}\n", m.node, utc(m.at))
}

impl Sender {
    pub fn webhook(w: &Webhook) -> Result<Self> {
        let url = reqwest::Url::parse(&w.url)?;
        // An address in numbers does not go through the resolver.
        if let Some(ip) = url.host_str().and_then(|h| h.trim_matches(['[', ']']).parse().ok()) {
            ensure!(w.reach().fits(ip), "that address is not allowed");
        }
        let mut b = reqwest::Client::builder()
            // A redirect would skip the checks made on the address.
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(Resolver { reach: w.reach() }))
            .timeout(TIMEOUT)
            .user_agent("oxhive");
        if let Some(f) = &w.ca_file {
            let pem = std::fs::read(f).with_context(|| format!("cannot read {}", f.display()))?;
            b = b.add_root_certificate(reqwest::Certificate::from_pem(&pem)?);
        }
        Ok(Self::Webhook { client: b.build()?, url, secret: w.secret.clone(), chat: w.chat.clone() })
    }

    pub fn email(e: &Email) -> Result<Self> {
        let mut p = TlsParameters::builder(e.server.clone());
        if let Some(f) = &e.ca_file {
            let pem = std::fs::read(f).with_context(|| format!("cannot read {}", f.display()))?;
            p = p.add_root_certificate(Certificate::from_pem(&pem)?);
        }
        let p = p.build()?;
        let (tls, port) = match e.tls {
            Tls::Implicit => (SmtpTls::Wrapper(p), 465),
            Tls::Starttls => (SmtpTls::Required(p), 587),
        };
        let login = e.user.as_ref().map(|user| Credentials::new(user.clone(), e.password.0.clone()));
        let reach = e.page.then_some(Reach::Page { inside: e.allow_private, plain: false });
        let server = Server { host: e.server.clone(), port: e.port.unwrap_or(port), tls, login, reach };
        let address = |a: &String| a.parse::<Mailbox>().with_context(|| format!("{a:?} is not an e-mail address"));
        Ok(Self::Email { server: Box::new(server), from: address(&e.from)?, to: e.to.iter().map(address).collect::<Result<_>>()? })
    }

    pub async fn send(&self, m: &Message, now: u64) -> Result<(), Failure> {
        let later = |text: String| Failure { text, refused: false };
        let work = async {
            match self {
                Self::Webhook { client, url, secret, chat } => {
                    let body = chat.as_ref().map_or_else(|| serde_json::to_vec(m), |c| serde_json::to_vec(&c.body(m))).map_err(|e| later(e.to_string()))?;
                    let mut ask = client.post(url.clone()).header("content-type", "application/json");
                    ask = match chat {
                        Some(c) => c.header().into_iter().fold(ask, |a, (name, value)| a.header(name, value)),
                        None => ask.header("webhook-id", &m.id).header("webhook-timestamp", now).header("webhook-signature", sign(secret, &m.id, now, &body)),
                    };
                    let r = ask
                        .body(body)
                        .send()
                        .await
                        .map_err(|e| later(why(e)))?;
                    let code = r.status();
                    if code.is_success() {
                        return Ok(());
                    }
                    let text = if code.is_redirection() { "it answered with a redirect, which is not followed".into() } else if chat.is_some() && matches!(code.as_u16(), 400 | 401 | 403 | 404 | 410) {
                        format!("it answered with code {}: its address, its token or its chat is not good, or no longer", code.as_u16())
                    } else { format!("it answered with code {}", code.as_u16()) };
                    Err(Failure { text, refused: (300..500).contains(&code.as_u16()) && !matches!(code.as_u16(), 408 | 425 | 429) })
                }
                Self::Email { server, from, to } => {
                    let mut b = lettre::Message::builder().from(from.clone()).subject(subject(m)).message_id(Some(format!("<{}@oxhive>", m.id)));
                    for a in to {
                        b = b.to(a.clone());
                    }
                    let mail = b.header(lettre::message::header::ContentType::TEXT_PLAIN).body(text(m)).map_err(|e| later(clip(&e.to_string())))?;
                    let sent = server.transport().await?.send(mail).await;
                    sent.map(drop).map_err(|e| Failure { refused: e.is_permanent(), text: clip(&format!("{e}")) })
                }
            }
        };
        tokio::time::timeout(2 * TIMEOUT, work).await.unwrap_or_else(|_| Err(later("no answer in time".into())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example of the Standard Webhooks specification.
    #[test]
    fn signature() {
        let s = Secret("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw".into());
        assert_eq!(sign(&s, "msg_p5jXN8AQM9LWM0D4loKWxJek", 1614265330, br#"{"test": 2432232314}"#), "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=");
    }
}
