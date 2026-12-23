use std::io;

use serde::Deserialize;

use super::{QualifiedPackageName, index::PackageIndex};
use crate::registry;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Security {
    #[serde(default, deserialize_with = "days")]
    minimum_release_age: i64,
    #[serde(default)]
    exceptions: Vec<Exception>,
}

fn days<'de, D: serde::Deserializer<'de>>(input: D) -> Result<i64, D::Error> {
    let value = String::deserialize(input)?;
    value
        .strip_suffix('d')
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse::<std::num::NonZeroU32>().ok())
        .map(|n| i64::from(n.get()) * 86400)
        .ok_or_else(|| serde::de::Error::custom("expected a positive day count such as 7d"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Exception {
    registry: String,
    package: String,
    digest: String,
    reason: String,
}

impl Security {
    pub(crate) fn validate(&self) -> io::Result<()> {
        for entry in &self.exceptions {
            registry::registry_url(&entry.registry)?;
            entry.package.parse::<QualifiedPackageName>()?;
            registry::check_digest(&entry.digest)?;

            if entry.reason.trim().is_empty() {
                return Err(io::Error::other("expected a nonempty exception reason"));
            }
        }

        Ok(())
    }

    pub(crate) fn check(
        &self,
        url: &str,
        name: &QualifiedPackageName,
        digest: &str,
        seen: Option<i64>,
        now: i64,
    ) -> io::Result<()> {
        if self.minimum_release_age == 0
            || seen.is_some_and(|s| now.saturating_sub(s) >= self.minimum_release_age)
        {
            return Ok(());
        }

        for exception in &self.exceptions {
            if exception.registry == url
                && exception.package == name.to_string()
                && exception.digest == digest
            {
                eprintln!("minimum-release-age exception for {url} {name} {digest}");
                return Ok(());
            }
        }

        let detail = match seen
            .and_then(|s| s.checked_add(self.minimum_release_age))
            .and_then(|s| jiff::Timestamp::from_second(s).ok())
        {
            Some(time) => format!("eligible at {time}"),
            None => "missing signed first observation".to_owned(),
        };
        Err(io::Error::other(format!(
            "minimum-release-age blocks {url} {name} {digest}: {detail}"
        )))
    }

    pub(crate) fn filter(&self, url: &str, index: &mut PackageIndex) {
        let now = jiff::Timestamp::now().as_second();
        index.retain_candidates(|name, release| {
            if let Err(error) =
                self.check(url, name, &release.manifest_digest, release.first_seen, now)
            {
                eprintln!("{error}");
                return false;
            }

            true
        });
    }
}
