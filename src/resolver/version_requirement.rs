use std::fmt;

use semver::{Comparator, Op, Version, VersionReq};

/// A validated exact, caret or bounded requirement for stable versions and pre-releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRequirement(VersionReq);

/// Invalid dependency requirement with the original input and a diagnostic.
#[derive(Debug)]
pub struct VersionRequirementError {
    input: String,
    reason: String,
}

impl fmt::Display for VersionRequirementError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "invalid version requirement {:?}: {}",
            self.input, self.reason
        )
    }
}

impl std::error::Error for VersionRequirementError {}

impl fmt::Display for VersionRequirement {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // depbolt spells exact requirements without semver's leading equals sign.
        let requirement = self.0.to_string();
        formatter.write_str(requirement.trim_start_matches('='))
    }
}

impl VersionRequirement {
    /// Parses a release requirement such as `1.2.3`, `^1.2.3` or `>=1.2.3, <1.5.0`.
    ///
    /// # Errors
    ///
    /// Rejects unsupported syntax, incomplete versions, build metadata and empty ranges.
    pub fn parse(input: &str) -> Result<Self, VersionRequirementError> {
        let comparators = parse_comparators(input).map_err(|reason| VersionRequirementError {
            input: input.to_owned(),
            reason,
        })?;
        Ok(Self(VersionReq { comparators }))
    }

    /// Checks a candidate, allowing pre-releases only for explicitly named version triples.
    pub fn matches(&self, candidate: &Version) -> bool {
        candidate.build.is_empty() && self.0.matches(candidate)
    }
}

fn parse_comparators(input: &str) -> Result<Vec<Comparator>, String> {
    if let Some(bounds) = input.strip_prefix(">=") {
        let (lower, upper) = bounds
            .split_once(',')
            .ok_or("expected an upper bound after ','")?;
        let upper = upper
            .trim_start_matches(' ')
            .strip_prefix('<')
            .ok_or("expected an exclusive upper bound starting with '<'")?;
        let lower = release(lower)?;
        let upper = release(upper)?;

        if lower >= upper {
            return Err("upper bound must be greater than lower bound".into());
        }

        return Ok(vec![
            comparator(Op::GreaterEq, lower),
            comparator(Op::Less, upper),
        ]);
    }

    if let Some(version) = input.strip_prefix('^') {
        return Ok(vec![comparator(Op::Caret, release(version)?)]);
    }

    // VersionReq::parse would interpret a bare version as a caret requirement.
    Ok(vec![comparator(Op::Exact, release(input)?)])
}

pub(crate) fn release(input: &str) -> Result<Version, String> {
    let version =
        Version::parse(input).map_err(|error| format!("expected MAJOR.MINOR.PATCH ({error})"))?;

    if !version.build.is_empty() {
        return Err("build metadata is unsupported".into());
    }

    Ok(version)
}

fn comparator(op: Op, version: Version) -> Comparator {
    Comparator {
        op,
        major: version.major,
        minor: Some(version.minor),
        patch: Some(version.patch),
        pre: version.pre,
    }
}

impl VersionRequirement {
    /// SemVer intervals alone include unrelated pre-releases between stable versions.
    pub(super) fn range<'a>(
        &self,
        versions: impl Iterator<Item = &'a Version>,
    ) -> pubgrub::Ranges<Version> {
        use std::ops::Bound::Included;

        let interval = self.interval();
        let excluded: pubgrub::Ranges<Version> = versions
            .filter(|v| !v.pre.is_empty() && interval.contains(*v) && !self.matches(v))
            .map(|v| (Included(v.clone()), Included(v.clone())))
            .collect();

        interval.intersection(&excluded.complement())
    }

    fn interval(&self) -> pubgrub::Ranges<Version> {
        use pubgrub::Ranges;

        let first = &self.0.comparators[0];
        let lower = boundary(first);

        match first.op {
            Op::Exact => Ranges::singleton(lower),
            Op::GreaterEq => Ranges::between(lower, boundary(&self.0.comparators[1])),
            Op::Caret if lower.major > 0 => match lower.major.checked_add(1) {
                Some(next) => Ranges::between(lower, Version::new(next, 0, 0)),
                None => Ranges::higher_than(lower),
            },
            Op::Caret if lower.minor > 0 => {
                let upper = match lower.minor.checked_add(1) {
                    Some(next) => Version::new(0, next, 0),
                    None => Version::new(1, 0, 0),
                };
                Ranges::between(lower, upper)
            }
            Op::Caret => {
                let stable = Version::new(0, 0, lower.patch);
                Ranges::from_range_bounds(lower..=stable)
            }
            _ => unreachable!("parse_comparators only accepts exact, bounded and caret forms"),
        }
    }
}

fn boundary(comparator: &Comparator) -> Version {
    let mut version = Version::new(
        comparator.major,
        comparator.minor.expect("validated full minor version"),
        comparator.patch.expect("validated full patch version"),
    );
    version.pre = comparator.pre.clone();
    version
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solver_ranges_match_semver_for_indexed_versions() {
        for input in [
            "1.2.3-rc.1",
            "^0.0.3-beta",
            "^0.2.3-beta",
            "^1.2.3-rc.1",
            ">=0.0.3-beta, <1.2.3-rc.2",
            "1.2.3",
            ">=0.0.3, <1.2.3",
            "^0.0.0",
            "^0.0.3",
            "^0.2.3",
            "^1.2.3",
            "^0.18446744073709551615.0",
            "^18446744073709551615.0.0",
        ] {
            let requirement = VersionRequirement::parse(input).expect("valid requirement");

            for candidate in [
                "0.0.3-beta",
                "0.0.3-rc.1",
                "0.2.3-rc.1",
                "1.2.3-rc.1",
                "1.2.3-rc.2",
                "1.2.4-alpha",
                "2.0.0-alpha",
                "0.0.0",
                "0.0.3",
                "0.0.4",
                "0.2.3",
                "0.2.4",
                "0.3.0",
                "0.18446744073709551615.1",
                "1.0.0",
                "1.2.3",
                "1.2.4",
                "2.0.0",
                "18446744073709551615.1.0",
            ] {
                let version = Version::parse(candidate).expect("valid release");
                let range = requirement.range(std::iter::once(&version));
                assert_eq!(
                    range.contains(&version),
                    requirement.matches(&version),
                    "{input} against {candidate}"
                );
            }
        }
    }
}
