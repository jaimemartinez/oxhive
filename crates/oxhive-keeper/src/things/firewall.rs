//! The firewall of the node. It closes ports of programs that a person chose, one by one, and nothing else:
//! what nobody chose stays as it was, so no page, move, network or service of Oxhive needs an exception here.
//!
//! A closing belongs to a program and not to a number. If another one takes the port, Oxhive or not, the closing
//! stops counting by itself in a few seconds ([`tend`]). The table is ours alone, and does not depend on who starts first.

use super::{MARK, Plan, Step1, fixed, ours, point, told, unknown};
use crate::host::Host;
use crate::proto::Point;
use std::collections::{BTreeMap, BTreeSet};

/// What was accepted.
pub const FILE: &str = "/var/lib/oxhive-keeper/firewall.nft";
/// What of it counts now, which is what the kernel is given.
const NOW: &str = "/var/lib/oxhive-keeper/firewall.now.nft";
const TABLE: &str = "oxhive_keeper";
const WHY: &str = "Whatever answers to the network can be attacked from it. What is only used in this node, or by nobody, should not answer.";

/// `tcp` and 111.
type Port = (String, u16);
/// Who has it. None if it is not a service of the system.
type Open = BTreeSet<(Option<String>, Port)>;

fn is_program(s: &str) -> bool {
    !s.is_empty() && s.len() <= 80 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"@._-".contains(&b))
}

/// `/system.slice/rpcbind.socket` is `rpcbind`. A service and the socket that starts it are the same program.
fn program(group: &str) -> Option<String> {
    let last = group.strip_prefix("/system.slice/")?.split('/').find(|p| !p.ends_with(".slice"))?;
    let name = last.strip_suffix(".service").or_else(|| last.strip_suffix(".socket"))?;
    // Those two are names of ours.
    (is_program(name) && !matches!(name, "open" | "other")).then(|| name.into())
}

/// SSH has its own thing. The rest is of Oxhive, or the node asking for its address.
fn never(program: &str, port: &Port) -> bool {
    program.starts_with("oxhive") || matches!(program, "ssh" | "sshd") || port.0 == "udp" && matches!(port.1, 68 | 546)
}

/// What answers to others, as `ss` tells it.
fn listeners(text: &str) -> Step1<Open> {
    let mut out = Open::new();
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = l.split_whitespace().collect();
        let bad = || format!("ss says something that is not understood: {}", crate::host::first_line(l));
        let (kind, local) = (*f.first().ok_or_else(bad)?, *f.get(4).ok_or_else(bad)?);
        if !matches!(kind, "tcp" | "udp") {
            return Err(bad());
        }
        let (at, port) = local.rsplit_once(':').ok_or_else(bad)?;
        let port: u16 = port.parse().map_err(|_| bad())?;
        // Only for this node.
        let (address, card) = at.split_once('%').map_or((at, ""), |(a, c)| (a, c.trim_end_matches(']')));
        let address = address.trim_matches(['[', ']']);
        if card == "lo" || address.starts_with("127.") || address.starts_with("::ffff:127.") || address == "::1" {
            continue;
        }
        let group = f.iter().find_map(|w| w.strip_prefix("cgroup:"));
        out.insert((group.and_then(program), (kind.into(), port)));
    }
    Ok(out)
}

fn seen(h: &Host) -> Step1<Open> {
    listeners(&h.ask("ss", &["-H", "-l", "-n", "-t", "-u", "-e"])?)
}

/// The ports from which the kernel gives any that is free: the same program has another one tomorrow.
fn any(h: &Host) -> std::ops::RangeInclusive<u16> {
    let t = h.text("/proc/sys/net/ipv4/ip_local_port_range");
    let mut n = t.split_whitespace().filter_map(|n| n.parse().ok());
    n.next().unwrap_or(32768)..=n.next().unwrap_or(60999)
}

/// With NFS 3, the other computer asks this node about its locks through them. NFS 4 has its own, by the port of the server, and needs none.
fn needed(h: &Host, program: &str) -> bool {
    (program == "rpcbind" || program.starts_with("rpc-") || program.starts_with("nfs-")) && h.text("/proc/mounts").lines().any(|l| l.split(' ').nth(2).is_some_and(|k| matches!(k, "nfs" | "nfsd")))
}

// ---- The table ----

type Closed = BTreeSet<(String, Port)>;

fn label(program: &str, port: &Port) -> String {
    format!("{program} {}/{}", port.0, port.1)
}

