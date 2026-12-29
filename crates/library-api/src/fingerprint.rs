use std::{collections::BTreeSet, fmt::Write};

const PREFIX: &str = "xbn_sdk_signature_";

/// Bind the exact api.json bytes to the selected target's implementation. A
/// marker detects mismatched files, not the authenticity of the publisher.
pub fn signature_marker(module: &str, api: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, api);
    let mut name = format!("{PREFIX}{module}_");
    for b in digest.as_ref() {
        write!(name, "{b:02x}").unwrap();
    }
    name
}

/// The module must contain exactly one reserved API marker and it must agree
/// with this metadata. Arity-only symbol comparisons cannot detect type changes.
pub fn verify_signature(
    module: &str,
    api: &[u8],
    symbols: &BTreeSet<String>,
) -> Result<(), String> {
    let expected = signature_marker(module, api);
    let mut markers = symbols.iter().filter(|s| s.starts_with(PREFIX));
    if markers.next() == Some(&expected) && markers.next().is_none() {
        Ok(())
    } else {
        Err(format!(
            "{module}: missing, conflicting, or incorrect API signature marker"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_one_matching_marker_including_when_both_versions_are_present() {
        let api = b"original API";
        let mut exports = BTreeSet::from(["another_symbol".into()]);
        assert!(verify_signature("words", api, &exports).is_err());
        exports.insert(signature_marker("words", api));
        assert!(verify_signature("words", api, &exports).is_ok());
        assert!(verify_signature("words", b"changed type", &exports).is_err());
        exports.insert(signature_marker("words", b"changed type"));
        assert!(verify_signature("words", api, &exports).is_err());
        assert!(verify_signature("words", b"changed type", &exports).is_err());
    }
}
