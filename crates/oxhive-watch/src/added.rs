//! Destinations added from the page. They have a file of their own: the one of root is never written, and an
//! earlier version, which does not know this one, leaves it as it is and goes on with the other.
//!
//! What is wrong is said without repeating any of what was given: it ends up in the audit log.

use crate::chat::Service;
use crate::config::{Email, Secret, Tls, Webhook, check_name};
use crate::guard::{Reach, addresses, is_inside};
use crate::notify::Sender;
use crate::write_private;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;

const MOST: usize = 20;
const LIST: &str = "destinations";

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Added {
    Webhook {
        name: String,
        url: String,
        secret: String,
        /// Somebody accepted that it is this node or its private network.
        #[serde(default)]
        inside: bool,
    },
    Email {
        name: String,
        server: String,
        #[serde(default)]
        port: Option<u16>,
        #[serde(default)]
        tls: Tls,
        from: String,
        to: Vec<String>,
        #[serde(default)]
        user: Option<String>,
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        inside: bool,
    },
    /// A service that shows it to people, written as it wants.
    Chat {
        name: String,
        service: Service,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        token: Option<String>,
        #[serde(default)]
        to: Option<String>,
        #[serde(default)]
        inside: bool,
    },
}

#[derive(Clone, Debug)]
pub enum Destination {
    Webhook(Webhook),
    Email(Email),
}

impl Destination {
    pub fn name(&self) -> &str {
        match self {
            Self::Webhook(w) => &w.name,
            Self::Email(e) => &e.name,
        }
    }

    /// What is shown of where it goes: of a webhook only the host, because many services put a password in the rest.
    pub fn target(&self) -> String {
        match self {
            Self::Webhook(w) => w.host(),
            Self::Email(e) => e.to.join(", "),
        }
    }

    pub fn sender(&self) -> anyhow::Result<Sender> {
        match self {
            Self::Webhook(w) => Sender::webhook(w),
            Self::Email(e) => Sender::email(e),
        }
    }
}

fn need(ok: bool, why: &str) -> Result<(), String> {
    ok.then_some(()).ok_or_else(|| why.into())
}

/// A line that fits where it goes.
fn line(s: &str) -> bool {
    (1..=320).contains(&s.len()) && !s.chars().any(char::is_control)
}

impl Added {
    /// The message of the parser may quote a value, and that value may be a password.
    pub fn read(v: &Value) -> Result<Self, String> {
        serde_json::from_value(v.clone()).map_err(|_| "Something is missing, or is not known to this version".into())
    }

    fn inside(&mut self) -> &mut bool {
        match self {
            Self::Webhook { inside, .. } | Self::Email { inside, .. } | Self::Chat { inside, .. } => inside,
        }
    }

    pub fn check(&self) -> Result<Destination, String> {
        match self.clone() {
            Self::Webhook { name, url, secret, inside } => {
                check_name(&name).map_err(|_| BAD_NAME)?;
                let u = Url::parse(&url).map_err(|_| "The address is not valid: it is like https://hooks.example.com/oxhive")?;
                need(url.len() <= 2000 && u.host_str().is_some() && matches!(u.scheme(), "https" | "http"), "The address has to start with https://")?;
                need(u.scheme() == "https" || inside, "http:// is not encrypted: use https://, or accept that the address is inside your network")?;
                need(u.username().is_empty() && u.password().is_none(), "The address cannot carry a user or password before the name")?;
                need((16..=200).contains(&secret.len()) && secret.bytes().all(|b| b.is_ascii_graphic()), "The secret needs from 16 to 200 letters, digits or signs, without spaces")?;
                Ok(Destination::Webhook(Webhook { name, url, secret_file: PathBuf::new(), allow_private: inside, ca_file: None, secret: Secret(secret), page: true, chat: None }))
            }
            Self::Chat { name, service, url, token, to, inside } => {
                check_name(&name).map_err(|_| BAD_NAME)?;
                let (url, chat) = service.at(url, token, to)?;
                need(url.scheme() == "https" || inside, "http:// is not encrypted: use https://, or accept that the address is inside your network")?;
                Ok(Destination::Webhook(Webhook { name, url: url.into(), secret_file: PathBuf::new(), allow_private: inside, ca_file: None, secret: Secret::default(), page: true, chat: Some(chat) }))
            }
            Self::Email { name, server, port, tls, from, to, user, password, inside } => {
                check_name(&name).map_err(|_| BAD_NAME)?;
                let named = (1..=253).contains(&server.len()) && server.bytes().all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b));
                need(named, "The mail server is a name, like smtp.example.com")?;
                need(port != Some(0), "The port goes from 1 to 65535")?;
                let address = |a: &String| line(a) && a.parse::<lettre::message::Mailbox>().is_ok();
                need(address(&from), "The sender is not an e-mail address")?;
                need((1..=20).contains(&to.len()) && to.iter().all(address), "It needs from 1 to 20 recipients, and one is missing or is not an e-mail address")?;
                need(user.is_some() == password.is_some(), "The user and the password of the mail server go together")?;
                need(user.iter().chain(&password).all(|s| line(s)), "The user or the password of the mail server is empty or too long")?;
                let password = Secret(password.unwrap_or_default());
                Ok(Destination::Email(Email { name, server, port, tls, from, to, user, password_file: None, ca_file: None, password, allow_private: inside, page: true }))
            }
        }
    }

    /// Where it leads now. What nobody accepted is refused, and what was accepted without need is not kept,
    /// so that a name that changes later gains nothing. When sending it is looked at again.
    pub async fn reach(&mut self) -> Result<(), String> {
        let (host, plain) = match self.check()? {
            Destination::Webhook(w) => (w.host(), w.url.starts_with("http:")),
            Destination::Email(e) => (e.server, false),
        };
        let inside = *self.inside();
        const LOST: &str = "This node does not find that name: check it, or the DNS of the node";
        let found = tokio::time::timeout(Duration::from_secs(8), addresses(&host, 0)).await.map_err(|_| LOST)?.map_err(|_| LOST)?;
        let ours = found.iter().any(|a| is_inside(a.ip()));
        need(!ours || inside, "It is an address of this node or of a private network. If that is right, accept it below")?;
        need(!plain || found.iter().all(|a| is_inside(a.ip())), "http:// is not encrypted, so it is only for addresses inside your network, and this one is outside")?;
        need(found.iter().any(|a| Reach::Page { inside, plain }.fits(a.ip())), "That address cannot be used: it is of a kind that never leads to a server of yours")?;
        *self.inside() = ours;
        Ok(())
    }
}

