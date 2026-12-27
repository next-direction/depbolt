# Project manifest (`depbolt.toml`)

## File format and schema

Use a regular TOML file at the project root. Schema 1 requires the following values.

| Field | Type | Constraints |
|---|---|---|
| `schema-version` | integer | 1 |
| `package.name` | string | Simple name matching `[a-z][a-z0-9]*(?:-[a-z0-9]+)*`. Libraries can use `vendor/package` with two such names. |
| `package.version` | string | Concrete SemVer version |
| `build.kind` | string | `executable`, `header-only`, `library` or `cmake-library` |
| `build.cpp-standard` | integer | 20 |

Optional tables default to empty. They cover `dependencies`, [dev-dependencies](library-projects.md#test-dependencies), [adapters](package-adapters.md), [profile](profiles.md), [target](targets.md) and library [features](features.md). The optional [overrides](#registry-overrides) array defaults to empty. [Distribution](#distribution-and-local-development) adds release requirements.

Reject unknown keys, missing required values, wrong types and invalid combinations. Report file, field path and cause for field errors and file position for syntax errors.

```toml
schema-version = 1

[package]
name = "hello-cpp"
version = "0.1.0"

[build]
kind = "executable"
cpp-standard = 20
```

## Build metadata

Fields below apply only to their specified kind.

| Kind | Field | Type and rule |
|---|---|---|
| `executable` | `build.target` | String, default `app` |
| `header-only` | `build.include-dir` | Required relative public include directory string |
| `cmake-library` | `build.cmake-package` | Required Config package name string for `find_package` |
| `cmake-library` | `build.target` | Required exported target string for `target_link_libraries` |
| `library` | `build.linkage` | [Generated library](library-projects.md), default `["static"]` |
| `cmake-library` | `build.linkage` | [Supported variants](linkage.md), default `["static"]` |
| `cmake-library` | `build.cmake-options` | [Boolean options](package-adapters.md#cmake-options), default empty table |

CMake names match `[A-Za-z0-9_][A-Za-z0-9_.+-]*`. Exported targets may join such names with `::`. Include directories accept `.` or slash-separated names under the same grammar. Reject absolute paths, empty components and embedded `.` or `..`.

```toml
[build]
kind = "header-only"
cpp-standard = 20
include-dir = "include"
```

```toml
[build]
kind = "cmake-library"
cpp-standard = 20
cmake-package = "DemoCore"
target = "DemoCore::demo-core"
```

Consumers receive the public header path or an [installed CMake target](cmake-library.md). Any kind can be declared at the root. See [application builds](build.md) and [library projects](library-projects.md). Manifest validation checks fields only. `update` runs no build steps. Git and path packages use the same parser. Packages without manifests resolve as leaves and need explicit adapters for builds.

## Registry dependencies

Use one source per direct requirement. Quote [qualified Zot names](registry.md#vendor-namespaces). A string abbreviates a table with a required `version` string matching the [version grammar](version-requirements.md). Optional fields include [feature requests](features.md), [linkage](linkage.md) and `registry`, a simple alias or a canonical HTTPS URL for qualified distribution dependencies. Qualified root requests use the [compiled default](registry.md#compiled-default-registry) when the registry is omitted. Simple names require an explicit local index alias.

```toml
[dependencies]
"next-direction/demo-core" = "^0.1.0"
"company/internal" = { version = "^2.0.0", registry = "company" }
image-codec = { version = "^0.1.0", registry = "local" }
```

Aliases require a regular UTF-8 `.depbolt/config.toml` in a real directory. Each `registries.<name>` has exactly one string, either `path` relative to the project root or `url` with the [canonical registry prefix](registry.md#source-selection). This file can also set [local overrides](#distribution-and-local-development) and [minimum release age](trust.md#minimum-release-age).

```toml
[registries.local]
path = "../package-index"

[registries.company]
url = "https://packages.example.org/cpp"
```

`Project::resolve_registry_versions()` resolves direct and transitive registry requirements and features for the native target. It returns identities and versions, reads local indexes and fetches Zot metadata over HTTPS. Only the [metadata cache](registry.md#metadata-cache) is written. Git and path requirements use the source graph. Remote selections and registry redirects use [lockfile schema 7](lockfile.md#schema-7-for-zot) or later.

## Direct Git dependencies

Git and [path](path-dependencies.md) dependency keys are simple names. Use `path` for a local directory, or `git` plus exactly one selector below. Both forms accept feature and linkage requests.

| String | Constraints |
|---|---|
| `git` | At least one non-whitespace character, no control characters |
| `tag`, `branch` | Nonempty without whitespace or control characters |
| `commit` | Full 40- or 64-digit ASCII hexadecimal object ID |

```toml
[dependencies]
demo-core = { git = "../demo-core", tag = "v0.1.0" }
```

[Git resolution](git-sources.md) checks transport, repository access and ref existence. The [lockfile](lockfile.md) records the request and commit. [Transitive requirements](transitive-dependencies.md) further restrict selected packages.

## Editing dependencies

- `depbolt add <name> --git <repository> (--tag | --branch | --commit) <reference>` or `depbolt add <name> --path <directory>` creates the dependencies table if necessary and rejects existing names.
- `depbolt remove <name>` removes simple or qualified names. Missing entries return 1. An explicit table may remain empty.

Both commands lock the project directory, reread and validate the manifest, apply and validate the change, then atomically replace the manifest from a temporary file in the same directory. Failures before replacement preserve the original. Comments on unchanged entries survive. Neither command needs Git or network access or changes the lockfile.

## Project discovery

Walk from the canonical absolute working directory up to filesystem root. The first `depbolt.toml` determines the root. Stop there even on invalid, unreadable or nonregular files and report the path. If absent throughout, report the starting directory.

## Creating and initializing projects

`depbolt new <name>` creates a directory under the current directory using a simple package name. Any existing destination entry fails. The template supplies `depbolt.toml` at version `0.1.0`, `src/main.cpp` and a native `CMakeLists.txt` with target `app` and CTest `app_starts`.

`depbolt init [<name>]` uses the current directory and defaults to its name. Apply the same naming rules. Reject an existing manifest, symlinks or conflicting template path types. Require a directory if `src` exists. Preserve regular main and CMake files, create missing files and attempt to remove only newly created entries on failure.

Success returns 0, execution errors 1 and invalid invocations including invalid names 2. Run `cargo test --locked --test project` from the repository root.

## Registry overrides

Each optional `[[overrides]]` table requires string `name` and fork alias `registry`. String `from` identifies the original alias. Qualified names may omit it to select the [compiled default](registry.md#compiled-default-registry). Both sources must fit the name format. Configure every explicit alias locally.

```toml
[[overrides]]
name = "image-codec"
from = "local"
registry = "hotfix"
```

Only the project being resolved can redirect requirements. Before selection replace every direct and transitive request matching canonical index and name, preserving version and feature constraints. The fork's dependencies inherit its index. Missing or incompatible forks fail without fallback. Leave unrelated origins, names, Git and path edges unchanged. Reject duplicate origins, self-references and redirect chains for a package even through aliases. Distinct effective sources for one resulting name still conflict.

## Distribution and local development

Use one manifest for development and release. `depbolt package` requires a qualified library name, string `package.description` and `package.license` per [release metadata](registry.md#release-metadata) and a nonempty string array `distribution.include` for [archive selection](registry.md#source-archives-and-checksums). Optional `package.repository` and `package.homepage` are public HTTPS strings. Releases contain only qualified registry requirements inheriting the publishing registry unless a canonical external HTTPS URL is given. Configure external URLs in the consuming root. Local aliases, adapters and manifest overrides prevent packaging. Packaging strips development profiles and test dependencies.

The invoking project's `.depbolt/config.toml` may map qualified names under `overrides` to `{ path = "../core" }` or `{ git = "../core", commit = "…" }` with a full commit ID. Resolve paths from the project root. Replace only implicit default registry requests from the root and local path packages. Reject simultaneous registry redirection for that name. Ignore dependency configuration files. Require a matching manifest name and compatible version. Enforce Git transport limits and fail without registry fallback.
