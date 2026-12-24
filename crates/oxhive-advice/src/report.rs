//! To take away: tables for a spreadsheet, and the few lines of the week. The page that prints well
//! is the one of the interface.

use crate::cost::{Costs, Parts};
use crate::history::Digest;
use crate::judge::{Facts, Verdict};
use crate::{DAY, date};

/// A name that a spreadsheet would take for a formula is left as text.
fn cell(v: &str) -> String {
    let v = if v.starts_with(['=', '+', '-', '@', '\t', '\r']) && v.parse::<f64>().is_err() { format!("'{v}") } else { v.into() };
    if v.contains(['"', ',', '\n', '\r']) { format!("\"{}\"", v.replace('"', "\"\"")) } else { v }
}

fn row(out: &mut String, cells: &[String]) {
    out.push_str(&cells.iter().map(|c| cell(c)).collect::<Vec<_>>().join(","));
    out.push_str("\r\n");
}

const MACHINES: [&str; 18] = ["id", "name", "group", "state", "cores", "memory_mib", "days_measured", "part_of_month_on", "cpu_average_percent_30_days", "cpu_busiest_10_min_percent_at_most", "memory_highest_bytes", "disk_bytes", "sent_bytes_per_second_30_days",
    "cost_hardware_month", "cost_energy_month", "cost_space_month", "cost_month", "currency"];

/// What is not known is empty, never zero.
pub fn machines(f: &Facts, costs: Option<&Costs>, now: u64) -> String {
    let mut out = String::new();
    row(&mut out, &MACHINES.map(String::from));
    for m in &f.machines {
        let d = m.digest.as_ref().filter(|d| !d.days.is_empty());
        let n = |v: Option<f64>, digits: usize| v.map_or(String::new(), |v| format!("{v:.digits$}"));
        let of = |g: &dyn Fn(&Digest) -> Option<f64>| d.and_then(g);
        let c = costs.and_then(|c| c.machines.iter().find(|x| x.id == m.id));
        let part = |g: fn(&Parts) -> f64| n(c.map(|c| g(&c.month)), 2);
        row(&mut out, &[
            m.id.to_string(), m.name.clone(), c.and_then(|c| c.group.clone()).unwrap_or_default(), if m.template { "template".into() } else { m.status.clone() }, m.cores.to_string(), m.memory_mib.to_string(),
            n(of(&|d| Some(d.days.len() as f64)), 0), n(of(&|d| Some(d.on.into())), 2), n(of(&|d| d.recent(30, now, |d| d.cpu)), 1),
            n(of(&|d| d.cpu_days().map(|d| f64::from(d.cpu_need)).reduce(f64::max)), 1), n(of(&|d| d.days.iter().map(|d| f64::from(d.memory_high)).reduce(f64::max)), 0), n(of(&Digest::space), 0),
            n(of(&|d| d.days.iter().rev().take(30).any(|d| d.sent.is_some()).then(|| d.recent(30, now, |d| d.sent.unwrap_or(0.0))).flatten()), 0),
            part(|p| p.hardware), part(|p| p.energy), part(|p| p.space), part(|p| p.total), costs.map_or(String::new(), |c| c.currency.clone()),
        ]);
    }
    out
}

pub fn advice(v: &Verdict) -> String {
    let mut out = String::new();
    row(&mut out, &["advice", "why", "since", "what_it_wins", "risk", "figures"].map(String::from));
    for a in &v.advice {
        let figures = a.figures.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("; ");
        row(&mut out, &[a.title.clone(), a.why.clone(), date((a.since / DAY) as u32), a.wins.clone().unwrap_or_default(), a.risk.clone().unwrap_or_default(), figures]);
    }
    out
}

/// The text of the weekly message. Short: the rest is in the page.
pub fn summary(f: &Facts, v: &Verdict) -> (String, String) {
    let needs = v.advice.iter().filter(|a| a.needs).count();
    let title = match (needs, v.advice.len()) {
        (0, 0) => format!("Week of {}: nothing to do", f.node),
        (0, n) => format!("Week of {}: nothing urgent, {}", f.node, if n == 1 { "1 suggestion".into() } else { format!("{n} suggestions") }),
        (n, _) => format!("Week of {}: {} somebody", f.node, if n == 1 { "1 thing needs".into() } else { format!("{n} things need") }),
    };
    let mut text: Vec<String> = v.advice.iter().take(5).map(|a| format!("- {}. {}.{}", a.title, a.why.trim_end_matches('.'), a.wins.as_ref().map_or(String::new(), |w| format!(" It wins {w}.")))).collect();
    if v.advice.len() > 5 {
        text.push(format!("And {} more, in Capacity.", v.advice.len() - 5));
    }
    if v.advice.is_empty() {
        text.push("Nothing runs out in the time that can be seen, and nothing worth it is being wasted.".into());
    }
    if !v.unknown.is_empty() {
        text.push(format!("Not known yet: {}.", crate::plural(v.unknown.len(), "question")));
    }
    (title, text.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge::Machine;

    #[test]
    fn nothing_escapes_from_its_cell() {
        assert_eq!([cell("a"), cell("a,b"), cell("=1+1"), cell("-5"), cell("x\"y")], ["a", "\"a,b\"", "'=1+1", "-5", "\"x\"\"y\""]);
        let f = Facts { node: "<b>&".into(), machines: vec![Machine { id: 100, name: "web".into(), status: "stopped".into(), ..Default::default() }], ..Default::default() };
        let text = machines(&f, None, 0);
        assert_eq!(text.lines().map(|l| l.split(',').count()).collect::<Vec<_>>(), [18, 18]);
        assert!(text.lines().nth(1).unwrap().starts_with("100,web,,stopped,0,0,,,"), "{text}");
        assert_eq!(summary(&f, &Verdict::default()).0, "Week of <b>&: nothing to do");
    }
}
