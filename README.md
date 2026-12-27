# depbolt

> [!WARNING]
> **depbolt 1.0.0-beta.3.1 is experimental. Use at your own risk.**
> Commands and file formats may change. We discourage production use.
> [Read about current limitations and safe usage](docs/book/getting-started/experimental.md).

depbolt is a package and build manager for C++20 projects on Linux. It resolves dependencies, records exact sources in a lockfile and builds applications and libraries with CMake and Ninja.

[Handbook](docs/book/README.md) · [Roadmap](docs/book/roadmap.md) · [Package catalog](https://depbolt.dev/packages/) · [CLI reference](docs/book/reference/cli.md)

## Install from source

On Linux x86_64, install Rust 1.90 or later, Git, CMake 3.20 or later, Ninja 1.11 or later and either GCC 13+ or Clang 18+. You need both the C and C++ compilers and a C++20 standard library. Building packages from a Zot registry also requires [Bubblewrap](docs/book/dependencies/registries.md#build-from-zot).

From the repository root, run

```sh
cargo install --locked --path .
depbolt --help
```

[Using depbolt in your organization](docs/book/getting-started/organization.md) covers hosting Zot, choosing a default registry at compile time and onboarding developers and CI.

## Build your first project

```sh
depbolt new hello
cd hello
depbolt run
depbolt test
depbolt install --release --prefix ./dist
./dist/bin/app
```

Use `depbolt init` in an existing project. Edit `depbolt.toml` to declare dependencies and commit `depbolt.lock` to share the resolved versions and sources.

## Work with dependencies

- [Browse signed source packages](docs/book/dependencies/registries.md) or use [Git](docs/book/dependencies/git.md) and [local directories](docs/book/dependencies/local.md).
- Integrate header-only libraries and [static or shared libraries](docs/book/building-projects/linkage.md). Use a [package adapter](docs/book/advanced-usage/package-adapters.md) for a project without a depbolt manifest.
- Select [features](docs/book/advanced-usage/features.md), reuse [cached artifacts](docs/book/advanced-usage/caching.md) and build offline once all required sources are available.
- [Build and test a library](docs/book/reference/manifest.md#build-and-test-a-library) and use it locally in a [workspace](docs/book/advanced-usage/workspaces.md#use-local-members) before publishing.

Review third-party build scripts before enabling `--allow-package-builds`. See the [trust model](docs/book/dependencies/trust.md) for the scope of signature verification and build isolation.

## Development

Run `cargo build --locked` to build `target/debug/depbolt` and `cargo test --locked` to run the default test suite. See the [development guide](docs/development.md) for integration tests and [technical specifications](docs/spec/) for format and behavior contracts.

### Rust formatting

Run `cargo fmt --all` before staging Rust changes. To check formatting on every commit, enable the repository hook with `git config --local core.hooksPath .githooks`.

## Security

[Report suspected vulnerabilities privately](SECURITY.md). Keep sensitive details out of public issues.

## License

depbolt is available under the [MIT License](LICENSE). Third-party dependencies and packages retain their own licenses. See [Third-party licenses](docs/development.md#third-party-licenses) for details.