fn table(closed: &Closed) -> String {
    let mut t = format!("# {MARK}\nadd table inet {TABLE}\ndelete table inet {TABLE}\ntable inet {TABLE} {{\n\tchain input {{\n\t\ttype filter hook input priority filter + 10; policy accept;\n\t\tct state established,related accept\n\t\tiif \"lo\" accept\n");
    for (program, port) in closed {
        t += &format!("\t\t{} dport {} drop comment \"{}\"\n", port.0, port.1, label(program, port));
    }
    t + "\t}\n}\n"
}

fn labelled(l: &str) -> Option<(String, Port)> {
    let (program, port) = l.split_once(' ')?;
    let (kind, n) = port.split_once('/')?;
    (is_program(program) && matches!(kind, "tcp" | "udp")).then_some(())?;
    Some((program.into(), (kind.into(), n.parse().ok()?)))
}

/// Of our own file. Anything that we would not have written is an error.
fn accepted(text: Option<&str>) -> Step1<Closed> {
    let Some(text) = text else { return Ok(Closed::new()) };
    let closed: Closed = text.lines().filter_map(|l| labelled(l.trim().split_once(" comment \"")?.1.strip_suffix('"')?)).collect();
    if table(&closed) == text { Ok(closed) } else { Err(format!("{FILE} is not as Oxhive wrote it")) }
}

/// What the kernel has: ours, and the names of the tables of others that decide what comes in.
fn rules(json: &str) -> Step1<(Closed, BTreeSet<String>)> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("nft says something that is not understood: {e}"))?;
    let all = v["nftables"].as_array().ok_or("nft says something that is not understood")?;
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let (mut ours, mut others, mut chains) = (Closed::new(), BTreeSet::new(), BTreeSet::new());
    for c in all.iter().map(|o| &o["chain"]).filter(|c| c["type"] == "filter" && matches!(c["hook"].as_str(), Some("input" | "prerouting" | "ingress"))) {
        let name = text(&c["table"]);
        if name.starts_with("oxhive") {
            continue;
        }
        if c["policy"] == "drop" {
            others.insert(name.clone());
        }
        chains.insert((text(&c["family"]), name, text(&c["name"])));
    }
    for r in all.iter().map(|o| &o["rule"]).filter(|r| r.is_object()) {
        let of = (text(&r["family"]), text(&r["table"]), text(&r["chain"]));
        if of.1 == TABLE {
            ours.extend(r["comment"].as_str().and_then(labelled));
        } else if chains.contains(&of) {
            others.insert(of.1);
        }
    }
    Ok((ours, others))
}

/// Of what was accepted, what counts now: the port is still of that program or of nobody.
fn counts(h: &Host, accepted: &Closed, open: &Open) -> Closed {
    accepted.iter().filter(|(p, port)| !needed(h, p) && open.iter().all(|(who, at)| at != port || who.as_deref() == Some(p))).cloned().collect()
}

/// Gives the kernel what counts of the file, or takes the table away with it.
pub fn load(h: &Host) -> Step1<()> {
    let all = accepted(ours(h, FILE)?.as_deref())?;
    let now = if all.is_empty() { all } else { counts(h, &all, &seen(h)?) };
    give(h, &now)
}

fn give(h: &Host, now: &Closed) -> Step1<()> {
    let text = if now.is_empty() { format!("# {MARK}\nadd table inet {TABLE}\ndelete table inet {TABLE}\n") } else { table(now) };
    h.write(NOW, Some(&text))?;
    let at = h.at(NOW);
    h.ask("nft", &["-f", &at.to_string_lossy()]).map(drop)
}

/// Nobody is going to look at who has each port, so nothing stays closed. What was accepted is kept for the next time.
pub fn release(h: &Host) -> Step1<()> {
    if h.exists(FILE) { give(h, &Closed::new()) } else { Ok(()) }
}

/// From time to time: a program came or went, or somebody emptied the tables of the node.
/// True if something had to be put in its place.
pub fn tend(h: &Host) -> Step1<bool> {
    let Some(text) = ours(h, FILE)? else { return Ok(false) };
    let now = counts(h, &accepted(Some(&text))?, &seen(h)?);
    // There is no table if nft says that there is none.
    let has = h.run("nft", &["-j", "list", "table", "inet", TABLE])?;
    let has = if has.ok { rules(&has.text)?.0 } else { Closed::new() };
    if has == now {
        return Ok(false);
    }
    load(h).map(|()| true)
}

// ---- What is looked at ----

