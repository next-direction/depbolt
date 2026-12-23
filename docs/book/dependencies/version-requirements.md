# Version Requirements

Use one of three forms for the `version` field of a registry dependency.

| Requirement | Accepted stable releases |
|---|---|
| `1.2.3` | Exactly 1.2.3 |
| `^1.2.3` | From 1.2.3 up to, but excluding, 2.0.0 |
| `>=1.2.3, <1.5.0` | From 1.2.3 up to, but excluding, 1.5.0 |

A caret allows changes below the first nonzero component. For example, `^0.2.3` stops before 0.3.0 and `^0.0.3` stops before 0.0.4. The upper bound of `^0.0.0` is 0.0.1.

Write all three components. Wildcards, a leading equals sign, tilde ranges and build metadata such as `+local` are unsupported. A Git tag is a literal reference.

## Pre-releases

Every requirement on a package must explicitly mention a pre-release with the same major, minor and patch numbers for that pre-release to qualify. Normal range checks still apply.

For example, `^1.2.3-rc.1` admits `1.2.3-rc.2`, `1.2.3` and `1.3.0`. It excludes `1.3.0-rc.1`. If another consumer requires `^1.2.3`, only stable versions qualify.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Lockfiles](lockfiles.md)
