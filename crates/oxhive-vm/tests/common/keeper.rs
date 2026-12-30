//! A keeper made up: it says how the node is, does nothing, and remembers what it was asked.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct Keeper {
    pub asked: Arc<Mutex<Vec<Value>>>,
    /// How SSH is.
    pub is: Arc<Mutex<String>>,
    /// The change that waits.
    pub pending: Arc<Mutex<Value>>,
    /// What it answers when a change is made. Null: nothing waits.
    pub made: Arc<Mutex<Value>>,
    /// Whether the change that it shows turns off the light of the only card. Null: it does not.
    pub dark: Arc<Mutex<Value>>,
    /// The parts that come off.
    pub parts: Arc<Mutex<Value>>,
}

impl Keeper {
    pub fn start(at: &Path) -> Self {
        let this = Self { is: Arc::new(Mutex::new("Possible".into())), ..Default::default() };
        let (l, k) = (std::os::unix::net::UnixListener::bind(at).unwrap(), this.clone());
        std::thread::spawn(move || {
            for s in l.incoming().map_while(Result::ok) {
                let mut line = String::new();
                BufReader::new(&s).read_line(&mut line).unwrap();
                let q: Value = serde_json::from_str(&line).unwrap();
                let (is, pending) = (k.is.lock().unwrap().clone(), k.pending.lock().unwrap().clone());
                let answer = match q["op"].as_str().unwrap() {
                    "look" => json!({ "points": [{ "id": "ssh.password", "what": "w", "is": is, "should": "s", "good": is == "No", "why": "y", "notes": [], "fix": true, "unfixed": null }], "pending": pending, "last": [], "undo": [] }),
                    "show" | "showback" => json!({ "thing": q["thing"], "points": q["points"].as_array().cloned().unwrap_or_default(), "steps": [], "wake": [], "guarded": true, "warnings": [], "names": [], "dark": *k.dark.lock().unwrap(), "sum": "abc" }),
                    "make" | "back" | "reached" => k.made.lock().unwrap().clone(),
                    "drop" => json!([]),
                    "parts" => k.parts.lock().unwrap().clone(),
                    "turn" => json!({ "part": q["part"], "enabled": q["on"], "active": q["on"], "missing": [], "used": [] }),
                    _ => Value::Null,
                };
                k.asked.lock().unwrap().push(q);
                let _ = (&s).write_all(json!({ "Ok": answer }).to_string().as_bytes());
            }
        });
        this
    }

    /// What it was asked to do, and by whom, without the looks.
    pub fn did(&self) -> Vec<(String, String)> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        self.asked.lock().unwrap().iter().filter(|q| !["look", "parts", "show", "showback"].contains(&q["op"].as_str().unwrap())).map(|q| (text(&q["op"]), text(&q["by"]))).collect()
    }
}
