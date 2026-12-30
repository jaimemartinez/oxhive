// Own
//! `--object`: what can be made with it, and with which options. What each one then does is of whoever makes it.

use super::{Fields, Object, bad_identifier, is_identifier, keyval};
use crate::limits::Config;
use crate::{Error, Result};
use std::fmt;

/// One that was asked for, with its options checked.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub id: String,
    pub kind: Kind,
}

/// A text that does not show in a record.
#[derive(Clone, PartialEq, Eq)]
pub struct Hidden(pub String);

impl Drop for Hidden {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

impl fmt::Debug for Hidden {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("***")
    }
}

/// How what is in a secret is written, and with which other secret it is encrypted.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Coded {
    pub base64: bool,
    pub keyid: Option<String>,
    pub iv: Option<String>,
}

/// `tls-creds-...`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tls {
    X509,
    Psk,
    Anon,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub matches: String,
    pub allow: bool,
    /// With `*` and `?`, and not the same text.
    pub glob: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// One of the two is there, and only one.
    Secret { data: Option<Hidden>, file: Option<String>, coded: Coded },
    SecretKeyring { serial: i32, coded: Coded },
    /// Its limits are valid.
    ThrottleGroup(Config),
    Tls { kind: Tls, server: bool, dir: Option<String>, verify_peer: bool, priority: Option<String>, sanity_check: bool, passwordid: Option<String>, username: Option<String> },
    AuthzSimple { identity: String },
    /// `allow`: those that no rule speaks of.
    AuthzList { allow: bool, rules: Vec<Rule> },
    AuthzFile { file: String, refresh: bool },
    MainLoop { batch: i64, least: i64, most: i64 },
}

#[derive(Debug)]
pub enum Asked {
    /// To be made now, before the next word of the line is read.
    Make(Box<Wanted>),
    /// To be printed, and the program ends with 0.
    Help(String),
}

/// Each type with its options and their types, in the order in which they are listed. Those of a machine are not here.
const KINDS: &[(&str, &[(&str, &str)])] = &[
    ("authz-list", &[("policy", "QAuthZListPolicy"), ("rules", "QAuthZListRule")]),
    ("authz-list-file", &[("filename", "string"), ("refresh", "bool")]),
    ("authz-simple", &[("identity", "string")]),
    ("main-loop", &[("aio-max-batch", "int"), ("thread-pool-max", "int"), ("thread-pool-min", "int")]),
    ("secret", &[("data", "string"), ("file", "string"), ("format", "QCryptoSecretFormat"), ("iv", "string"), ("keyid", "string")]),
    ("secret_keyring", &[("format", "QCryptoSecretFormat"), ("iv", "string"), ("keyid", "string"), ("serial", "int32_t")]),
    // And those of its limits, with an `x-` in front.
    ("throttle-group", &[("limits", "ThrottleLimits")]),
    ("tls-creds-anon", &[("dir", "string"), ("endpoint", "QCryptoTLSCredsEndpoint"), ("priority", "string"), ("verify-peer", "bool")]),
    ("tls-creds-psk", &[("dir", "string"), ("endpoint", "QCryptoTLSCredsEndpoint"), ("priority", "string"), ("username", "string"), ("verify-peer", "bool")]),
    (
        "tls-creds-x509",
        &[("dir", "string"), ("endpoint", "QCryptoTLSCredsEndpoint"), ("passwordid", "string"), ("priority", "string"), ("sanity-check", "bool"), ("verify-peer", "bool")],
    ),
];
/// Known, and not for the tools.
const OTHERS: [&str; 4] = ["authz-pam", "iothread", "pr-manager-helper", "thread-context"];

fn help(kind: Option<&str>) -> String {
    let Some((name, options)) = kind.and_then(|k| KINDS.iter().find(|(n, _)| *n == k)) else {
        return KINDS.iter().fold("List of user creatable objects:\n".to_string(), |all, (n, _)| all + "  " + n + "\n");
    };
    let mut lines: Vec<String> = options.iter().map(|(n, t)| format!("  {n}=<{t}>\n")).collect();
    if *name == "throttle-group" {
        lines.extend(Config::names().map(|n| format!("  x-{n}=<int>\n")));
        lines.sort();
    }
    format!("{name} options:\n{}", lines.concat())
}

