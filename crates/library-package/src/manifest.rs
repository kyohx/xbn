use super::{MAX_ENTRIES, valid_module};
use serde::{
    Deserialize, Serialize,
    de::{Error, MapAccess, Visitor},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format_version: u32,
    pub name: String,
    pub version: String,
    pub xbn_version: String,
    #[serde(deserialize_with = "unique_targets")]
    pub targets: BTreeMap<String, String>,
    #[serde(
        default,
        deserialize_with = "unique_targets",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub system_imports: BTreeMap<String, Vec<super::SystemImport>>,
}

fn unique_targets<'de, D: serde::Deserializer<'de>, V: Deserialize<'de>>(
    d: D,
) -> Result<BTreeMap<String, V>, D::Error> {
    struct Targets<V>(std::marker::PhantomData<V>);
    impl<'de, V: Deserialize<'de>> Visitor<'de> for Targets<V> {
        type Value = BTreeMap<String, V>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object mapping unique target triples to archive names")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
            let mut m = BTreeMap::new();
            while let Some((key, value)) = a.next_entry::<String, V>()? {
                if m.insert(key.clone(), value).is_some() {
                    return Err(A::Error::custom(format!("duplicate target {key}")));
                }
            }
            Ok(m)
        }
    }
    d.deserialize_map(Targets(std::marker::PhantomData))
}

pub(crate) fn is_archive_name(s: &str) -> bool {
    let Some(stem) = s.strip_suffix(".a") else {
        return false;
    };
    !stem.is_empty()
        && s.len() <= 255
        && stem.as_bytes()[0].is_ascii_alphanumeric()
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

impl Manifest {
    pub(crate) fn validate(&self, expected: &str) -> Result<(), String> {
        if self.format_version != 1 {
            return Err(format!(
                "unsupported format_version {} (expected 1)",
                self.format_version
            ));
        }
        if self.xbn_version != env!("CARGO_PKG_VERSION") {
            return Err(format!(
                "incompatible xbn_version {} (expected {})",
                self.xbn_version,
                env!("CARGO_PKG_VERSION")
            ));
        }
        if self.name != expected || !valid_module(&self.name) {
            return Err(format!(
                "module name {:?} (expected {:?})",
                self.name, expected
            ));
        }
        semver::Version::parse(&self.version)
            .map_err(|e| format!("invalid library version: {e}"))?;
        if self.targets.is_empty() || self.targets.len() > MAX_ENTRIES - 2 {
            return Err("invalid target count".into());
        }
        let mut names = BTreeSet::new();
        for (target, name) in &self.targets {
            if target.is_empty()
                || target.len() > 255
                || !target
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                || !is_archive_name(name)
            {
                return Err(format!("invalid target mapping {target:?}: {name:?}"));
            }
            if !names.insert(name) {
                return Err(format!("multiple targets refer to archive {name:?}"));
            }
        }
        super::system::validate(&self.system_imports, &self.targets)
    }
}
