//! A confined program cannot open sockets or network interfaces, so those in its options are
//! opened before and it gets their numbers instead.

use super::relay::{Size, size_of};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Debug, PartialEq)]
pub(crate) enum Wanted {
    /// A socket where the program waits for others.
    Listen(PathBuf),
    /// The same for a program that is not told its number: it finds it where systemd would leave it.
    Activate(PathBuf),
    Connect(PathBuf),
    /// The same, but through somebody that connects again if the other end is restarted, and gives
    /// up after so many seconds without it, or if it is not of the size that it was.
    Relay(PathBuf, u64, Size),
    /// An interface that already exists.
    Tap(String),
}

/// `a=b,c=d`, where a literal comma is written twice.
fn split(text: &str) -> Vec<String> {
    text.replace(",,", "\0").split(',').map(|p| p.replace('\0', ",")).collect()
}

fn join(parts: &[String]) -> String {
    parts.iter().map(|p| p.replace(',', ",,")).collect::<Vec<_>>().join(",")
}

fn value<'a>(parts: &'a [String], key: &str) -> Option<&'a str> {
    parts.iter().find_map(|p| p.strip_prefix(key)?.strip_prefix('='))
}

pub(super) fn hand_over(args: Vec<String>, open: &mut dyn FnMut(Wanted) -> Result<i32>) -> Result<Vec<String>> {
    let mut out = vec![];
    let mut args = args.into_iter();
    while let Some(option) = args.next() {
        if !["-qmp", "-chardev", "-netdev", "-blockdev", "--image-opts", "--ctrl", "--socket"].contains(&option.as_str()) {
            out.push(option);
            continue;
        }
        let text = args.next().with_context(|| format!("{option} without a value"))?;
        if option == "--socket" {
            open(Wanted::Activate(text.into()))?;
            continue;
        }
        if option == "-blockdev" {
            let mut node: Value = serde_json::from_str(&text)?;
            if node["server"]["type"] == "unix" {
                let path = node["server"]["path"].as_str().context("a server without a path")?.into();
                let wait = node.as_object_mut().and_then(|o| o.remove("reconnect-delay")).and_then(|s| s.as_u64()).unwrap_or(0);
                node["server"] = json!({ "type": "fd", "str": open(Wanted::Relay(path, wait, size_of(&node)))?.to_string() });
            }
            out.extend([option, node.to_string()]);
            continue;
        }
        let mut parts = split(&text);
        let path = |key| value(&parts, key).map(PathBuf::from);
        match option.as_str() {
            "-qmp" => {
                if let Some(path) = text.strip_prefix("unix:").and(parts[0].strip_prefix("unix:")) {
                    let fd = open(Wanted::Listen(path.into()))?;
                    out.extend(["-chardev".into(), format!("socket,id=qmp,fd={fd},server=on,wait=off"), "-mon".into(), "chardev=qmp,mode=control".into()]);
                    continue;
                }
            }
            "-chardev" if parts[0] == "socket" => {
                if let Some(path) = path("path") {
                    let server = parts.iter().any(|p| p == "server=on" || p == "server");
                    let fd = open(if server { Wanted::Listen(path) } else { Wanted::Connect(path) })?;
                    parts.retain(|p| !p.starts_with("path="));
                    parts.push(format!("fd={fd}"));
                }
            }
            "-netdev" if parts[0] == "tap" => {
                let name = value(&parts, "ifname").with_context(|| format!("unexpected network option: {text}"))?;
                let fd = open(Wanted::Tap(name.into()))?;
                parts.retain(|p| !["ifname=", "script=", "downscript="].iter().any(|k| p.starts_with(k)));
                parts.push(format!("fd={fd}"));
            }
            "--image-opts" if value(&parts, "server.type") == Some("unix") => {
                let fd = open(Wanted::Connect(path("server.path").context("a server without a path")?))?;
                parts.retain(|p| !p.starts_with("server."));
                parts.extend(["server.type=fd".into(), format!("server.str={fd}")]);
            }
            "--ctrl" => {
                if let Some(path) = path("path") {
                    let fd = open(Wanted::Listen(path))?;
                    parts = vec!["type=unixio".into(), format!("fd={fd}")];
                }
            }
            _ => {}
        }
        out.extend([option, join(&parts)]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> (String, Vec<Wanted>) {
        let mut wanted = vec![];
        let args = args.iter().map(|a| a.to_string()).collect();
        let out = hand_over(args, &mut |w| {
            wanted.push(w);
            Ok(wanted.len() as i32 + 6)
        });
        (out.unwrap().join(" "), wanted)
    }

    #[test]
    fn what_has_to_be_opened_becomes_a_number() {
        let (s, w) = run(&["-S", "-qmp", "unix:/a,,b/qmp.sock,server=on,wait=off", "-chardev", "socket,id=tpm,path=/a/tpm.sock", "-chardev", "socket,path=/a/agent.sock,server=on,wait=off,id=agent"]);
        assert_eq!(s, "-S -chardev socket,id=qmp,fd=7,server=on,wait=off -mon chardev=qmp,mode=control -chardev socket,id=tpm,fd=8 -chardev socket,server=on,wait=off,id=agent,fd=9");
        assert_eq!(w, [Wanted::Listen("/a,b/qmp.sock".into()), Wanted::Connect("/a/tpm.sock".into()), Wanted::Listen("/a/agent.sock".into())]);

        let (s, w) = run(&["-netdev", "tap,id=net0,ifname=oxt1,script=no,downscript=no", "-netdev", "tap,id=net1,ifname=oxe1,script=no,downscript=no", "-netdev", "user,id=net2,hostfwd=tcp:127.0.0.1:1-:2"]);
        assert_eq!(s, "-netdev tap,id=net0,fd=7 -netdev tap,id=net1,fd=8 -netdev user,id=net2,hostfwd=tcp:127.0.0.1:1-:2");
        assert_eq!(w, [Wanted::Tap("oxt1".into()), Wanted::Tap("oxe1".into())]);

        let (s, w) = run(&["map", "--image-opts", "driver=nbd,server.type=unix,server.path=/a,,b/nbd.sock,export=disk0"]);
        assert_eq!((s.as_str(), w), ("map --image-opts driver=nbd,export=disk0,server.type=fd,server.str=7", vec![Wanted::Connect("/a,b/nbd.sock".into())]));
        let (s, w) = run(&["-blockdev", r#"{"driver":"nbd","node-name":"from0","reconnect-delay":30,"server":{"type":"unix","path":"/a,b/arrive.sock"}}"#]);
        assert_eq!(serde_json::from_str::<Value>(s.strip_prefix("-blockdev ").unwrap()).unwrap(), json!({ "driver": "nbd", "node-name": "from0", "server": { "type": "fd", "str": "7" } }));
        assert_eq!(w, [Wanted::Relay("/a,b/arrive.sock".into(), 30, Size::Exact)]);
        let export = "base-0123456789abcdef-0";
        let (_, w) = run(&["-blockdev", &json!({ "driver": "nbd", "export": export, "reconnect-delay": 30, "server": { "type": "unix", "path": "/a" } }).to_string()]);
        assert_eq!(w, [Wanted::Relay("/a".into(), 30, Size::AtLeast)]);
        let (s, w) = run(&["-t", "--socket", "/a/base.sock"]);
        assert_eq!((s.as_str(), w), ("-t", vec![Wanted::Activate("/a/base.sock".into())]));
        let (s, w) = run(&["--ctrl", "type=unixio,path=tpm.sock,mode=0600"]);
        assert_eq!((s.as_str(), w), ("--ctrl type=unixio,fd=7", vec![Wanted::Listen("tpm.sock".into())]));
    }

    #[test]
    fn the_rest_stays_as_it_was() {
        let args = ["-qmp", "tcp:127.0.0.1:9,server=on,wait=off", "-drive", "if=none,file=a,,b", "--image-opts", "driver=qcow2,file.filename=/a,,b"];
        assert_eq!(run(&args), (args.join(" "), vec![]));
    }
}