/// What comes after `--object`.
pub fn read(text: &str) -> Result<Asked> {
    let read = keyval::parse_or_json(text, Some("qom-type"))?;
    if read.help {
        return Ok(Asked::Help(help(read.tree.get("qom-type").and_then(|v| v.text()))));
    }
    wanted(&read).map(|w| Asked::Make(Box::new(w)))
}

fn owned(text: Option<&str>) -> Option<String> {
    text.map(str::to_string)
}

fn coded(f: &mut Fields) -> Result<Coded> {
    Ok(Coded { base64: f.may_choice("format", &["raw", "base64"])? == Some(1), keyid: owned(f.may_text("keyid")?), iv: owned(f.may_text("iv")?) })
}

type Values = Vec<(String, i64)>;

/// Those of `limits`, and those with an `x-` in front.
fn values(f: &mut Fields) -> Result<(Values, Values)> {
    let mut limits = Vec::new();
    if let Some(mut inside) = f.may_group("limits")? {
        limits = Config::values(&mut inside, "")?;
        inside.end()?;
    }
    Ok((limits, Config::values(f, "x-")?))
}

/// First `limits`, which has to be right by itself, and then the others over them.
fn group((limits, others): &(Values, Values)) -> Result<Config> {
    let mut config = Config::default();
    config.apply(limits)?;
    config.check()?;
    if others.iter().any(|(name, n)| *n < 0 && !name.ends_with("length")) {
        return Err(Error::invalid("Property values cannot be negative"));
    }
    config.apply(others).map_err(|e| e.before("x-"))?;
    config.check()?;
    Ok(config)
}

