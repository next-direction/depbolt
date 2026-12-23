# Roadmap

Our goal for 1.0 is a dependable way to build C++ projects from source on Linux x86_64. You should be able to check out a project, build it with the dependency versions your team tested and review exactly what changes when you upgrade.

## Current beta

**1.0.0-beta.2 · Library development in a workspace**

You can now [build and test a library](reference/manifest.md#build-and-test-a-library) as its own project. Use [test dependencies](reference/manifest.md#test-dependencies) for tools such as Catch2. They stay in your lockfile and are omitted from the published manifest. With [local workspace members](advanced-usage/workspaces.md#use-local-members), you can test changes in a dependent project before publishing a new version.

The first beta introduced the core workflow. You can [create a C++20 project](getting-started/first-project.md), add dependencies from Git, local directories or a Zot registry, and build and test with CMake and Ninja. Commit the [lockfile](dependencies/lockfiles.md) to share resolved versions and source identities. For registry packages, depbolt verifies publisher signatures and can enforce a minimum release age.

This beta is experimental. Read [Experimental status and safe usage](getting-started/experimental.md) before trying it on an existing project.

## Planned milestones

**1.0.0-beta.3 · Everyday development**

We plan to use depbolt throughout a real C++ project, from installation on a fresh machine to the first dependency upgrade. We want to verify that a library tested locally also works in a separate project after publication. We'll focus on friction when updating depbolt itself, reviewing dependency changes, building offline and installing an application.

**1.0.0-beta.4 · Compatibility and diagnostics**

When a build fails because a compiler is missing or a sandbox cannot start, the error should explain what to check next. We also plan to document which CLI commands, manifest fields, lockfile formats and registry protocols will remain compatible across upgrades, and how to migrate existing projects.

**1.0.0-rc.1 · Release candidate**

We'll freeze the feature set and test installation, upgrades and existing projects against the candidate. We'll also check how clients establish trust in a registry and recover when signed metadata expires.

**1.0.0 · First stable release**

We'll publish the supported platforms and toolchains, compatibility guarantees and upgrade instructions alongside the stable release. The goal is for teams to know which parts of their build and CI setup they can rely on across 1.x releases.

## Exploring after 1.0

These are possible directions. The versions and order may change as we learn where developers spend time waiting for builds and which platforms they use.

| Possible version | What it could enable |
|---|---|
| 1.1 | Install signed, compatible prebuilt libraries to avoid compiling them locally. |
| 1.2 | Reproduce a build environment across workstations and CI by controlling the tools and system inputs. |
| 1.3 | Reuse build results across machines through a remote cache. |
| 1.4 | Build and test on additional platforms. |

## Share feedback

[Open a GitHub issue](https://github.com/next-direction/depbolt/issues) with the workflow you tried, the result you expected and where you got stuck. For a build performance request, include the project size and build times if you can share them. [Report security concerns privately](getting-started/experimental.md#reporting-problems).

---

[Handbook](README.md) · [Contents](SUMMARY.md) · [Experimental status and safe usage](getting-started/experimental.md)
