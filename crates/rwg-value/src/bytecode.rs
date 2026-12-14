//! Versioned executable resource envelope shared by build tools and the runtime.
//! Compatibility checks do not validate arbitrary QuickJS instructions: the host
//! must supply artifacts from a trusted compiler.

pub const RWG_VERSION: &str = env!("CARGO_PKG_VERSION");
const MAGIC: &[u8; 8] = b"RWGQJBC\0";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Script = 1,
    Module = 2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for Error {}

/// Add rwg/QuickJS versions and the executable kind to trusted native bytecode.
pub fn encode(payload: &[u8], kind: Kind, quickjs: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(14 + RWG_VERSION.len() + quickjs.len() + payload.len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&[1, kind as u8]);
    for version in [RWG_VERSION, quickjs] {
        let len = u16::try_from(version.len()).expect("compiler version fits u16");
        bytes.extend_from_slice(&len.to_le_bytes());
        bytes.extend_from_slice(version.as_bytes());
    }
    bytes.extend_from_slice(payload);
    bytes
}

/// Check the envelope before passing its payload to QuickJS.
pub fn decode<'a>(bytes: &'a [u8], kind: Kind, quickjs: &str) -> Result<&'a [u8], Error> {
    let invalid = || Error("invalid rwg bytecode header".into());
    if bytes.get(..8) != Some(MAGIC.as_slice()) || bytes.get(8) != Some(&1) {
        return Err(invalid());
    }
    if bytes.get(9) != Some(&(kind as u8)) {
        return Err(Error(format!("bytecode kind mismatch: expected {kind:?}")));
    }
    let mut tail = bytes.get(10..).ok_or_else(invalid)?;
    for (name, expected) in [("rwg", RWG_VERSION), ("QuickJS", quickjs)] {
        let len = tail.get(..2).ok_or_else(invalid)?;
        let len = u16::from_le_bytes([len[0], len[1]]) as usize;
        tail = tail.get(2..).ok_or_else(invalid)?;
        let version = tail.get(..len).ok_or_else(invalid)?;
        if version != expected.as_bytes() {
            return Err(Error(format!(
                "{name} bytecode version mismatch: artifact {}, engine {expected}",
                String::from_utf8_lossy(version)
            )));
        }
        tail = &tail[len..];
    }
    if tail.is_empty() {
        return Err(Error("empty QuickJS bytecode payload".into()));
    }
    Ok(tail)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn header_roundtrip_and_every_truncated_header_fail_cleanly() {
        let bytes = encode(&[42], Kind::Module, "0.16.2");
        assert_eq!(decode(&bytes, Kind::Module, "0.16.2").unwrap(), [42]);
        for end in 0..bytes.len() {
            assert!(decode(&bytes[..end], Kind::Module, "0.16.2").is_err());
        }
    }
}
