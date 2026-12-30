//! What is said to whoever only sees some machines does not name the folders of the node. The administrator
//! needs them, so the errors are made with them and they are only taken out where an answer is given.

use super::*;

const INSTEAD: &str = "a folder of the node";

/// Without these folders, nor what comes after them.
fn without(text: &str, folders: &[String]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'text: while let Some(c) = rest.chars().next() {
        // In the middle of another path, or of a word, it is not that folder.
        if !out.ends_with(|c: char| c.is_alphanumeric() || "/\\-_.".contains(c)) {
            for f in folders {
                let Some(after) = rest.strip_prefix(f.as_str()) else { continue };
                if after.starts_with(|c: char| c.is_alphanumeric() || "-_".contains(c)) {
                    continue;
                }
                let inside = after.starts_with(['/', '\\']);
                let end = if inside { after.find(|c: char| c.is_whitespace() || "\"'`,;:()<>\u{201c}\u{201d}".contains(c)).unwrap_or(after.len()) } else { 0 };
                // The full stop is of the sentence.
                let end = after[..end].trim_end_matches('.').len();
                out += INSTEAD;
                rest = &after[end..];
                continue 'text;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Every text in it.
fn in_all(v: &mut Value, f: &impl Fn(&str) -> String) {
    match v {
        Value::String(s) => *s = f(s),
        Value::Array(all) => all.iter_mut().for_each(|v| in_all(v, f)),
        Value::Object(all) => all.values_mut().for_each(|v| in_all(v, f)),
        _ => {}
    }
}

impl Manager {
    /// Those that this node knows. The longest ones first: one may be inside another.
    fn own_folders(&self) -> Vec<String> {
        let mut all = vec![self.data.clone()];
        all.extend(self.storage.roots());
        let second = self.second.read().unwrap().clone();
        for v in [Some(self.first.clone()), second].into_iter().flatten() {
            all.extend(v.folders());
        }
        // Not `/`, nor a relative one, which may be any word.
        let mut all: Vec<String> = all.iter().filter(|p| p.is_absolute() && p.parent().is_some()).map(|p| p.display().to_string().trim_end_matches(['/', '\\']).to_string()).collect();
        all.sort_by_key(|p| std::cmp::Reverse(p.len()));
        all.dedup();
        all
    }

    pub fn without_folders(&self, text: &str) -> String {
        without(text, &self.own_folders())
    }

    /// The same in these fields. The others may be what somebody wrote, which has to come back as it is.
    pub fn hide_folders(&self, v: &mut Value, fields: &[&str]) {
        let folders = self.own_folders();
        for f in fields {
            if let Some(v) = v.get_mut(*f) {
                in_all(v, &|s| without(s, &folders));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_go_and_the_rest_stays() {
        let folders = ["/mnt/big one/oxhive".to_string(), "/srv/data".to_string()];
        for (text, said) in [
            ("cannot use /srv/data/backups/chunks/ab: Permission denied", "cannot use a folder of the node: Permission denied"),
            ("cannot use /srv/data.", "cannot use a folder of the node."),
            ("is \"/mnt/big one/oxhive/vms/101/disk-0.qcow2\" there? See /srv/data/x.", "is \"a folder of the node\" there? See a folder of the node."),
            ("file=/srv/data/a,b", "file=a folder of the node,b"),
            ("/srv/database /mnt/srv/data /srv/data-2 ñ", "/srv/database /mnt/srv/data /srv/data-2 ñ"),
            ("the disk is full", "the disk is full"),
        ] {
            assert_eq!(without(text, &folders), said);
        }
        assert_eq!(without("/srv/data", &[]), "/srv/data");
        let mut v = json!({ "why": ["/srv/data/a", 3, { "x": "in /srv/data" }] });
        in_all(&mut v, &|s| without(s, &folders));
        assert_eq!(v, json!({ "why": ["a folder of the node", 3, { "x": "in a folder of the node" }] }));
    }
}