/// The same, from a command.
pub fn wanted(read: &keyval::Read) -> Result<Wanted> {
    let mut f = Fields::of(read);
    let kind = f.text("qom-type")?;
    if !KINDS.iter().any(|(n, _)| *n == kind) && !OTHERS.contains(&kind) {
        return Err(Error::invalid(format!("Parameter 'qom-type' does not accept value '{kind}'")));
    }
    let id = f.text("id")?.to_string();
    let mut limits = Default::default();
    let mut kind = match kind {
        "secret" => {
            let coded = coded(&mut f)?;
            Kind::Secret { data: owned(f.may_text("data")?).map(Hidden), file: owned(f.may_text("file")?), coded }
        }
        "secret_keyring" => {
            let coded = coded(&mut f)?;
            let serial = f.may_within("serial", "int32_t", i32::MIN.into(), i32::MAX.into())?;
            Kind::SecretKeyring { serial: serial.ok_or_else(|| Error::invalid("Parameter 'serial' is missing"))? as i32, coded }
        }
        "throttle-group" => {
            limits = values(&mut f)?;
            Kind::ThrottleGroup(Config::default())
        }
        "authz-simple" => Kind::AuthzSimple { identity: f.text("identity")?.to_string() },
        "authz-list" => {
            const POLICY: [&str; 2] = ["deny", "allow"];
            let allow = f.may_choice("policy", &POLICY)? == Some(1);
            let mut rules = Vec::new();
            for rule in f.may_list("rules")?.unwrap_or_default() {
                let mut r = rule.fields()?;
                rules.push(Rule { matches: r.text("match")?.to_string(), allow: r.choice("policy", &POLICY)? == 1, glob: r.may_choice("format", &["exact", "glob"])? == Some(1) });
                r.end()?;
            }
            Kind::AuthzList { allow, rules }
        }
        "authz-list-file" => Kind::AuthzFile { file: f.text("filename")?.to_string(), refresh: f.may_switch("refresh")?.unwrap_or(false) },
        "main-loop" => Kind::MainLoop {
            batch: f.may_int("aio-max-batch")?.unwrap_or(0),
            least: f.may_int("thread-pool-min")?.unwrap_or(0),
            most: f.may_int("thread-pool-max")?.unwrap_or(64),
        },
        "tls-creds-x509" | "tls-creds-psk" | "tls-creds-anon" => {
            let kind = match kind {
                "tls-creds-x509" => Tls::X509,
                "tls-creds-psk" => Tls::Psk,
                _ => Tls::Anon,
            };
            Kind::Tls {
                kind,
                verify_peer: f.may_switch("verify-peer")?.unwrap_or(true),
                server: f.may_choice("endpoint", &["client", "server"])? == Some(1),
                dir: owned(f.may_text("dir")?),
                priority: owned(f.may_text("priority")?),
                sanity_check: if kind == Tls::X509 { f.may_switch("sanity-check")?.unwrap_or(true) } else { true },
                passwordid: if kind == Tls::X509 { owned(f.may_text("passwordid")?) } else { None },
                username: if kind == Tls::Psk { owned(f.may_text("username")?) } else { None },
            }
        }
        other => return Err(Error::invalid(format!("invalid object type: {other}"))),
    };
    f.end()?;
    // What follows is looked at when all of the options have been read.
    if !is_identifier(&id) {
        return Err(bad_identifier("id"));
    }
    match &mut kind {
        Kind::ThrottleGroup(config) => *config = group(&limits)?,
        Kind::Secret { data: None, file: None, .. } => return Err(Error::invalid("Either 'file' or 'data' must be provided")),
        Kind::Secret { data: Some(_), file: Some(_), .. } => return Err(Error::invalid("'file' and 'data' are mutually exclusive")),
        Kind::MainLoop { batch, least, most } if (*batch).min(*least).min(*most) < 0 => {
            let name = if *batch < 0 { "aio-max-batch" } else if *least < 0 { "thread-pool-min" } else { "thread-pool-max" };
            return Err(Error::invalid(format!("{name} value must be in range [0, {}]", i64::MAX)));
        }
        Kind::MainLoop { least, most, .. } if *most < 1 || *least > *most => return Err(Error::invalid("bad thread-pool-min/thread-pool-max values")),
        _ => {}
    }
    Ok(Wanted { id, kind })
}

/// `attempt to add duplicate property 'X' to object (type 'container')`.
pub fn duplicate(id: &str) -> Error {
    Error::invalid(format!("attempt to add duplicate property '{id}' to object (type 'container')"))
}
pub fn not_found(id: &str) -> Error {
    Error::invalid(format!("object '{id}' not found"))
}
pub fn in_use(id: &str) -> Error {
    Error::invalid(format!("object '{id}' is in use, can not be deleted"))
}

