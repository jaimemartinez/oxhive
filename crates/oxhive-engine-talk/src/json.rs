// Own
//! JSON as the disks have it too: [`oxhive_blocks::options`] says what it takes and how it is printed. Here is only what makes orders short to write.
pub use oxhive_blocks::options::json::{Reader, line, lines, parse};
pub use oxhive_blocks::options::{Object, Value as Json};

pub fn object<'a>(members: impl IntoIterator<Item = (&'a str, Json)>) -> Json {
    Json::Object(members.into_iter().collect())
}

/// What an order gives when it has nothing to say.
pub fn nothing() -> Json {
    Json::Object(Object::new())
}

/// An argument that is a text, or nothing if it is not there.
pub fn text<'a>(of: &'a Object, key: &str) -> &'a str {
    of.get(key).and_then(Json::text).unwrap_or_default()
}

/// One that is yes or no, if it is there.
pub fn yes(of: &Object, key: &str) -> Option<bool> {
    if let Some(Json::Bool(b)) = of.get(key) { Some(*b) } else { None }
}

/// A whole number, if it is there and fits.
pub fn whole<T: TryFrom<i128>>(of: &Object, key: &str) -> Option<T> {
    let n = match of.get(key)? {
        Json::Int(n) => i128::from(*n),
        Json::Uint(n) => i128::from(*n),
        _ => return None,
    };
    n.try_into().ok()
}
