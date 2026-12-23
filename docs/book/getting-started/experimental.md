# Experimental status and safe usage

**Use depbolt at your own risk.** We recommend trying it in a development environment before relying on it for everyday work. We discourage production use while depbolt is experimental.

## Before you start

- Try [your first project](first-project.md) in a new directory. For an existing project, use a separate checkout and back up untracked files.
- Work as a regular user. Keep credentials and signing keys out of test environments.
- Install into a dedicated directory such as `./dist`. Check its contents before running the program.
- Review your dependencies and their build scripts before enabling `--allow-package-builds`.

## What can change?

Commands, manifest fields, lockfile formats and registry protocols may change between revisions. Record the Git revision you built and keep the matching handbook. When trying an upgrade, commit your current manifest and lockfile first. Review changes to versions, sources and digests before accepting a new [lockfile](../dependencies/lockfiles.md).

Start with [Linux x86_64 and the listed toolchain](installation.md). We test on Ubuntu, including WSL2. Other distributions and compiler combinations may behave differently.

## What runs on your machine?

A valid [registry signature](../dependencies/trust.md) identifies an authorized publisher and protects the signed contents against modification. A signed package can still contain harmful code. Review indirect dependencies too. A [minimum release age](../dependencies/trust.md#minimum-release-age) can give maintainers time to spot a compromised release.

[Builds and tests with Zot packages](../dependencies/registries.md#build-from-zot) use Bubblewrap to restrict filesystem and network access. Projects using only Git or local sources do not get that isolation. **The application started by `depbolt run` runs directly on your machine.** Use a disposable environment for unfamiliar projects.

## What if the registry is unavailable?

The public service may be interrupted and packages may be withdrawn. A lockfile records what to fetch. It does not contain the source archives. Fetch dependencies in advance and test the offline build. Even cached Zot packages require current signed trust records. If those expire, reconnect and [refresh trust](../dependencies/trust.md#application-maintainers-and-build-ci).

## Reporting problems

For ordinary bugs, include the depbolt revision, operating system, compiler version and a minimal example in a [GitHub issue](https://github.com/next-direction/depbolt/issues). Remove credentials and private paths from logs.

[Report vulnerabilities in depbolt privately on GitHub](https://github.com/next-direction/depbolt/security/advisories/new). Use the same form for suspicious packages on `registry.depbolt.dev`. Include the package name, version and digest if available. For other registries, contact the operator privately. If the form is unavailable, ask for a private reporting channel without sharing any details publicly.

depbolt is provided without warranty under the [MIT License](https://github.com/next-direction/depbolt/blob/main/LICENSE).

---

[Handbook](../README.md) · [Roadmap](../roadmap.md) · [Contents](../SUMMARY.md) · [Next · Installation](installation.md)
