# depbolt · C++20 handbook

Build a Linux application, resolve its dependencies and reuse compiled libraries with one command-line tool. depbolt generates a CMake build and runs Ninja for you.

[Experimental status and safe usage](getting-started/experimental.md) · **[Start with installation](getting-started/installation.md)** · [Roadmap](roadmap.md) · [All chapters](SUMMARY.md) · [CLI reference](reference/cli.md)

## Choose a starting point

| Goal | Read |
|---|---|
| Run a program and add a library | [Your first project](getting-started/first-project.md) and [adding dependencies](getting-started/adding-dependencies.md) |
| Set up an internal registry and onboard a team | [Using depbolt in your organization](getting-started/organization.md) |
| Select versions and inspect updates | [Requirements](dependencies/version-requirements.md) and [lockfiles](dependencies/lockfiles.md) |
| Configure a build | [Profiles](building-projects/profiles.md) and [toolchains](building-projects/toolchains.md) |
| Use a third-party CMake project | [Package adapters](advanced-usage/package-adapters.md) |
| Create a library without writing CMake | [Build and test a library](reference/manifest.md#build-and-test-a-library) |
| Prepare a library archive | [Package author checklist](reference/manifest.md#package-author-checklist) and [development overrides](reference/configuration.md#development-overrides) |
| Diagnose a failed build | [Troubleshooting](troubleshooting.md) |

This handbook covers `1.0.0-beta.3.1`. Read the copy at your Git revision for matching instructions. Examples after Getting Started are independent. Merge entries into existing TOML tables instead of declaring a table twice.

> **Trust boundary** · Inspect project files and dependencies before building. Only [builds and tests with Zot dependencies](dependencies/registries.md#build-from-zot) use Bubblewrap. Applications started with `run` execute on the host.
