# Features and package options

Schema 1 supports feature definitions on CMake libraries. The application requests a capability.

```toml
[dependencies]
demo-report = { path = "demo-report", features = ["markdown"] }
```

The package maps that capability to its own CMake option.

```toml
[features.markdown]
cmake-options = { DEMO_REPORT_MARKDOWN = true }
```

This adds `-DDEMO_REPORT_MARKDOWN:BOOL=ON` when configuring demo-report. CMake chooses sources and propagates the public definition. Without the feature the package default applies (OFF here). Previous CMake cache values must not leak between variants.

## Fields

All fields are optional. Names follow package naming rules. Name arrays are unique and unordered.

| Field | Type and default | Meaning |
|---|---|---|
| `dependencies.<package>.features` | string array, `[]` | Explicit requests |
| `dependencies.<package>.default-features` | boolean, true | Also request defaults |
| `dependencies.<package>.optional` | boolean, false | Include only when activated by a feature |
| `features.<name>.default` | boolean, false | Include in default selection |
| `features.<name>.dependencies` | string array, `[]` | Activate direct optional dependencies |
| `features.<name>.cmake-options` | boolean table, empty | Additional [options](package-adapters.md#cmake-options) for this package |

Each feature must activate at least one dependency or option. Every optional dependency must be reachable from a feature. Reject invalid references and reserved option keys. Path, Git and registry source rules still apply.

For example, the library can offer logging by default.

```toml
[dependencies.demo-log]
path = "../demo-log"
optional = true

[features.logging]
default = true
dependencies = ["demo-log"]
cmake-options = { DEMO_REPORT_LOGGING = true }
```

A consumer can request Markdown alone.

```toml
[dependencies]
demo-report = { path = "demo-report", default-features = false, features = ["markdown"] }
```

## Resolution and errors

1. Union explicit requests per reachable package per project. Include defaults when any active consumer requests them. Setting `default-features = false` opts out for that consumer only. Workspace members resolve independently.
2. Activate optional edges and revisit packages as requests arrive until stable. Inactive edges trigger neither access nor constraints. Packages reachable by other edges remain selected.
3. Merge fixed `build.cmake-options` and active feature options. Collapse equal values. For contradictory values report both origins. Missing features or conflicts exclude a registry candidate. If no selection works, fail `update` and preserve the lock.
4. Save active requests, effective features and options and the active graph. Locked builds verify the selection without resolving again. Changes require an update. `PreparedPackage` carries names and options separately into [build identity](artifact-cache.md).

PubGrub resolves requested features at the same version as the package. Discarded candidates lose their requirements. Missing or corrupt index files are metadata errors. Standalone library updates use defaults. Applications select via dependency entries. There are no extra CLI flags, feature-to-feature references or consumer CMake overrides.

## Index and lockfile

Local `versions[].features` uses the manifest tables. Edges accept shorthand strings or tables such as `log = { version = "^1.0.0", optional = true, features = ["color"] }`. For packages defining features, `versions[].cmake-options` includes fixed options, default empty. Require matching metadata in the pinned manifest.

Schema 5 extends schema 4 including Git-only and path graphs. Root and package `requests` map active children to nondefault `features`, `default-features` and [linkage](linkage.md). Package `features` holds sorted effective names. `cmake-options` records effective booleans including fixed options for packages defining features. Empty fields can be omitted. Only active edges remain. Earlier schemas suffice without additional requirements or active configuration. Locked builds validate pinned or local manifests without a live index.

## Verification

Run with Rust 1.90+ and Git.

```bash
cargo test --locked --test features --test registry_config
```

[Feature tests](../../tests/features.rs) cover defaults, later requests, inactive sources, conflicts, tampering and version changes. [Registry tests](../../tests/registry_config.rs) use pinned features despite working tree edits.
