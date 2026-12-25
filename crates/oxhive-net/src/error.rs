use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::Value;
use serde_path_to_error::Segment;

/// Messages reach the user as they are: they say what to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// The declaration or the request is not valid.
    Invalid(Vec<String>),
    /// Valid, but it clashes with the state of the node.
    Conflict(String),
    /// This system cannot apply networks.
    Unsupported(String),
    Internal(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn invalid(m: impl Into<String>) -> Self {
        Self::Invalid(vec![m.into()])
    }
    pub fn conflict(m: impl Into<String>) -> Self {
        Self::Conflict(m.into())
    }
    pub fn internal(m: impl Into<String>) -> Self {
        Self::Internal(m.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(v) => f.write_str(&v.join("\n")),
            Self::Conflict(m) | Self::Unsupported(m) | Self::Internal(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Internal(e.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::invalid(format!("Invalid JSON: {e}"))
    }
}

/// What people write is checked while it is read. They get the sentence that says what is wrong and in
/// which rule or network, and nothing of how it travelled.
pub fn read<T: serde::de::DeserializeOwned>(s: &str) -> Result<T> {
    let v: Value = serde_json::from_str(s)?;
    serde_path_to_error::deserialize(&v).map_err(|e| {
        let why = e.inner().to_string();
        // Of whoever wrote the program that asks, and not of a person.
        let odd = ["missing field", "unknown field", "duplicate field", "unknown variant", "invalid type", "invalid value", "invalid length"];
        Error::invalid(match named(&v, e.path()) {
            _ if odd.iter().any(|o| why.starts_with(o)) => format!("Invalid JSON: {}: {why}", e.path()),
            Some(what) => format!("{what}: {why}"),
            None => why,
        })
    })
}

/// The first thing with a name on the way to the mistake.
fn named(v: &Value, path: &serde_path_to_error::Path) -> Option<String> {
    let (mut at, mut list) = (v, "");
    for s in path.iter() {
        match s {
            Segment::Map { key } => (at, list) = (at.get(key)?, key.as_str()),
            Segment::Seq { index } => {
                at = at.get(index)?;
                let kinds = [("rules", "Rule"), ("networks", "Network"), ("groups", "Group"), ("bonds", "Group of cards"), ("nodes", "Node"), ("cards", "Card")];
                if let (Some((_, kind)), Some(name)) = (kinds.iter().find(|k| k.0 == list), at["name"].as_str()) {
                    return Some(format!("{kind} {name}"));
                }
            }
            _ => return None,
        }
    }
    None
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = match &self {
            Self::Invalid(_) => StatusCode::BAD_REQUEST,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::Unsupported(_) => StatusCode::NOT_IMPLEMENTED,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(serde_json::json!({ "error": self.to_string() }))).into_response()
    }
}
