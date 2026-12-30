// Own
//! What opens a disk again: the name that a person would write, if that is enough, or `json:{...}`.

use crate::file::Driver;
use crate::options::flat::json_name;
use crate::options::{Object, Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct Again {
    pub name: String,
    pub options: Object,
    /// It is a format and not a file, so the name of its file would open something else.
    format: bool,
}

impl Again {
    /// Of a file, whose name says it all.
    pub fn of_name(name: &str, protocol: &str) -> Self {
        let options = match name.strip_prefix("json:").map(|text| json::parse(text.as_bytes())) {
            Some(Ok(Value::Object(o))) => o,
            _ if name.starts_with("null-") => Object::new().with("driver", protocol),
            _ => Object::new().with("driver", if protocol == "file" { Driver::of(name).text() } else { protocol }).with("filename", name),
        };
        Self { name: name.to_string(), options, format: false }
    }

    /// Of a format above `file`, with the options that change what is seen.
    pub fn of_format(driver: &str, own: Object, file: &Self) -> Self {
        let plain = own.is_empty() && !file.format && file.is_plain();
        let options = own.with("driver", driver).with("file", file.options.clone());
        let name = if plain { file.name.clone() } else { json_name(&options) };
        Self { name, options, format: true }
    }

    /// Of `blkdebug` above `image`.
    pub fn of_faults(own: Object, image: &Self) -> Self {
        let config = own.get("config").and_then(Value::text).unwrap_or_default().to_string();
        let plain = image.is_plain() && own.iter().all(|(k, _)| k == "config") && !config.contains(':');
        let options = own.with("driver", "blkdebug").with("image", image.options.clone());
        let name = if plain { format!("blkdebug:{config}:{}", image.name) } else { json_name(&options) };
        Self { name, options, format: false }
    }

    /// Of one that changes nothing of what is seen in `file`.
    pub fn of_filter(driver: &str, own: Object, file: &Self) -> Self {
        let options = own.with("driver", driver).with("file", file.options.clone());
        Self { name: json_name(&options), options, format: false }
    }

    /// Of `quorum` above all of `children`. It has no name but this.
    pub fn of_quorum(own: Object, children: impl Iterator<Item = Self>) -> Self {
        let options = own.with("driver", "quorum").with("children", Value::List(children.map(|c| Value::Object(c.options)).collect()));
        Self { name: json_name(&options), options, format: true }
    }

    /// Of `blkverify` above both.
    pub fn of_verify(raw: &Self, test: &Self) -> Self {
        let options = Object::new().with("driver", "blkverify").with("raw", raw.options.clone()).with("test", test.options.clone());
        let name = format!("blkverify:{}:{}", raw.name, test.name);
        // A colon in the first would be taken for the end of it.
        let plain = raw.is_plain() && test.is_plain() && !raw.name.contains(':') && name.len() < 1024;
        Self { name: if plain { name } else { json_name(&options) }, options, format: false }
    }

    fn is_plain(&self) -> bool {
        !self.name.starts_with("json:")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_name_only_where_it_opens_the_same() {
        let file = Again::of_name("d", "file");
        let image = Again::of_format("qcow2", Object::new(), &file);
        assert_eq!(image.name, "d");
        assert_eq!(Again::of_format("raw", Object::new(), &image).name, r#"json:{"driver": "raw", "file": {"driver": "qcow2", "file": {"driver": "file", "filename": "d"}}}"#);
        assert_eq!(Again::of_faults(Object::new(), &image).name, "blkdebug::d");
        assert_eq!(Again::of_format("qcow2", Object::new(), &Again::of_faults(Object::new().with("config", "c"), &file)).name, "blkdebug:c:d");
        assert_eq!(Again::of_faults(Object::new().with("align", 512u64), &file).name, r#"json:{"image": {"driver": "file", "filename": "d"}, "driver": "blkdebug", "align": 512}"#);
        assert!(Again::of_format("raw", Object::new().with("size", "1M"), &file).name.starts_with("json:{"));
    }
}
