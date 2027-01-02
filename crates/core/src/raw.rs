use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub trait Raw: Sized {
    type Bytes: Serialize + for<'a> Deserialize<'a>;

    fn to_raw(&self) -> Self::Bytes;
    fn from_raw(bytes: Self::Bytes) -> Self;
}

impl Raw for OsString {
    type Bytes = Vec<u8>;

    fn to_raw(&self) -> Vec<u8> {
        self.as_bytes().to_vec()
    }

    fn from_raw(bytes: Vec<u8>) -> Self {
        Self::from_vec(bytes)
    }
}

impl Raw for PathBuf {
    type Bytes = Vec<u8>;

    fn to_raw(&self) -> Vec<u8> {
        self.as_os_str().as_bytes().to_vec()
    }

    fn from_raw(bytes: Vec<u8>) -> Self {
        OsString::from_vec(bytes).into()
    }
}

impl<T: Raw> Raw for Vec<T> {
    type Bytes = Vec<T::Bytes>;

    fn to_raw(&self) -> Vec<T::Bytes> {
        self.iter().map(T::to_raw).collect()
    }

    fn from_raw(bytes: Vec<T::Bytes>) -> Self {
        bytes.into_iter().map(T::from_raw).collect()
    }
}

impl<T: Raw> Raw for Option<T> {
    type Bytes = Option<T::Bytes>;

    fn to_raw(&self) -> Option<T::Bytes> {
        self.as_ref().map(T::to_raw)
    }

    fn from_raw(bytes: Option<T::Bytes>) -> Self {
        bytes.map(T::from_raw)
    }
}

impl<K: Raw + Ord, V: Clone + Serialize + for<'a> Deserialize<'a>> Raw for BTreeMap<K, V> {
    type Bytes = Vec<(K::Bytes, V)>;

    fn to_raw(&self) -> Self::Bytes {
        let entries = self.iter();
        entries
            .map(|(key, value)| (key.to_raw(), value.clone()))
            .collect()
    }

    fn from_raw(entries: Self::Bytes) -> Self {
        let entries = entries.into_iter();
        entries
            .map(|(key, value)| (K::from_raw(key), value))
            .collect()
    }
}

pub fn serialize<S: Serializer>(value: &impl Raw, serializer: S) -> Result<S::Ok, S::Error> {
    value.to_raw().serialize(serializer)
}

pub fn deserialize<'a, T: Raw, D: Deserializer<'a>>(deserializer: D) -> Result<T, D::Error> {
    T::Bytes::deserialize(deserializer).map(T::from_raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Names {
        #[serde(with = "super")]
        name: OsString,
        #[serde(with = "super")]
        paths: Vec<PathBuf>,
        #[serde(with = "super")]
        clip: Option<PathBuf>,
        #[serde(with = "super")]
        rules: BTreeMap<PathBuf, bool>,
    }

    #[test]
    fn names_that_are_not_text_arrive_unchanged() {
        let name = OsString::from_vec(b"bad\xff.jpg".to_vec());
        let names = Names {
            paths: vec![PathBuf::from(&name), PathBuf::new()],
            clip: Some(PathBuf::from(&name)),
            rules: BTreeMap::from([(PathBuf::from(&name), true)]),
            name,
        };
        let mut stream = Vec::new();
        frame::write(&mut stream, &names).unwrap();

        assert_eq!(frame::read(&mut stream.as_slice()).unwrap(), Some(names));
    }
}