const BAD_NAME: &str = "The name needs from 1 to 32 lowercase letters, digits or '-'";

/// The document is kept as it was read, with what this version does not understand.
pub struct Store {
    file: PathBuf,
    doc: Value,
    /// Why nothing can be changed.
    broken: Option<String>,
}

impl Store {
    /// With the destinations that can be used and what the administrator must know.
    pub fn open(file: PathBuf, taken: &[String]) -> (Self, Vec<Destination>, Vec<String>) {
        let read = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice::<Value>(&b).ok().filter(|d| d[LIST].is_array()).ok_or("it is damaged, or of a later version".to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({ LIST: [] })),
            Err(e) => Err(e.to_string()),
        };
        let (doc, broken) = match read {
            Ok(d) => (d, None),
            Err(why) => (Value::Null, Some(format!("The destinations added from the page cannot be read, so nobody is told there. {}: {why}", file.display()))),
        };
        let (mut good, mut notes): (Vec<Destination>, Vec<String>) = (vec![], broken.iter().cloned().collect());
        for v in doc[LIST].as_array().into_iter().flatten() {
            let name: String = v["name"].as_str().unwrap_or("without name").chars().filter(|c| !c.is_control()).take(32).collect();
            let used = |n: &str| taken.iter().any(|t| t == n) || good.iter().any(|d| d.name() == n);
            match Added::read(v).and_then(|a| a.check()) {
                Ok(d) if used(d.name()) => notes.push(format!("There are two destinations called {name}, and the one added from the page is not used: give another name to the one in the file")),
                Ok(d) => good.push(d),
                Err(why) => notes.push(format!("Nobody is told at the destination {name}, added from the page. {why}")),
            }
        }
        (Self { file, doc, broken }, good, notes)
    }

    pub fn has(&self, name: &str) -> bool {
        self.doc[LIST].as_array().is_some_and(|l| l.iter().any(|v| v["name"] == name))
    }

    async fn write(&mut self, list: Vec<Value>) -> Result<(), String> {
        let mut doc = self.doc.clone();
        doc[LIST] = list.into();
        let (file, bytes) = (self.file.clone(), serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?);
        let done = tokio::task::spawn_blocking(move || write_private(&file, &bytes)).await.map_err(|e| e.to_string())?;
        done.map_err(|e| format!("It could not be saved: {e:#}"))?;
        self.doc = doc;
        Ok(())
    }

    fn list(&self) -> Result<Vec<Value>, String> {
        self.broken.clone().map_or_else(|| Ok(self.doc[LIST].as_array().cloned().unwrap_or_default()), Err)
    }

    pub async fn add(&mut self, new: &Added) -> Result<(), String> {
        let mut list = self.list()?;
        need(list.len() < MOST, "There are 20 destinations added from the page already: remove one first")?;
        list.push(serde_json::to_value(new).map_err(|e| e.to_string())?);
        self.write(list).await
    }

    pub async fn remove(&mut self, name: &str) -> Result<(), String> {
        let mut list = self.list()?;
        list.retain(|v| v["name"] != name);
        self.write(list).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hook(url: &str, inside: bool) -> Value {
        json!({ "kind": "webhook", "name": "ops", "url": url, "secret": "0123456789abcdef-S3CRET", "inside": inside })
    }

    fn mail(more: Value) -> Value {
        let mut v = json!({ "kind": "email", "name": "admins", "server": "smtp.example.com", "from": "Oxhive <a@example.com>", "to": ["b@example.com"], "user": "u", "password": "pa55word S3CRET" });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        v
    }

    #[test]
    fn what_is_wrong_is_said_without_repeating_it() {
        let check = |v: Value| Added::read(&v).and_then(|a| a.check());
        check(hook("https://hooks.example.com/S3CRET", false)).unwrap();
        check(hook("http://hooks.example.com/S3CRET", true)).unwrap();
        check(mail(json!({ "port": 2525, "tls": "starttls" }))).unwrap();
        let mut odd = hook("https://hooks.example.com/", false);
        odd["secret"] = json!("S3CRET");
        let mut more = hook("https://hooks.example.com/", false);
        more["S3CRET"] = json!(1);
        for bad in [
            hook("http://hooks.example.com/S3CRET", false), hook("ftp://hooks.example.com/S3CRET", true), hook("https://u:S3CRET@example.com/", false), hook("S3CRET", false), odd, more,
            mail(json!({ "port": "S3CRET" })), mail(json!({ "port": 0 })), mail(json!({ "tls": "S3CRET" })), mail(json!({ "server": "S3CRET/x" })), mail(json!({ "from": "S3CRET" })), mail(json!({ "from": "a@example.com\r\nBcc: S3CRET@example.com" })),
            mail(json!({ "to": [] })), mail(json!({ "to": ["S3CRET"] })), mail(json!({ "user": null })), mail(json!({ "password": "" })), mail(json!({ "name": "S3CRET x" })),
        ] {
            let why = check(bad.clone()).unwrap_err();
            assert!(!why.contains("S3CRET"), "{why}");
        }
        let d = check(mail(json!({}))).unwrap();
        assert!(!format!("{d:?}").contains("S3CRET"));
        let chat = |more: Value| { let mut v = json!({ "kind": "chat", "name": "team" }); v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone()); v };
        let d = check(chat(json!({ "service": "telegram", "token": "1:S3CRETS3CRETS3CRETS3CRET", "to": "5" }))).unwrap();
        assert!(d.target() == "api.telegram.org" && !format!("{d:?}").contains("S3CRET"));
        for bad in [json!({ "service": "S3CRET" }), json!({ "service": "slack", "url": "http://example.com/S3CRET" }), json!({ "service": "telegram", "token": "S3CRET", "to": "5" }), json!({ "service": "ntfy", "url": "https://ntfy.sh/", "token": "S3CRET" })] {
            let why = check(chat(bad)).unwrap_err();
            assert!(!why.contains("S3CRET"), "{why}");
        }
    }

    #[tokio::test]
    async fn inside_has_to_be_accepted() {
        for (url, inside) in [("https://127.0.0.1/", true), ("https://[::1]:9/", true), ("https://localhost/", true), ("http://10.0.0.1/", true), ("https://1.1.1.1/", false)] {
            let reach = async |accepted| {
                let mut a = Added::read(&hook(url, accepted)).unwrap();
                a.reach().await.map(|()| *a.inside())
            };
            assert_eq!(reach(true).await, Ok(inside), "{url}: what was accepted without need is not kept");
            assert_eq!(reach(false).await.is_ok(), !inside, "{url}");
        }
        for never in ["https://169.254.169.254/", "https://0.0.0.0/", "http://1.1.1.1/"] {
            assert!(Added::read(&hook(never, true)).unwrap().reach().await.is_err(), "{never}");
        }
        let mut m = Added::read(&mail(json!({ "server": "127.0.0.1" }))).unwrap();
        assert!(m.reach().await.unwrap_err().contains("accept it below"));
    }

    #[tokio::test]
    async fn keeps_what_it_does_not_understand() {
        let dir = std::env::temp_dir().join(format!("oxhive-watch-added-{}", crate::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("destinations.json");
        let later = json!({ "kind": "pager", "name": "later", "x": 1 });
        write_private(&file, json!({ "destinations": [later, hook("https://hooks.example.com/a", false)], "more": 2 }).to_string().as_bytes()).unwrap();
        let (mut s, good, notes) = Store::open(file.clone(), &[]);
        assert_eq!((good.len(), notes.len(), good[0].name()), (1, 1, "ops"));
        assert!(notes[0].contains("later") && s.has("later"));
        s.add(&Added::read(&mail(json!({}))).unwrap()).await.unwrap();
        s.remove("ops").await.unwrap();
        let v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!((&v["more"], &v["destinations"][0], &v["destinations"][1]["name"], v["destinations"].as_array().unwrap().len()), (&json!(2), &later, &json!("admins"), 2));
        // The one of root wins.
        let (_, good, notes) = Store::open(file.clone(), &["admins".into()]);
        assert_eq!((good.len(), notes.len()), (0, 2));

        std::fs::write(&file, b"{oops").unwrap();
        let (mut s, good, notes) = Store::open(file.clone(), &[]);
        assert!(good.is_empty() && notes.len() == 1);
        assert!(s.add(&Added::read(&mail(json!({}))).unwrap()).await.is_err() && s.remove("ops").await.is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{oops", "it is left as it was");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
