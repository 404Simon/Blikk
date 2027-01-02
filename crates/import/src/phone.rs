use std::ffi::OsStr;
use std::path::{Component, Path};

use blikk_core::import::Device;

use crate::process::Address;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connected {
    pub device: Device,
    pub name: String,
    pub address: Address,
}

pub type OnChange<'a> = dyn FnMut(&[Connected]) + 'a;

pub(crate) fn is_name(name: &OsStr) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(Component::Normal(part)) if part == name) && parts.next().is_none()
}