fn ports(l: &[Port]) -> String {
    l.iter().map(|(k, n)| format!("{} {n}", k.to_uppercase())).collect::<Vec<_>>().join(", ")
}

pub fn look(h: &Host) -> Vec<Point> {
    let all = |why: String| vec![unknown(point("firewall.open", "Programs open to the network", "None but Oxhive and SSH", WHY), why)];
    let open = match seen(h) {
        Ok(o) => o,
        Err(e) => return all(e),
    };
    let nft = h.find("nft").is_some();
    // Whatever other rules there are, they are not read one by one: then it is not known what they close.
    let state = if nft { h.ask("nft", &["-j", "-t", "list", "ruleset"]).and_then(|t| rules(&t)) } else { Ok(Default::default()) };
    let (closed, mut others) = match state {
        Ok(s) => s,
        Err(e) => return all(e),
    };
    others.extend(["/proc/net/ip_tables_names", "/proc/net/ip6_tables_names"].iter().flat_map(|f| h.text(f).lines().map(|l| format!("{l} (iptables)")).collect::<Vec<_>>()));
    let (free, mut by) = (any(h), BTreeMap::<Option<String>, (Vec<Port>, bool)>::new());
    for (who, port) in &open {
        if who.as_deref().is_some_and(|w| never(w, port)) || who.is_none() && never("", port) {
            continue;
        }
        let changes = free.contains(&port.1);
        // One that asked something and waits for the answer looks the same.
        if changes && port.0 == "udp" {
            continue;
        }
        let e = by.entry(who.clone()).or_default();
        if changes { e.1 = true } else { e.0.push(port.clone()) }
    }
    let mut out = vec![];
    for (who, (all, changes)) in by {
        let name = who.clone().unwrap_or_else(|| "other".into());
        let what = who.clone().unwrap_or_else(|| "What is not a service".into());
        let mut p = point(&format!("firewall.{name}"), &what, "Closed to the network", WHY);
        let left: Vec<Port> = all.iter().filter(|port| !closed.contains(&(name.clone(), (*port).clone()))).cloned().collect();
        if changes {
            p.notes.push("It also has a port that is another one each time, and that is not closed from here.".into());
        }
        if left.is_empty() && !all.is_empty() {
            p.notes.push(format!("{} answers only to this node. What was connected before stays connected.", ports(&all)));
            out.push(told(p, "Closed to the network", true));
            continue;
        }
        if !others.is_empty() {
            out.push(unknown(p, format!("it listens at {}, and the node has other rules ({}) that may close it. Decide it there", ports(&left), others.iter().cloned().collect::<Vec<_>>().join(", "))));
            continue;
        }
        let why_not = if who.is_none() {
            Some("only a service can be closed from here. It may be a program that somebody started by hand, or the kernel".into())
        } else if left.is_empty() {
            Some("its port is another one each time that it starts".into())
        } else if needed(h, &name) {
            Some("the folders of NFS 3 that this node has mounted, or those that it shares, need it".into())
        } else {
            (!nft).then(|| "nftables is not installed".into())
        };
        let is = if left.is_empty() { "Open to the network, at a port that changes".into() } else { format!("Open to the network: {}", ports(&left)) };
        out.push(fixed(told(p, is, false), why_not));
    }
    if out.is_empty() {
        out.push(told(point("firewall.open", "Programs open to the network", "None but Oxhive and SSH", WHY), "None but Oxhive and SSH", true));
    }
    out
}

pub fn plan(h: &Host, points: &[String]) -> Step1<Plan> {
    let before = ours(h, FILE)?;
    let (mut closed, open, free) = (accepted(before.as_deref())?, seen(h)?, any(h));
    let mut p = Plan { guarded: true, ..Plan::default() };
    for id in points {
        let name = id.trim_start_matches("firewall.");
        let of: Vec<Port> = open.iter().filter(|(who, port)| who.as_deref() == Some(name) && !never(name, port) && !free.contains(&port.1)).map(|o| o.1.clone()).collect();
        // A number has one closing: of who has it now.
        closed.retain(|(_, port)| !of.contains(port));
        closed.extend(of.into_iter().map(|port| (name.to_string(), port)));
        p.warnings.push(format!("Nobody reaches {name} from outside of the node any more, nor from its machines and containers. If you come in through it, do not."));
    }
    p.file(FILE, before, table(&closed));
    Ok(p)
}

