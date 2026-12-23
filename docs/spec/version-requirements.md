# Version requirements

[Registry dependencies](manifest.md#registry-dependencies) accept requirement strings. `package.version` remains a concrete SemVer version. Git tags are references.

## Accepted forms

| Form | Example | Selection |
|---|---|---|
| Exact | `1.2.3` | Only 1.2.3 |
| Caret | `^1.2.3` | At least 1.2.3 and below 2.0.0 |
| Explicit range | `>=1.2.3, <1.5.0` | Inclusive lower and exclusive upper bound |

Each numeric core has three `u64` components without leading zeros. Explicit ranges require `>=` then a comma then `<`, with a strictly greater upper bound. Only ASCII spaces immediately after the comma are permitted. Caret increments the first nonzero component and zeros subsequent components. Thus `^0.2.3`, `^0.0.3` and `^0.0.0` exclude 0.3.0, 0.0.4 and 0.0.1 respectively.

Reject other forms including `=1.2.3`, tilde ranges, partial versions, wildcards, single bounds, `>`, `<=`, `!=`, alternatives and build metadata. Report input and cause before solving.

## Prereleases

Every requirement, including transitive and locked requests, must explicitly mention a prerelease with the candidate's numeric core to admit that prerelease. Normal SemVer ordering and bounds still apply.

| Requirement | Accepted | Rejected |
|---|---|---|
| `^1.2.3` | `1.2.4` | `1.2.4-beta.1` |
| `1.2.3-rc.1` | `1.2.3-rc.1` | `1.2.3-rc.2`, `1.2.3` |
| `^1.2.3-rc.1` | `1.2.3-rc.2`, `1.2.3`, `1.3.0` | `1.2.3-beta`, `1.3.0-rc.1` |
| `>=1.2.3, <2.0.0-rc.1` | `1.3.0`, `2.0.0-beta` | `1.3.0-beta`, `2.0.0-rc.1` |

An upper bound can admit prereleases. Use `>=1.2.3, <2.0.0` for stable releases only.

## Rust interface and selection

`depbolt::resolver::VersionRequirement::parse(&str)` returns a validated requirement or `VersionRequirementError` with input and cause. `matches(&semver::Version)` rejects build metadata. Neither operation performs I/O. Since `semver::VersionReq::parse("1.2.3")` implies caret, the [parser](../../src/resolver/version_requirement.rs) explicitly uses `Op::Exact`.

A candidate must satisfy all requirements for the identity. Of 1.0.0, 1.1.0, 1.2.0, 1.3.0 and 2.0.0, only 1.2.0 and 1.3.0 satisfy both `^1.0.0` and `^1.2.0`. Replacing the latter with `^2.0.0` leaves no candidate. [PubGrub](local-index.md#version-resolution) selects a concrete version for the [lockfile](lockfile.md).

Run `cargo test --locked --test version_requirements` for [syntax, boundaries and intersections](../../tests/version_requirements.rs), including invalid exact prefixes, incomplete versions and empty or reversed ranges.
