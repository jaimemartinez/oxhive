//! Follows the chain from the first record that is kept to the last one.

use super::*;

const MAX_PROBLEMS: usize = 50;

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub records: u64,
    pub files: usize,
    pub first: Option<u64>,
    /// When the first one was written.
    pub since: Option<u64>,
    pub head: Option<Head>,
    /// Lines that a crash left unfinished, each one accounted for by the record after it.
    pub torn: u64,
    /// The last line is being written or, with the server stopped, was cut by a crash.
    pub unfinished: bool,
    /// Whether the start is missing because it was its turn to go.
    pub pruned: bool,
    pub problems: Vec<String>,
}

impl Report {
    fn problem(&mut self, text: String) {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push(text);
        }
    }

    pub fn sound(&self) -> bool {
        self.problems.is_empty()
    }
}

/// `known` are last records seen before: the log must still have them, with the same hash or,
/// if only its start was kept, one that starts like it.
pub fn verify(dir: &Path, known: &[Head]) -> anyhow::Result<Report> {
    // Read before the files, which can only have grown since then.
    let mut known = known.to_vec();
    known.extend(Head::read(dir));
    known.retain(|h| h.seq > 0);
    for _ in 0..3 {
        if let Some(report) = follow(dir, &known)? {
            return Ok(report);
        }
    }
    bail!("its files change too fast to be read")
}

/// `None` if a file went away in the meantime.
fn follow(dir: &Path, known: &[Head]) -> anyhow::Result<Option<Report>> {
    let list = files(dir)?;
    let mut report = Report { files: list.len(), ..Default::default() };
    let mut head: Option<Head> = None;
    let (mut pruned, mut seen) = (0, vec![false; known.len()]);
    for (n, (_, path)) in list.iter().enumerate() {
        let bytes = match std::fs::read(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            b => b.with_context(|| format!("cannot read {}", path.display()))?,
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        // What could not be read, until the record that accounts for it.
        let mut junk: Vec<u8> = vec![];
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            let whole = line.strip_suffix(b"\n");
            let Some((hash, json, r)) = whole.and_then(|l| Some((split(l)?, parse(l)?.1))).map(|((h, j), r)| (h, j, r)) else {
                junk.extend_from_slice(line);
                continue;
            };
            if !junk.is_empty() && r.kind != Kind::Start {
                let size = r.fields.get("bytes").and_then(Value::as_u64).unwrap_or(0) as usize;
                let told = r.kind == Kind::Repair
                    && junk.split_at_checked(size).is_some_and(|(j, rest)| matches!(rest, b"" | b"\n") && r.fields.get("sha256").is_some_and(|h| *h == hex(&Sha256::digest(j))));
                if told {
                    report.torn += 1;
                } else {
                    report.problem(format!("{name}: {} bytes before record {} cannot be read", junk.len(), r.seq));
                }
                junk.clear();
            }
            let before = match (&head, &r.prev) {
                (Some(h), _) => h.clone(),
                (None, Some(prev)) => Head { seq: r.seq.saturating_sub(1), hash: prev.clone() },
                (None, None) => Head { seq: r.seq.saturating_sub(1), hash: String::new() },
            };
            if r.seq > before.seq + 1 {
                report.problem(format!("{name}: records {} to {} are missing", before.seq + 1, r.seq - 1));
            } else if r.seq != before.seq + 1 {
                report.problem(format!("{name}: record {} is not in its place", r.seq));
            }
            if link(&before.hash, json) != hash && r.seq == before.seq + 1 {
                report.problem(format!("{name}: record {}, or the one before it, was changed", r.seq));
            }
            for (k, seen) in known.iter().zip(&mut seen).filter(|(k, _)| k.seq == r.seq) {
                *seen = true;
                if !hash.starts_with(&k.hash) {
                    report.problem(format!("{name}: record {} is not the one there was", r.seq));
                }
            }
            if r.action == "audit.prune" {
                pruned = r.fields.get("until").and_then(Value::as_u64).unwrap_or(0);
            }
            if report.first.is_none() {
                (report.first, report.since) = (Some(r.seq), Some(r.at));
            }
            report.records += 1;
            head = Some(Head { seq: r.seq, hash: hash.into() });
        }
        if !junk.is_empty() {
            if n + 1 == list.len() {
                report.unfinished = true;
            } else {
                report.problem(format!("{name}: its last {} bytes cannot be read", junk.len()));
            }
        }
    }
    let first = report.first.unwrap_or(1);
    if first > 1 {
        report.pruned = pruned == first - 1;
        if !report.pruned {
            report.problem(format!("records 1 to {} are missing, and not because it was their turn to go", first - 1));
        }
    }
    let last = head.as_ref().map_or(0, |h| h.seq);
    for (k, _) in known.iter().zip(seen).filter(|(_, seen)| !seen) {
        if k.seq > last {
            report.problem(format!("the end is missing: record {} was the last one, and now it is {last}", k.seq));
        } else if k.seq < first {
            report.problem(format!("record {} is no longer kept, so it cannot be compared", k.seq));
        }
    }
    report.head = head;
    Ok(Some(report))
}
