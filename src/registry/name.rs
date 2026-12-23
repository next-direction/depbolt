use std::fmt;
use std::io;
use std::str::FromStr;

use crate::project::manifest;

/// A published package name within a registry, independent of its version.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct QualifiedPackageName {
    vendor: String,
    package: String,
}

impl QualifiedPackageName {
    /// Returns the personal or organization namespace.
    pub fn vendor(&self) -> &str {
        &self.vendor
    }

    /// Returns the package segment without the vendor.
    pub fn package(&self) -> &str {
        &self.package
    }
}

impl FromStr for QualifiedPackageName {
    type Err = io::Error;

    /// Rejects names without exactly two valid segments, without normalizing the input.
    fn from_str(name: &str) -> Result<Self, Self::Err> {
        let Some((vendor, package)) = name.split_once('/') else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a qualified package name (vendor/package)",
            ));
        };

        for (field, segment) in [("vendor", vendor), ("package", package)] {
            if !manifest::valid_package_name(segment) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("invalid {field} segment {segment:?} in qualified package name"),
                ));
            }
        }

        Ok(Self {
            vendor: vendor.to_owned(),
            package: package.to_owned(),
        })
    }
}

impl fmt::Display for QualifiedPackageName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.vendor, self.package)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_both_segments_and_keeps_local_names_simple() {
        for (vendor, package) in [
            ("next-direction", "demo-core"),
            ("a", "b"),
            ("org2", "lib-3"),
        ] {
            let input = format!("{vendor}/{package}");
            let name = input.parse::<QualifiedPackageName>().expect("valid name");
            assert_eq!(name.vendor(), vendor);
            assert_eq!(name.package(), package);
            assert_eq!(name.to_string(), input);
            assert!(!manifest::valid_package_name(&input));
        }
    }

    #[test]
    fn same_package_in_different_namespaces_has_distinct_keys() {
        let acme = "acme/json".parse::<QualifiedPackageName>().expect("acme");
        let other = "nlohmann/json"
            .parse::<QualifiedPackageName>()
            .expect("nlohmann");
        assert_ne!(acme, other);
    }

    #[test]
    fn requires_exactly_two_segments() {
        for input in [
            "",
            "json",
            "/json",
            "acme/",
            "acme//json",
            "acme/json/extra",
        ] {
            assert!(input.parse::<QualifiedPackageName>().is_err(), "{input:?}");
        }
    }

    #[test]
    fn rejects_invalid_segments_on_either_side_without_normalization() {
        for segment in [
            "A", "1a", "-a", "a-", "a--b", "a_b", "a.b", "..", "@a", "ä", " a", "a ", "a%2fb",
        ] {
            for input in [format!("{segment}/json"), format!("acme/{segment}")] {
                let error = input.parse::<QualifiedPackageName>().expect_err(&input);
                assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{input:?}");
            }
        }
    }
}
