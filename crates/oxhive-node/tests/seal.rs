//! With a `systemd-creds` that is a script: the real one, with a TPM, is tried where there is one.
#![cfg(unix)]

use oxhive_node::proto::Fault;
use oxhive_node::seal::{Ask, Sealer};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

struct Tools(PathBuf);

impl Tools {
    fn new(name: &str, script: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxhive-seal-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tool = dir.join("systemd-creds");
        std::fs::write(&tool, format!("#!/bin/sh\n{script}")).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(dir.join("lib/x86_64-linux-gnu")).unwrap();
        for l in ["esys", "mu", "rc", "tcti-device"] {
            std::fs::write(dir.join(format!("lib/x86_64-linux-gnu/libtss2-{l}.so.0")), "").unwrap();
        }
        Self(dir)
    }

    fn ask(&self, ask: Ask) -> Result<serde_json::Value, Fault> {
        Sealer { tools: Some(self.0.clone()), device: None, usr: Some(self.0.clone()) }.answer(ask)
    }
}

impl Drop for Tools {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const HAS: &str = r#"[ "$1" = has-tpm2 ] && { printf 'yes\n+firmware\n+driver\n+system\n+subsystem\n+libraries\n'; exit; }"#;

#[test]
fn wraps_and_opens_a_key() {
    // Base64 is what it does.
    let t = Tools::new("ok", &format!("{HAS}\ncase $1 in encrypt) base64 -w 40;; decrypt) base64 -d;; esac"));
    let key = "0123456789abcdef".repeat(4);
    t.ask(Ask::Ready {}).unwrap();
    let blob = t.ask(Ask::Seal { key: key.clone() }).unwrap().as_str().unwrap().to_string();
    assert!(!blob.contains(char::is_whitespace) && blob.len() > 64);
    assert_eq!(t.ask(Ask::Open { blob }).unwrap(), key);
    for bad in ["", "a b", "$(id)", "Zm9v"] {
        assert!(t.ask(Ask::Open { blob: bad.into() }).is_err(), "{bad}");
    }
    assert!(matches!(t.ask(Ask::Seal { key: "x".into() }), Err(Fault::Refused(_))));
}

#[test]
fn says_what_is_missing() {
    let bios = Tools::new("bios", "[ \"$1\" = has-tpm2 ] && { printf 'partial\\n-firmware\\n+driver\\n+system\\n+subsystem\\n+libraries\\n'; exit 4; }\ncase $1 in encrypt) base64 -w 40;; decrypt) base64 -d;; esac");
    // It starts with BIOS, and it has one.
    bios.ask(Ask::Ready {}).unwrap();
    bios.ask(Ask::Seal { key: "0".repeat(64) }).unwrap();
    let none = Tools::new("none", "printf 'partial\\n-firmware\\n-driver\\n+system\\n+subsystem\\n-libraries\\n'; exit 19");
    assert!(none.ask(Ask::Ready {}).unwrap_err().to_string().contains("has no TPM"));
    let bare = Tools::new("bare", "printf 'partial\\n+firmware\\n+driver\\n+system\\n+subsystem\\n-libraries\\n'; exit 1");
    assert!(bare.ask(Ask::Seal { key: "0".repeat(64) }).unwrap_err().to_string().contains("does not find the libraries"));
    // systemd says nothing of the last one, and both are named with their packages, and no other.
    let two = Tools::new("two", &format!("{HAS}\necho 'Not supported' >&2; exit 1"));
    for l in ["rc", "tcti-device"] {
        std::fs::remove_file(two.0.join(format!("lib/x86_64-linux-gnu/libtss2-{l}.so.0"))).unwrap();
    }
    for ask in [Ask::Ready {}, Ask::Seal { key: "0".repeat(64) }, Ask::Open { blob: "Zm9v".into() }] {
        let said = two.ask(ask).unwrap_err().to_string();
        assert!(said.contains("libtss2-rc.so.0, libtss2-tcti-device.so.0") && said.ends_with("apt install libtss2-rc0t64 libtss2-tcti-device0t64") && !said.contains("esys"), "{said}");
    }
    let cleared = Tools::new("cleared", &format!("{HAS}\necho 'Failed to unseal: integrity check failed' >&2; exit 1"));
    assert!(cleared.ask(Ask::Open { blob: "Zm9v".into() }).unwrap_err().to_string().contains("integrity check failed"));
    // One that does not give back the same is not trusted.
    let liar = Tools::new("liar", &format!("{HAS}\ncat >/dev/null; printf %064d 7"));
    assert!(liar.ask(Ask::Seal { key: "0".repeat(64) }).unwrap_err().to_string().contains("does not give back"));
}

/// The real `systemd-creds` with a TPM made of software. It needs `swtpm`, and the libraries that
/// systemd uses for the TPM with the one that talks to it (`libtss2-tcti-swtpm`).
#[test]
#[ignore = "needs swtpm and the libraries of the TPM"]
fn a_real_tpm() {
    use std::process::{Child, Command, Stdio};
    struct Tpm(Child, u16);
    impl Drop for Tpm {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let dir = std::env::temp_dir().join(format!("oxhive-seal-tpm-{}", std::process::id()));
    let start = |state: &str| {
        let state = dir.join(state);
        std::fs::create_dir_all(&state).unwrap();
        // Two in a row, which is what the library expects.
        let port = (0..100).map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()).find(|p| *p < 65535 && std::net::TcpListener::bind(("127.0.0.1", p + 1)).is_ok()).unwrap();
        let child = Command::new("swtpm").args(["socket", "--tpm2", "--flags", "not-need-init,startup-clear"])
            .arg("--tpmstate").arg(format!("dir={}", state.display()))
            .arg("--server").arg(format!("type=tcp,port={port},bindaddr=127.0.0.1,disconnect"))
            .arg("--ctrl").arg(format!("type=tcp,port={},bindaddr=127.0.0.1", port + 1))
            .stdin(Stdio::null()).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
        Tpm(child, port)
    };
    let ask = |t: &Tpm, a: Ask| Sealer { tools: None, device: Some(format!("swtpm:host=127.0.0.1,port={}", t.1)), usr: None }.answer(a);
    let key = "0123456789abcdef".repeat(4);
    let first = start("one");
    let blob = ask(&first, Ask::Seal { key: key.clone() }).unwrap().as_str().unwrap().to_string();
    assert!(blob.len() < 8 << 10, "{}", blob.len());
    drop(first);
    // After a restart, the same one opens it; and one that was cleared, or is another, does not.
    let again = start("one");
    assert_eq!(ask(&again, Ask::Open { blob: blob.clone() }).unwrap(), key);
    let other = start("two");
    let why = ask(&other, Ask::Open { blob }).unwrap_err().to_string();
    assert!(why.contains("does not open it"), "{why}");
    drop((again, other));
    std::fs::remove_dir_all(dir).unwrap();
}
