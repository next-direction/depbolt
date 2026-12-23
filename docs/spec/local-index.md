# Local package index

Schema 1 describes releases before [version resolution](#version-resolution). The [project configuration](manifest.md#registry-dependencies) maps aliases to indexes. [Lockfile schema 4](lockfile.md#schema-4-for-local-registries) records plain local selections. See the [remote registry contract](registry.md) for Zot.

## Identity and access

Package identity combines canonical index directory and package name during resolution. The Git address identifies release sources. Separate indexes can list identical names and addresses.

A `MetadataProvider` serves one index. `package(name)` returns identity, all releases and direct requirements in one call. Requirements inherit the parent index before root [redirects](manifest.md#registry-overrides). Never search another index automatically.

## File format

Each package has one regular UTF-8 `<name>.toml` directly in the index directory. Reject symlinks and unknown fields. See the [demo-core example](../examples/index/demo-core.toml).

| Field | TOML type | Rule |
|---|---|---|
| `schema-version` | integer | Required, 1 |
| `name` | string | Required valid [name](manifest.md) matching the request |
| `versions` | array of tables | Required, nonempty |
| `versions[].version` | string | Required unique SemVer version, prereleases allowed, no build metadata |
| `versions[].git` | string | Required HTTPS URL or path relative to the index directory |
| `versions[].commit` | string | Required full Git ID of 40 or 64 ASCII hex digits |
| `versions[].dependencies` | table | Optional, defaults to empty. Maps names to [requirements](version-requirements.md) or [feature tables](features.md). |

A version may declare [target-specific dependencies](targets.md). For example, a global direct requirement looks like this.

```toml
[versions.dependencies]
demo-common = "^1.2.0"
```

## Lookup

`LocalIndex::open` validates the directory and identifies it. Validate the requested name before opening its file. Read only that file, without Git or network access. Validate all releases and return them in ascending SemVer order with requirements sorted by name. Never select a release or write during lookup. Missing, unreadable or invalid data fails the entire request with path, cause and field path where applicable. Fetching later verifies commit availability and package identity.

## Version resolution

`resolver::resolve_versions(provider, requirements)` takes one index and a sorted map of direct requirements. An internal root groups the requests.

1. PubGrub processes pending names alphabetically. Project resolution keys packages, features and options by effective index and name. Load metadata once per package on demand. Remove [excluded prereleases](version-requirements.md#prereleases) from each interval.
2. Try the highest currently allowed release first and add its requirements. Backtracking can revise choices. Global maximality is not guaranteed.
3. Return a sorted identity map with one version per required package, excluding the internal root. Empty input yields an empty map.
4. If at least two direct consumers each have exactly one matching release but no version satisfies their shared dependency, report the first such package alphabetically, consumers, versions and original requirements from loaded metadata. Otherwise keep PubGrub's interval explanation. Provider errors abort separately.

Selection needs neither Git nor lock writes. During `update` graph validation rejects revisiting an active path with `dependency cycle` and the path. Completed nodes can be shared.

Run `cargo test --locked --test local_index --test version_resolution` for [index validation](../../tests/local_index.rs), ordering, separate indexes, diamonds, conflicts and alternative releases.