/// The limits of a group as `qom-get` gives them.
pub fn limits(config: &Config) -> Object {
    config.object()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> String {
        match read(text) {
            Ok(Asked::Make(w)) => format!("{:?}", w.kind),
            Ok(Asked::Help(t)) => t,
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn as_the_original() {
        for (text, answer) in [
            ("", "Parameter 'qom-type' is missing"),
            ("foo", "Parameter 'qom-type' does not accept value 'foo'"),
            ("secret", "Parameter 'id' is missing"),
            ("secret,id=1a,data=x", "Parameter 'id' expects an identifier"),
            ("secret,id=a", "Either 'file' or 'data' must be provided"),
            ("secret,id=a,data=x,file=y", "'file' and 'data' are mutually exclusive"),
            ("throttle-group,id=g,limits.bps-total=x,limits.iops-write=x", "Parameter 'limits.iops-write' expects integer"),
            ("secret,id=a,data=x,foo.bar=1", "Parameter 'foo' is unexpected"),
            ("secret,id=a,data.0=x", "Parameters 'data.*' are unexpected"),
            ("secret,id=a,format=y", "Parameter 'format' does not accept value 'y'"),
            ("secret,id=a,data=x,format=base64", "Secret { data: Some(***), file: None, coded: Coded { base64: true, keyid: None, iv: None } }"),
            ("throttle-group,id=g,limits.iops-total=1k", "Parameter 'limits.iops-total' expects integer"),
            ("throttle-group,id=g,limits=1", "Invalid parameter type for 'limits', expected: object"),
            ("throttle-group,id=g,limits.0=1", "Invalid parameter type for 'limits', expected: object"),
            ("throttle-group,id=g,limits.iops-total.x=1", "Parameters 'limits.iops-total.*' are unexpected"),
            ("throttle-group,id=g,limits.foo=1", "Parameter 'limits.foo' is unexpected"),
            ("throttle-group,id=g,x-iops-total=-1", "Property values cannot be negative"),
            ("throttle-group,id=g,x-iops-total-max-length=4294967296", "x-iops-total-max-length value must be in the range [0, 4294967295]"),
            ("throttle-group,id=g,limits.bps-total-max=1", "bps_max/iops_max require corresponding bps/iops values"),
            ("throttle-group,id=g,x-iops-total=-1,foo=1", "Parameter 'foo' is unexpected"),
            ("throttle-group,id=g,x-iops-write-max=1,limits.iops-total-max=1", "bps_max/iops_max require corresponding bps/iops values"),
            ("throttle-group,id=g,x-iops-total=5,limits.iops-total=1,limits.iops-total-max=9", "ThrottleGroup(Config { limits: [Limit { rate: 0, max: 0, length: 1 }, Limit { rate: 0, max: 0, length: 1 }, Limit { rate: 0, max: 0, length: 1 }, Limit { rate: 5, max: 9, length: 1 }, Limit { rate: 0, max: 0, length: 1 }, Limit { rate: 0, max: 0, length: 1 }], size: 0 })"),
            ("iothread,id=i", "invalid object type: iothread"),
            ("authz-list,id=l,rules.0.match=a", "Parameter 'rules.0.policy' is missing"),
            ("authz-list,id=l,rules.0.match=a,rules.0.policy=x", "Parameter 'policy' does not accept value 'x'"),
            ("authz-list,id=l,rules=a", "Invalid parameter type for 'rules', expected: array"),
            ("authz-list,id=l,rules.0.match=a,rules.0.policy=allow", "AuthzList { allow: false, rules: [Rule { matches: \"a\", allow: true, glob: false }] }"),
            ("secret_keyring,id=k,serial=4294967296", "Parameter 'serial' expects int32_t"),
            ("main-loop,id=m,thread-pool-min=-1", "thread-pool-min value must be in range [0, 9223372036854775807]"),
            ("tls-creds-anon,id=t,endpoint=x,verify-peer=x", "Parameter 'verify-peer' expects 'on' or 'off'"),
            ("main-loop,id=m,thread-pool-max=0", "bad thread-pool-min/thread-pool-max values"),
            ("{\"qom-type\":\"authz-list\",\"id\":\"l\",\"rules\":[{\"match\":\"a\",\"policy\":\"allow\"},{\"match\":1}]}", "Invalid parameter type for 'rules[1].match', expected: string"),
            ("{\"qom-type\":\"secret\",\"id\":\"a\",\"data\":1}", "Invalid parameter type for 'data', expected: string"),
            ("{\"qom-type\":\"tls-creds-x509\",\"id\":\"t\",\"verify-peer\":\"on\"}", "Invalid parameter type for 'verify-peer', expected: boolean"),
            ("secret,help", "secret options:\n  data=<string>\n  file=<string>\n  format=<QCryptoSecretFormat>\n  iv=<string>\n  keyid=<string>\n"),
        ] {
            assert_eq!(said(text), answer, "{text}");
        }
        assert!(said("foo,help").starts_with("List of user creatable objects:\n  authz-list\n"));
        assert!(said("throttle-group,help").contains("  limits=<ThrottleLimits>\n  x-bps-read-max-length=<int>\n  x-bps-read-max=<int>\n  x-bps-read=<int>\n"));
    }
}
