//! The name of a service or a feed, as the database, the settings, the API and file
//! names keep it. Small enough to copy around like the enum it replaces.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// 1..=[`Id::MAX`] of `a-z`, `0-9` and `_`: safe in a file name, a settings key and a
/// URL. Orders as its text does.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id {
    /// Padded with zeros.
    bytes: [u8; Id::MAX],
    len: u8,
}

impl Id {
    pub const MAX: usize = 47;

    pub fn new(s: &str) -> Option<Self> {
        Self::valid(s.as_bytes()).then(|| Self::copy(s.as_bytes()))
    }

    /// For the names written in the program: a bad one does not compile.
    pub const fn literal(s: &str) -> Self {
        assert!(Self::valid(s.as_bytes()), "not an id");
        Self::copy(s.as_bytes())
    }

    const fn valid(s: &[u8]) -> bool {
        if s.is_empty() || s.len() > Self::MAX {
            return false;
        }
        let mut i = 0;
        while i < s.len() {
            if !matches!(s[i], b'a'..=b'z' | b'0'..=b'9' | b'_') {
                return false;
            }
            i += 1;
        }
        true
    }

    const fn copy(s: &[u8]) -> Self {
        let mut bytes = [0; Self::MAX];
        let mut i = 0;
        while i < s.len() {
            bytes[i] = s[i];
            i += 1;
        }
        Self { bytes, len: s.len() as u8 }
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len as usize]).expect("an id is ASCII")
    }
}

impl fmt::Debug for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl Serialize for Id {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = std::borrow::Cow::<str>::deserialize(d)?;
        Id::new(&s).ok_or_else(|| serde::de::Error::custom("not a name of a service or a feed"))
    }
}

#[cfg(test)]
mod tests {
    use super::Id;

    #[test]
    fn only_safe_names() {
        for good in ["x", "pixiv_private_bookmarks", "a1_b2"] {
            assert_eq!(Id::new(good).map(|i| i.as_str().to_string()).as_deref(), Some(good));
        }
        let long = "a".repeat(Id::MAX + 1);
        for bad in ["", "Reddit", "a b", "a/b", "a:b", "..", "ъ", long.as_str()] {
            assert_eq!(Id::new(bad), None, "{bad}");
        }
        assert!(Id::literal("ab") < Id::literal("abc") && Id::literal("abc") < Id::literal("b"));
    }
}
