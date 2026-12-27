# CLI Commands

Run `depbolt --help` for the full syntax and [compiled default registry](../getting-started/installation.md#choose-a-default-registry). Run `depbolt --version` for the installed version.

| Command after `depbolt` | Purpose |
|---|---|
| `new <name>` | Create an application in a new directory. |
| `init [<name>]` | Initialize the current directory. |
| `add <vendor/name> --version <requirement> [--offline]` | Add a registry requirement and update the lockfile. Offline mode retains locked Zot releases. |
| `update --incremental --offline` | Resolve local changes using only cached, verified Zot selections from the lockfile. |
| `add <name> --path <directory>` | Add a local dependency. |
| `add <name> --git <repository> --tag <tag>` | Add a Git dependency. Alternatively use `--branch` or `--commit`. |
| `remove <name>` | Remove a direct dependency. |
| `update [<name>] [--locked] [--offline]` | Resolve all dependencies or target one package. |
| `trust keys` | List Ed25519 public keys in the SSH agent in [policy format](../dependencies/trust.md#set-up-signing). |
| `trust init <roots> [--registry <url>]` | [Pin a custom root](../dependencies/trust.md#other-registries) once. The central root is built in. |
| `trust update [--registry <url>]` | Retrieve and verify the signed vendor list. |
| `trust status [--registry <url>]` | Verify local trust metadata offline and display the keys. |
| `search <query> [--registry <url>]` | [Find packages](../dependencies/registries.md#inspect-a-registry) by name. |
| `info <vendor/package> [--registry <url>]` | List release status and inspect the latest available release. |
| `package [--dry-run]` | Preview or write a [library source archive](manifest.md#package-a-library). |
| `login --username <user> --password-stdin [--registry <url>]` | Store a [publisher credential](../dependencies/registries.md#publish-a-library) in Linux Secret Service. |
| `logout --username <user> [--registry <url>]` | Remove the matching unlocked credential locally. |
| `publish --username <user> [--signing-key <hex>] [--password-stdin] [--registry <url>]` | Validate, sign and upload the current library to Zot. |
| `fetch [--offline]` | Obtain and verify [locked sources](../dependencies/registries.md#fetch-locked-sources) for one project. |
| `tree` | Display the [locked graph](../dependencies/lockfiles.md#inspect-the-graph). |
| `build` | Build an application or [library](manifest.md#build-and-test-a-library). |
| `run -- <arguments>` | Build and pass arguments to the executable. Use `run` alone for no arguments. |
| `test` | Build and run CTest. |
| `install --prefix ./dist` | Install the executable and required shared libraries. |
| `clean` | Remove project builds for all profiles. |
| `permissions grant <vendor/name>` | Approve a reviewed member from its workspace root. |
| `permissions list` | Show personal grants across workspaces. |
| `permissions revoke <vendor/name>` | Withdraw approval from the original workspace root. |
| `cache stats` | Show shared artifact usage. |
| `cache clean` | Clear shared artifacts for all projects. |

Build, run, test and install accept `--compiler gcc` or `--compiler clang`, one of `--release` or `--profile <name>`, and `--allow-package-builds`. Put flags before the argument separator. [Locked and offline behavior](../dependencies/lockfiles.md) is already enabled for these four commands.

Build and test also accept [`--export-compile-commands`](../advanced-usage/workspaces.md#editor-setup).

## Exit codes

Successful commands return 0. Execution errors return 1 and invalid invocations return 2. After a successful build, `run` forwards the application's exit status.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Manifest Format](manifest.md)
