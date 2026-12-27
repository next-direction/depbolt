# Installation

Use Linux x86_64 with Git, Rust 1.90 or later (including Cargo), CMake 3.20+, Ninja 1.11+ and a C++20 standard library. Install both drivers from one family, either GCC 13+ (`gcc` and `g++`) or Clang 18+ (`clang` and `clang++`). The examples use GCC unless stated otherwise.

[Builds with Zot dependencies](../dependencies/registries.md#build-from-zot) also require Bubblewrap. Fetching packages alone works without it.
The central root is built in. For other Zot registries, [import your registry root](../dependencies/trust.md#application-maintainers-and-build-ci).
Publishers also need OpenSSH client tools and an agent for [signing](../dependencies/trust.md#set-up-signing).

## Get depbolt

The [1.0.0-beta.3.1 release](https://github.com/next-direction/depbolt/releases/tag/v1.0.0-beta.3.1) ships as source code. Choose one of the two options below. Both give you the same version.

### Download the source archive

Save the [source archive (.tar.gz)](https://github.com/next-direction/depbolt/archive/refs/tags/v1.0.0-beta.3.1.tar.gz) and open a terminal in your download directory. Extract it and enter the source directory.

```sh
tar -xzf depbolt-1.0.0-beta.3.1.tar.gz
cd depbolt-1.0.0-beta.3.1
```

### Clone the release with Git

To use the [GitHub repository](https://github.com/next-direction/depbolt), run the following in a directory where you want to keep the source. Git needs SHA-256 repository support. The detached HEAD message is expected when checking out a release tag.

```sh
git clone --branch v1.0.0-beta.3.1 --depth 1 https://github.com/next-direction/depbolt.git
cd depbolt
```

## Build and install

From the source directory you entered above, run

```sh
cargo install --locked --path .
depbolt --version
```

For this checkout, expect `depbolt 1.0.0-beta.3.1`. If you see another version, run `command -v depbolt` to check which executable your shell found.

Cargo installs the executable in its binary directory, usually `$HOME/.cargo/bin`. Add that directory to `PATH` if the shell cannot find depbolt. Cargo needs network access to fetch missing Rust dependencies. With a populated Cargo cache, add `--offline` to the installation command.

For a local development build, run `cargo build --locked` and use `target/debug/depbolt` directly. The following chapters assume that `depbolt` is on your `PATH`.

## Choose a default registry

Setting up a team? Follow [Using depbolt in your organization](organization.md) for registry hosting, signing and CLI distribution.

A standard build uses `https://registry.depbolt.dev/depbolt`. To make your team's Zot registry the default, set `DEPBOLT_DEFAULT_REGISTRY` when compiling depbolt. From a trusted checkout, run

```sh
DEPBOLT_DEFAULT_REGISTRY=https://packages.example.org/team cargo install --locked --path .
depbolt --help
```

Check the **Default registry** line before logging in or publishing. Use a canonical HTTPS URL with the repository prefix. Omit credentials, a trailing slash, query parameters and fragments. An empty or invalid value fails the build. Changing the environment after installation has no effect. Rebuild without the variable to restore the public default.

The URL selects the server. Your administrator must also provide the public `roots.json` through a trusted channel. [Verify the file](../dependencies/trust.md#other-registries) before running these commands as each user or CI account. Run the first command only once per registry.

```sh
depbolt trust init roots.json
depbolt trust update
depbolt trust status
```

The registry must allow anonymous reads. The built-in public root works only for the public URL. A missing package or trust failure stops the operation without trying another registry.

The default applies to direct dependencies without a registry, registry commands including login and publish, and the catalog exporter. Explicit [registry selections](../dependencies/registries.md#remote-registries) and `--registry` still work. A locked package keeps its recorded source. If you switch builds and the default differs, check the intended registry before running `depbolt update` and reviewing the lockfile diff.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Your First Project](first-project.md)
