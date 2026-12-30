//! Going back to a version that does not know of services, and coming again, with the real programs of
//! both. Linux and root only, and the program of the other version, built before:
//!
//!   OXHIVE_NET_BEFORE=/path/oxhive-net CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -nE" \
//!     cargo test -p oxhive-net --test front_before_netns -- --ignored --nocapture
#![cfg(target_os = "linux")]

#[path = "common/front_lab.rs"]
mod lab;

use lab::*;
use serde_json::{Value, json};

impl Lab {
    fn state(&self) -> Value {
        self.call("GET", "/v1/vm/state", Value::Null).unwrap()
    }

    /// As systemd ends it, so that it leaves the filter as every version writes it. Killed, its table stays marked as one that outlives whoever
    /// made it, and the kernel of Debian 13 lets nobody load it without that mark until it is deleted.
    fn end(&mut self) {
        sh(&format!("kill -TERM {}", self.module.as_ref().unwrap().id()));
        let start = std::time::Instant::now();
        while self.module.as_mut().unwrap().try_wait().unwrap().is_none() {
            assert!(start.elapsed() < std::time::Duration::from_secs(20), "it does not end");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        self.module = None;
    }

    /// The node starts again: the kernel has nothing of ours, and the machines do not run.
    fn restart(&mut self) {
        stop(&mut self.module);
        stop(&mut self.front);
        let links = sh(&format!("ip -n {}node -o link | grep -oE '^[0-9]+: ox[a-z][^:@ ]*' | cut -d' ' -f2 | sort -u", self.prefix));
        for l in links.lines() {
            let _ = std::process::Command::new("ip").args(["-n", &format!("{}node", self.prefix), "link", "del", l]).output();
        }
        sh(&format!("ip netns exec {0}node nft flush ruleset; while ip -n {0}node rule del table 14794 2>/dev/null; do :; done; ip -n {0}node route flush table 14794 2>/dev/null || true", self.prefix));
    }
}

#[test]
#[ignore = "needs Linux, root, and the program of a version without services in OXHIVE_NET_BEFORE"]
fn the_version_of_before_has_its_networks_and_the_services_come_back() {
    let before = std::env::var("OXHIVE_NET_BEFORE").expect("OXHIVE_NET_BEFORE has to say where the program of the version of before is");
    let mut lab = Lab::new();
    lab.serve();
    lab.machines();
    lab.share();
    lab.change(|i| {
        i["groups"] = json!([{ "name": "webs", "vms": ["vm-1", "vm-2"] }, { "name": "far", "vms": ["vm-5"] }, { "name": "friends", "vms": ["vm-3"] }]);
        i["rules"] = json!([{ "name": "direct", "from": { "group": "friends" }, "to": "webs", "services": ["tcp/8080"] }]);
        i["networks"][0]["fronts"] = json!([{ "name": "web", "address": WEB, "port": 80, "to_port": 8080, "to": "webs" }]);
        i["networks"][1]["fronts"] = json!([{ "name": "web", "address": FAR, "port": 80, "to_port": 8080, "to": "far" }]);
    });
    let (web, direct) = (format!("{WEB}:80"), "10.20.0.2:8080");
    wait("the service answers", || lab.who("vm3", &web).is_some());

    // The first machine has a limit too, which that version does not know either.
    let limited = |lab: &Lab| sh(&format!("ip netns exec {}node nft list ruleset", lab.prefix)).lines().any(|l| l.contains("limit rate over") && l.contains("bytes/second"));
    assert!(!limited(&lab));
    lab.cards(Some(100));
    assert!(limited(&lab) && lab.who("vm3", &web).is_some());

    // Back, without the node starting again. Its networks and its filter are the same.
    lab.end();
    lab.serve_with(&before, false);
    let s = lab.state();
    println!("with the version of before: {} problems {} warnings {}", s["networks"], s["problems"], s["warnings"]);
    assert_eq!(s["intent"]["networks"].as_array().unwrap().len(), 2);
    assert!(lab.who("vm3", direct).is_some() && lab.who("vm4", direct).is_none(), "the rules are not the same");
    lab.change(|i| i["rules"].as_array_mut().unwrap().push(json!({ "name": "more", "from": { "group": "friends" }, "to": "webs", "services": ["icmp"] })));
    println!("the service, while that version runs: {:?}", lab.who("vm3", &web));

    // And now the node starts with it.
    lab.restart();
    lab.serve_with(&before, false);
    lab.plug();
    assert!(!limited(&lab), "that one knows of no limits");
    assert!(lab.who("vm3", direct).is_some() && lab.who("vm4", direct).is_none(), "the rules are not the same");
    let s = lab.state();
    assert!(s["networks"].as_array().unwrap().iter().all(|n| n["problems"] == json!([])), "{s}");
    assert_eq!(s["intent"]["rules"].as_array().unwrap().len(), 2);
    let rules = sh(&format!("ip netns exec {}node nft list ruleset", lab.prefix));
    assert!(rules.contains("8080") && !rules.contains("oxhive_front"));

    // The new one again: one still fits, and the other lost its group meanwhile.
    lab.change(|i| i["groups"].as_array_mut().unwrap().retain(|g| g["name"] != "far"));
    lab.end();
    lab.serve();
    lab.share();
    wait("the service is back", || lab.who("vm3", &web).is_some());
    // Whoever has the machines says their cards again.
    lab.cards(Some(100));
    assert!(limited(&lab) && lab.who("vm3", &web).is_some());
    assert!(lab.who("vm3", direct).is_some() && lab.who("vm4", direct).is_none(), "the rules are not the same");
    let s = lab.state();
    assert_eq!((s["intent"]["rules"].as_array().unwrap().len(), s["intent"]["networks"][0]["fronts"][0]["name"].as_str()), (2, Some("web")));
    assert!(s["intent"]["broken"][0]["network"] == "out" && s["intent"]["broken"][0]["why"].as_str().unwrap().contains("a group that does not exist"), "{s}");
    assert_eq!(lab.who("outside", &format!("{FAR}:80")), None);
    lab.restart();
    lab.serve();
    lab.share();
    lab.plug();
    wait("and after the node starts again too", || lab.who("vm3", &web).is_some());
}
