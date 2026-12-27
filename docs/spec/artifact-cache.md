# Local artifact cache v1

On Linux, `build`, `run`, `test` and `install` can reuse CMake library installations. [Zot isolation](build.md#linux-isolation-for-zot) uses a separate build ID domain and only caches compiled Zot installations. Run the Ninja input check in Bubblewrap. Keep the cache outside the sandbox and restore to a fresh directory. Use a private cache and trusted packages. Always check build permission before reuse.

## Key and limits

The key is the [local build ID v3](targets.md). Key versions cover the C++20 recipe and adapter evaluation. Hash local tool metadata, canonical paths for path packages, dpkg state and the sorted environment except `PWD`, `OLDPWD`, `SHLVL`, `_`, `TERM` and `XDG_CACHE_HOME`. Unrelated environment or package changes may cause misses. The index stores no environment values.

If `/var/lib/dpkg/status` is missing, build locally. Missing system evidence, external search paths, unmodeled flags or links in local sources prevent reuse through dependent libraries. Header-only packages contribute to identity only.

After compilation inspect `ninja -t deps`. Missing or stale lists and paths outside package sources, build tree, supplied dependencies, `/usr/include` and `/usr/lib` prevent storage. This assumes stable sources, system-managed tools and libraries and relocatable installations. Scripts can read arbitrary files, network or time beyond Ninja's evidence. The cache offers no isolation, authentication or portability. Locks remain unchanged.

## Storage and access

Use `depbolt/artifacts-v1` beside Git caches under absolute `XDG_CACHE_HOME` or `$HOME/.cache`. Each 64-character lowercase hexadecimal directory contains `install/` and `sha256`. Bind the checksum to the key, relative paths, types, permissions, contents and relative link targets. Support relative links to files in the same directory, including SONAME links. Skip installations whose `.cmake` files reference temporary package directories.

1. Check sources, lock and permission. Hold a shared cache lock while in use and an exclusive per-key lock across validation, build and publication.
2. Copy verified installations to private work directories. Rebuild missing or damaged entries. Report `Cache hit`, `Cache miss` or `Cache bypass` on stderr.
3. After successful installation make a complete temporary copy inside the cache and publish by rename. Partial entries must never become hits.

## CLI

- `depbolt cache stats` reports entry count and logical bytes.
- `depbolt cache clean` requires exclusive access and returns 1 while busy. It preserves Git sources and projects. `depbolt clean` only cleans a project.
- Both cache commands work outside projects. Invalid arguments return 2 and filesystem errors return 1.

## Verification

Run on Ubuntu with Rust 1.90+, GCC 13+, Clang 18+, CMake 3.20+, Git and Ninja 1.11+.

```sh
cargo test --locked --lib build::cache
cargo test --locked --test cli cache_commands
cargo test --locked --test build -- --ignored
```

Check cleanup while locked, interrupted installs, invalid links, embedded paths, permission and hits for static and versioned shared libraries.

## Stable build paths

After normal source and cache checks, stage relocatable installations and Git header packages under `inputs/<package>/<content-checksum>/` per profile for Ninja. Compare the entire tree against current inputs before reuse. Identical contents retain paths and timestamps. Changes replace the previous package copy. Unsuitable installations keep temporary paths and local headers remain in place. These copies are build inputs only. Normal cache and permission checks still apply. `depbolt clean` removes them with the profile.
