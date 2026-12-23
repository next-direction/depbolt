# Library binary compatibility

Variant diagnostics v1 and signed test packages v2 are implemented. Selection during normal builds is a draft. The tests cover controlled Linux x86_64 builds. Authors still maintain one manifest. The lockfile is unchanged.

## Diagnostics v1

After a successful isolated build, stderr reports `Compatibility ID <name>: <64 lowercase hex digits>` for each identifiable Zot variant. Missing evidence suppresses the line for that package and all dependents. These IDs trigger no downloads or reuse.

- Profile `depbolt-linux-v1` covers x86_64 Linux with glibc and libstdc++. Both drivers must report the same supported GNU/Linux target and system ld. Record compiler family, both versions, CMake, Ninja, ld version, target and sorted C and C++20 preprocessing definitions including CPU, glibc, standard library and ABI macros.
- Use an empty environment with `PATH=/usr/bin` and `LC_ALL=C`. Support Debug or Release without extra linker flags and at most one compiler flag, either `-D_GLIBCXX_USE_CXX11_ABI=0` or `-D_GLIBCXX_USE_CXX11_ABI=1`. Never forward other arguments to probes. Probe failure only suppresses identification.
- Hash with SHA-256 using [build ID v3](targets.md) field boundaries. Include tool profile, configuration and flags, recipe, sorted direct dependencies with variant IDs, linkage, features, repository, manifest and archive digests. The signed manifest binds the version. Path and Git dependencies have no variant ID.
- Local paths, inodes, working directories, profile names, dpkg state and environment values stay out of portable fields. The [local cache](artifact-cache.md) keeps its separate machine-specific key.

## Proposed selection rules

Require exact known matches for registry, package, locked version and digests, recipe version and adapter, effective options, features, linkage, recursive dependency variants including headers, target OS, architecture, CPU requirements, runtime baseline, toolchain, ABI, language standard, configuration and ordered effective flags.

For example, changing `_GLIBCXX_USE_CXX11_ABI` between 0 and 1 can change the ABI of `std::string`. Compiler versions alone cannot distinguish this. [Header detection](toolchain.md) observes defaults. Build scripts can change flags and runtime libraries can differ. The C driver is explicit for packages such as zlib.

1. Apply source signature and minimum age checks to the locked release. Binaries cannot select another version.
2. Missing candidates or insufficient local evidence permit a source build only with explicit permission. Otherwise fail with the cause.
3. Verify origin, signed metadata and contents before use. Corruption, invalid evidence or malformed data are fatal even when source builds are permitted.
4. Treat an intact different variant as a miss. Exact matches still require an authorized builder.

Cross-machine reuse remains disabled pending control of the build environment, system baseline, effective flags and public distribution. See the [native ABI check](../development.md#binary-compatibility).

## Signed test package v2

A controlled static CMake build produces three regular files in a private directory. No CLI, lockfile, cache or registry changes apply.

- `install.tar.gz` stores relative paths from the installed prefix. The fmt test preserves `include/`, `lib/libfmt.a` and `lib/cmake/fmt/` or the equivalent `lib64` layout.
- `binary.json` is a UTF-8 object up to 4 KiB with exactly the following required fields and no duplicate keys. Hex values use lowercase.
- `binary.sig` contains 64 raw Ed25519 signature bytes over `depbolt-binary-v2`, a zero byte and the exact JSON bytes. Signing happens outside the package build.

| Field | Type and meaning |
|---|---|
| `schema` | Integer 2 |
| `registry` | Canonical HTTPS URL string including prefix |
| `builder` | Ed25519 public key string, 64 hex digits |
| `manifest_digest`, `archive_digest` | Locked source digests as `sha256:` followed by 64 hex digits |
| `package`, `version` | Qualified name and exact locked version strings |
| `compatibility` | Variant ID v1 bound to source, 64 hex digits |
| `sha256` | SHA-256 of compressed archive bytes, 64 hex digits |

Given the expected variant and independently [verified policy](trust.md#builders-for-local-binary-tests), check bounded metadata, registry, freshness, vendor-specific builder and signature before reading the archive. Then verify its digest. An unsigned checksum could be replaced alongside the archive. Even CMake exports contain executable instructions.

Extract verified bytes into a fresh private directory. Apply [ustar limits](registry.md#source-archives-and-checksums) of 64 MiB gzip, 256 MiB tar, 64 MiB per file and 10,000 files. Only unique regular files with safe relative paths are allowed. Reject links and path conflicts. From a stable tree take only headers under `include/`, direct `.a` archives in exactly one of `lib/` and `lib64/` and its `cmake/` subtree. Each group must contain nonempty files. Omit other files such as path-dependent `fmt.pc` during packing and reject them in archives.

The test-only [LocalPackage](../../src/registry/distribution/binary.rs) rejects v1 and checks integrity and structure even on mismatches. `verify` returns an error on damage, `None` for intact mismatches of name, version, source digests or variant, and the temporary directory only on exact agreement. Dropping it cleans up. A signature attests the builder's statement. It cannot prove a clean build or replace source verification. The [relocation test](../development.md#binary-compatibility) uses separate CMake projects.
