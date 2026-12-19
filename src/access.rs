//! Shared private-file and bearer checks. Errors never contain values or paths.
use crate::{Result, reader};
use std::{io::Read, os::unix::fs::MetadataExt, path::Path};

pub fn private_text(path: &Path, limit: u64) -> Result<String> {
    let file = reader::open(path)?;
    let meta = file.metadata()?;
    if meta.uid() != rustix::process::getuid().as_raw()
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
        || meta.len() > limit
    {
        return Err("private file required".into());
    }
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text)?;
    if text.len() as u64 > limit {
        return Err("oversize".into());
    }
    Ok(text)
}

#[derive(Clone, Copy, PartialEq)]
pub struct Bearer(blake3::Hash);
impl Bearer {
    pub fn read(path: &Path) -> Result<Self> {
        let token = bearer_text(path)?;
        Ok(Self(blake3::hash(token.as_bytes())))
    }
    pub fn accepts(&self, header: Option<&[u8]>) -> bool {
        header.is_some_and(|bytes| blake3::hash(bytes) == self.0)
    }
}

pub(crate) fn bearer_text(path: &Path) -> Result<String> {
    let token = private_text(path, 129)?;
    let token = token.strip_suffix('\n').unwrap_or(&token);
    if !(32..=128).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("invalid token".into());
    }
    Ok(format!("Bearer {token}"))
}
