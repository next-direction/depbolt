# Manifest Format

Place `depbolt.toml` at the project root. A minimal application uses schema version 1.

```toml
schema-version = 1

[package]
name = "hello"
version = "0.1.0"

[build]
kind = "executable"
cpp-standard = 20
```

Start names with a lowercase ASCII letter. Use lowercase letters, digits and single hyphens between groups. Supply a concrete semantic version. Unknown keys and missing required fields fail validation.

| Build kind | Additional fields |
|---|---|
| `executable` | Optional `target` defaults to `app`. |
| `header-only` | Required `include-dir` points to public headers. |
| `cmake-library` | Required `cmake-package` and exported `target`. Optional boolean `cmake-options` and supported `linkage` list, defaulting to static. |

## Optional tables

- `[dependencies]` maps names to a path, Git reference or registry requirement. See [Local Dependencies](../dependencies/local.md), [Git Dependencies](../dependencies/git.md) and [Registries](../dependencies/registries.md).
- `[features.<name>]` defines [library features](../advanced-usage/features.md).
- `[profile.<name>]` defines [compiler and linker flags](../building-projects/profiles.md).
- `[target.<platform>]` selects [sources and dependencies](../building-projects/platforms.md).
- `[adapters.<name>]` describes [external packages](../advanced-usage/package-adapters.md). The `cmake-interface` kind is available only here.

## Package a library

Keep release metadata and build settings in the same `depbolt.toml`.
For example, a header-only library with public headers in `include/` and
a license file in its root can use the following manifest.

```toml
schema-version = 1

[package]
name = "acme/image-codec"
version = "1.2.0"
description = "C++20 image decoding helpers"
repository = "https://git.example.org/acme/image-codec"
homepage = "https://example.org/image-codec"
license = "MIT"

[build]
kind = "header-only"
cpp-standard = 20
include-dir = "include"

[distribution]
include = ["LICENSE", "include/"]
```

Use a qualified library name, a one-line description and an SPDX expression.
Include the license text in `LICENSE` when using a custom LicenseRef.

Both links are optional. Use `repository` for the upstream source code and
`homepage` for the project website. Both become public when you publish.
Use absolute HTTPS URLs without credentials, query strings, fragments,
backslashes, whitespace or control characters. Keep private information
out of the path too. depbolt displays the links without following them.
The package still comes from the registry.

List individual files or directories ending in `/`. Directories are recursive.
Include `CMakeLists.txt` for a CMake library. depbolt adds `depbolt.toml`
automatically. Missing files, links, empty directories, duplicate paths and
reserved paths such as `.git/`, `.depbolt/` and `build/` fail validation.
Review all files in the preview, including untracked files.

```sh
depbolt package --dry-run
depbolt package
```

Both commands validate the metadata, create a reproducible archive and
check it by extracting into a private temporary directory. The preview
shows requirements, file sizes and the SHA-256 digest. The second command
also writes `.depbolt/packages/acme/image-codec-1.2.0.tar.gz`.
Neither command uploads files or executes build scripts.

Use qualified registry dependencies for all platforms. A published dependency
without a registry inherits the publishing registry. For another registry
use its canonical HTTPS URL and configure that URL in the consuming project.
Local aliases, Git or path requirements, profiles, adapters and manifest
overrides prevent packaging. Use [development overrides](configuration.md#development-overrides)
for local work. The lockfile and local settings stay outside the archive.

## Package author checklist

Use this checklist for each new version. The package author prepares and
tests the archive. The publisher signs the reviewed release. One person can
do both jobs. Installing a dependency requires neither role.

### 1. Identify the source

- [ ] Choose a vendor and an unused package version. Record the upstream tag,
      resolved commit and SHA-256 of the downloaded source in your review.
      Check the source against an independently obtained release or Git tree.
      Investigate a changed checksum before updating a recipe.
- [ ] Read the license and third-party notices for the files you ship.
      Retain required notices, attribution and license texts. Make sure the
      SPDX expression describes the distributed files.
- [ ] Review the build scripts before running them. Check for network access,
      bundled dependencies and install steps that write outside the prefix.
      Run native builds in a disposable environment without credentials.

### 2. Define what consumers use

For a header-only package, follow [the manifest example](#package-a-library).
The include directory is the parent of the path in the consumer's include
directive. For example, a consumer using `<nlohmann/json.hpp>` needs
`single_include` when the file is `single_include/nlohmann/json.hpp`.

For a compiled library, install the upstream project into an empty prefix.
Inspect the installed CMake configuration and exported targets. For example,
the following excerpt describes spdlog built with external fmt.

```toml
[build]
kind = "cmake-library"
cpp-standard = 20
cmake-package = "spdlog"
target = "spdlog::spdlog"

[build.cmake-options]
SPDLOG_BUILD_EXAMPLE = false
SPDLOG_BUILD_TESTS = false
SPDLOG_INSTALL = true
SPDLOG_FMT_EXTERNAL = true

[dependencies]
"depbolt/fmt" = "^11.2.0"
```

- [ ] Set `cmake-package` to the name used by `find_package` in config mode.
      Set `target` to the imported target linked by a separate consumer.
      Check its type against each advertised [linkage](../building-projects/linkage.md).
      An in-tree alias alone will fail after installation.
- [ ] List every required dependency. Here the CMake switch tells spdlog to
      use external fmt. The dependency tells depbolt where to get it. Verify
      that a consumer declaring only spdlog can format and write a message.
- [ ] Include the install rules, CMake templates and any files read during
      configuration. Omit build output, credentials and unrelated sources.
      A missing README can break configuration if CPack reads it.

### 3. Test the archive

- [ ] Run `depbolt package --dry-run` and inspect the complete file list.
      Run `depbolt package` twice from the same inputs. Compare the printed
      SHA-256 values with the preview. This digest identifies the packaged
      archive, which includes your manifest and the selected files.
- [ ] Unpack that archive in a clean directory. Build and install it, then
      compile a separate C++20 consumer against the installed target or
      public headers. Exercise a real operation and verify its result.
      Keep the original checkout and system copies of the library out of
      the search path.
- [ ] Publish to a disposable test registry with a test key. Use a fresh
      consumer that points to that registry and trusts its test root.
      Follow [the registry setup](../dependencies/registries.md#remote-registries).
      From the consumer directory, run the following commands.

```sh
depbolt update
depbolt tree
depbolt fetch
depbolt test --locked --offline --allow-package-builds
```

Check the origins, transitive versions and archive digests in `depbolt.lock`.
Repeat the test in a clean project directory with the same lockfile, populated
cache and valid trust state after stopping the test registry. The tests must
pass without changing the lockfile. A missing file usually points to the
distribution list. A missing imported target points to the install rules
or the target name.

### 4. Release and verify

- [ ] Give the publisher the reviewed archive digest and test results.
      From the unpacked release, repeat the preview and compare its digest.
      Check the destination, account and [authorized signing key](../dependencies/trust.md#set-up-signing).
      Follow [the publishing steps](../dependencies/trust.md#publish-interactively-or-in-ci)
      only after approval. Keep the verified production manifest digest.
- [ ] From a fresh client, run `depbolt info vendor/package` with the actual
      package name and repeat the consumer checks against production. The
      archive digest must match the reviewed bytes. The manifest digest
      identifies the signed release in that registry and can differ from
      the test registry's digest.
- [ ] If an upload stops midway, inspect each version before retrying.
      A successful release remains published even if the next one fails.
      Corrections to published files require a new version.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Configuration](configuration.md)