/// The kernel says whether it would take it, without taking it.
pub fn test(h: &Host) -> Step1<()> {
    let at = h.at(FILE);
    h.ask("nft", &["-c", "-f", &at.to_string_lossy()]).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_answers_to_the_network() {
        let l = listeners("udp UNCONN 0 0 0.0.0.0:111 0.0.0.0:* ino:1 sk:1 cgroup:/system.slice/rpcbind.socket <->\n\
            tcp LISTEN 0 9 127.0.0.1:25 0.0.0.0:* ino:1 sk:1 cgroup:/system.slice/mail.service <->\n\
            tcp LISTEN 0 9 [::1]:25 [::]:* ino:1 sk:1 cgroup:/system.slice/mail.service v6only:1 <->\n\
            tcp LISTEN 0 9 127.0.0.54%lo:53 0.0.0.0:*\n\
            tcp LISTEN 0 9 *:80 *:* ino:1 sk:1 cgroup:/system.slice/system-web.slice/web@one.service v6only:0 <->\n\
            tcp LISTEN 0 9 192.0.2.1%eth0:81 0.0.0.0:* ino:1 sk:1 cgroup:/user.slice/user-1000.slice/session-1.scope <->\n\
            tcp LISTEN 0 9 [::]:2049 [::]:* ino:1 sk:1 <->\n").unwrap();
        let port = |k: &str, n| (k.to_string(), n);
        let want = [(Some("rpcbind".to_string()), port("udp", 111)), (Some("web@one".into()), port("tcp", 80)), (None, port("tcp", 81)), (None, port("tcp", 2049))];
        assert_eq!(l, want.into_iter().collect());
        assert!(listeners("tcp LISTEN 0\n").is_err() && listeners("sctp LISTEN 0 9 *:80 *:*\n").is_err());
        assert!(program("/system.slice/a\"; drop.service").is_none() && program("/system.slice/run-1.scope").is_none());
    }

    /// As the `ss` of Debian 13 wrote them: it says the user only if it is not root.
    #[test]
    fn a_program_of_root_is_seen_like_any_other() {
        let of = |l: &str| listeners(l).unwrap().into_iter().collect::<Vec<_>>();
        let root = "tcp LISTEN 0      5            0.0.0.0:8099 0.0.0.0:* ino:16460 sk:11 cgroup:/system.slice/trial-web.service <->                       \n";
        let other = "tcp LISTEN 0      4096         0.0.0.0:5355 0.0.0.0:* uid:990 ino:2530 sk:c cgroup:/system.slice/systemd-resolved.service <->          \n";
        let web = (Some("trial-web".to_string()), ("tcp".to_string(), 8099));
        assert_eq!(of(root), std::slice::from_ref(&web));
        assert_eq!(of(&format!("{other}{root}")), [(Some("systemd-resolved".into()), ("tcp".into(), 5355)), web]);
    }

    #[test]
    fn what_we_wrote_is_read_again_and_nothing_else() {
        let c: Closed = [("rpcbind".to_string(), ("tcp".to_string(), 111)), ("web@one".into(), ("tcp".into(), 80))].into();
        assert_eq!(accepted(Some(&table(&c))), Ok(c.clone()));
        assert!(accepted(Some(&table(&c).replace("policy accept", "policy drop"))).is_err());
        assert!(accepted(Some(&format!("{}add rule inet x y drop\n", table(&c)))).is_err());
    }

    #[test]
    fn rules_of_others_are_seen() {
        let chain = |table: &str, hook: &str, policy: &str| format!(r#"{{"chain":{{"family":"inet","table":"{table}","name":"in","type":"filter","hook":"{hook}","prio":0,"policy":"{policy}"}}}}"#);
        let rule = |table: &str| format!(r#"{{"rule":{{"family":"inet","table":"{table}","chain":"in","comment":"rpcbind tcp/111","expr":[]}}}}"#);
        let of = |l: &[String]| rules(&format!(r#"{{"nftables":[{{"metainfo":{{}}}},{}]}}"#, l.join(","))).unwrap();
        // An empty chain that lets all in decides nothing, nor does what only passes through.
        assert_eq!(of(&[chain("a", "input", "accept"), chain("b", "forward", "drop"), rule("b"), chain("oxhive_net", "input", "accept"), rule("oxhive_net")]), Default::default());
        assert_eq!(of(&[chain("a", "input", "accept"), rule("a"), chain("c", "input", "drop")]).1, ["a".to_string(), "c".into()].into());
        assert_eq!(of(&[chain(TABLE, "input", "accept"), rule(TABLE)]).0, [("rpcbind".to_string(), ("tcp".to_string(), 111))].into());
        assert!(rules("{}").is_err());
    }
}
