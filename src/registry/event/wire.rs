use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;

use serde::de::{Error, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::super::json::Object;

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "kebab-case",
    deny_unknown_fields
)]
pub(super) enum Config {
    Release {
        schema_version: u32,
        name: String,
        version: String,
        description: String,
        license: String,
        #[serde(default, deserialize_with = "present")]
        repository: Option<String>,
        #[serde(default, deserialize_with = "present")]
        homepage: Option<String>,
        #[serde(default, deserialize_with = "unique")]
        dependencies: Dependencies,
        #[serde(default, deserialize_with = "unique")]
        target: BTreeMap<String, Target>,
        #[serde(default, deserialize_with = "unique")]
        features: BTreeMap<String, Feature>,
    },
    Yank {
        schema_version: u32,
        name: String,
        version: String,
        id: String,
        #[serde(default, deserialize_with = "present")]
        reason: Option<String>,
    },
    Unyank {
        schema_version: u32,
        name: String,
        version: String,
        yank_id: String,
    },
}

pub(super) type Dependencies = BTreeMap<String, Requirement>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    #[serde(default, deserialize_with = "unique")]
    pub dependencies: Dependencies,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Feature {
    #[serde(default)]
    pub default: bool,
    #[serde(default)]
    pub dependencies: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(super) struct Requirement {
    pub version: String,
    #[serde(default, deserialize_with = "present")]
    pub registry: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default, deserialize_with = "present")]
    pub default_features: Option<bool>,
    #[serde(default)]
    pub optional: bool,
    #[serde(default, deserialize_with = "present")]
    pub linkage: Option<String>,
}

// Missing fields use the default. Explicit null is not a valid value.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

// Serde checks duplicate struct fields, but a normal map replaces earlier values.
fn unique<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    struct Unique<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Unique<T> {
        type Value = BTreeMap<String, T>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("an object with unique keys")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut values = BTreeMap::new();

            while let Some(key) = map.next_key::<String>()? {
                if values.contains_key(&key) {
                    return Err(M::Error::custom(format!("duplicate key {key:?}")));
                }

                values.insert(key, map.next_value::<Object<T>>()?.0);
            }

            Ok(values)
        }
    }

    input.deserialize_map(Unique(PhantomData))
}
