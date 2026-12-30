//! A confined program cannot open sockets or network interfaces, so those in its options are
//! opened before and it gets their numbers instead.

use super::relay::{Size, size_of};
use anyhow::{Context, Result};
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

/// The options of a disk that another process serves through a socket, with the connection made.
fn server(parts: &[String], open: impl FnOnce(PathBuf, u64) -> Result<i32>) -> Result<Option<Vec<String>>> {
    let Some(of) = parts.iter().find_map(|p| p.strip_suffix("server.type=unix")) else { return Ok(None) };
    let wait = value(parts, &format!("{of}reconnect-delay")).and_then(|s| s.parse().ok()).unwrap_or(0);
    let fd = open(value(parts, &format!("{of}server.path")).context("a server without a path")?.into(), wait)?;
    let gone = [format!("{of}server."), format!("{of}reconnect-delay=")];
    let mut out: Vec<_> = parts.iter().filter(|p| !gone.iter().any(|g| p.starts_with(g))).cloned().collect();
    out.extend([format!("{of}server.type=fd"), format!("{of}server.str={fd}")]);
    Ok(Some(out))
}

/// The same for a disk given as JSON.
fn node(text: String, open: &mut dyn FnMut(Wanted) -> Result<i32>) -> Result<String> {
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&text) else { return Ok(text) };
    if v["server"]["type"] != "unix" {
        return Ok(text);
    }
    let path = v["server"]["path"].as_str().context("a server without a path")?.into();
    let wait = v.as_object_mut().and_then(|o| o.remove("reconnect-delay")).and_then(|s| s.as_u64()).unwrap_or(0);
    v["server"] = serde_json::json!({ "type": "fd", "str": open(Wanted::Relay(path, wait, size_of(&v)))?.to_string() });
    Ok(v.to_string())
}

pub(super) fn hand_over(args: Vec<String>, open: &mut dyn FnMut(Wanted) -> Result<i32>) -> Result<Vec<String>> {
    let mut out = vec![];
    // One that serves an image goes on for as long as somebody reads it. The store may start again meanwhile, with the disk bigger.
    let serves = args.iter().any(|a| a == "--socket");
    let mut args = args.into_iter();
    // For qemu-img these two say what the images look like, wherever they are among the rest.
    let mut images = false;
    while let Some(option) = args.next() {
        images |= option == "--image-opts" || option == "--target-image-opts";
        if images && option != "--socket" {
            out.push(match server(&split(&option), |path, wait| open(if serves { Wanted::Relay(path, wait, Size::AtLeast) } else { Wanted::Connect(path) }))? {
                Some(parts) => join(&parts),
                None => option,
            });
            continue;
        }
        if !["-qmp", "-chardev", "-netdev", "-drive", "-blockdev", "--ctrl", "--socket"].contains(&option.as_str()) {
            out.push(option);
            continue;
        }
        let text = args.next().with_context(|| format!("{option} without a value"))?;
        if option == "--socket" {
            open(Wanted::Activate(text.into()))?;
            continue;
        }
        if option == "-blockdev" {
            out.extend([option, node(text, open)?]);
            continue;
        }
        let mut parts = split(&text);
        let path = |key| value(&parts, key).map(PathBuf::from);
        match option.as_str() {
            "-qmp" => {
                if let Some(path) = text.strip_prefix("unix:").and(parts[0].strip_prefix("unix:")) {
                    let fd = open(Wanted::Listen(path.into()))?;
                    out.extend(["-chardev".into(), format!("socket,id=qmp,fd={fd},server=on,wait=on"), "-mon".into(), "chardev=qmp,mode=control".into()]);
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
            "-drive" => {
                if let Some(with) = server(&parts, |path, wait| open(Wanted::Relay(path, wait, Size::Exact)))? {
                    parts = with;
                }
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
    use serde_json::{Value, json};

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
        let (s, w) = run(&["-S", "-qmp", "unix:/a,,b/qmp.sock,server=on,wait=on", "-chardev", "socket,id=tpm,path=/a/tpm.sock", "-chardev", "socket,path=/a/agent.sock,server=on,wait=off,id=agent"]);
        assert_eq!(s, "-S -chardev socket,id=qmp,fd=7,server=on,wait=on -mon chardev=qmp,mode=control -chardev socket,id=tpm,fd=8 -chardev socket,server=on,wait=off,id=agent,fd=9");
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
        let (s, w) = run(&["-r", "--socket", "/a/base.sock", "--image-opts", "driver=qcow2,file.driver=nbd,file.reconnect-delay=300,file.server.path=/a/1.nbd,file.server.type=unix,force-share=on"]);
        assert_eq!((s.as_str(), w), ("-r --image-opts driver=qcow2,file.driver=nbd,force-share=on,file.server.type=fd,file.server.str=8", vec![Wanted::Activate("/a/base.sock".into()), Wanted::Relay("/a/1.nbd".into(), 300, Size::AtLeast)]));
        let (s, w) = run(&["convert", "--image-opts", "-O", "raw", "driver=qcow2,file.driver=nbd,file.reconnect-delay=300,file.server.path=/a/1.nbd,file.server.type=unix", "/out,,raw"]);
        assert_eq!((s.as_str(), w), ("convert --image-opts -O raw driver=qcow2,file.driver=nbd,file.server.type=fd,file.server.str=7 /out,,raw", vec![Wanted::Connect("/a/1.nbd".into())]));
        let (s, w) = run(&["convert", "-n", "--image-opts", "driver=qcow2,file.filename=/x", "--target-image-opts", "file.driver=nbd,file.server.path=/b,file.server.type=unix"]);
        assert_eq!((s.as_str(), w), ("convert -n --image-opts driver=qcow2,file.filename=/x --target-image-opts file.driver=nbd,file.server.type=fd,file.server.str=7", vec![Wanted::Connect("/b".into())]));
        let (s, w) = run(&["-drive", "if=none,file.driver=nbd,file.export=s1,file.reconnect-delay=300,file.server.path=/a/1.nbd,file.server.type=unix", "-drive", "if=none,file=a,,b"]);
        assert_eq!((s.as_str(), w), ("-drive if=none,file.driver=nbd,file.export=s1,file.server.type=fd,file.server.str=7 -drive if=none,file=a,,b", vec![Wanted::Relay("/a/1.nbd".into(), 300, Size::Exact)]));
        let (s, w) = run(&["-blockdev", r#"{"driver":"nbd","export":"d","reconnect-delay":30,"server":{"path":"/a,b","type":"unix"}}"#]);
        assert_eq!((s.as_str(), w), (r#"-blockdev {"driver":"nbd","export":"d","server":{"str":"7","type":"fd"}}"#, vec![Wanted::Relay("/a,b".into(), 30, Size::Exact)]));
        let (s, w) = run(&["--ctrl", "type=unixio,path=tpm.sock,mode=0600"]);
        assert_eq!((s.as_str(), w), ("--ctrl type=unixio,fd=7", vec![Wanted::Listen("tpm.sock".into())]));
    }

    #[test]
    fn the_rest_stays_as_it_was() {
        let args = ["-qmp", "tcp:127.0.0.1:9,server=on,wait=off", "-drive", "if=none,file=a,,b", "-blockdev", "{\"driver\":\"nbd\",\"server\":{\"type\":\"inet\"}}", "--image-opts", "driver=qcow2,file.filename=/a,,b"];
        assert_eq!(run(&args), (args.join(" "), vec![]));
    }
}
