# Workspaces

Group applications and [libraries](../reference/manifest.md#build-and-test-a-library) by creating `depbolt-workspace.toml` in a common parent directory without its own package manifest.

```toml
members = ["packages/core", "apps/cli", "apps/server"]
```

Membership groups commands. Declare dependencies explicitly. By default, registry requirements still use the registry.

From that directory, run `depbolt update`, `depbolt build` or `depbolt test`. Each command visits members in order and stops at the first failure. Earlier successful updates remain in place. Each project keeps its manifest, registry configuration and lockfile, so members can use different versions of a dependency.

From `apps/cli`, only the CLI project runs. It can still use shared [profiles](../building-projects/profiles.md) defined below the members list in the nearest parent workspace. Only listed members inherit these profiles.

Members can independently define a local profile with the same name and different flags. A local definition cannot override a shared one. Workspace builds and tests check profile selection for every member before starting. If you copy a project out, its local profiles remain available. Requesting a missing shared profile fails.

## Use local members

To develop a library and its consumers together, set the following at
the top of `depbolt-workspace.toml` in the repository root. This option is
available starting with 1.0.0-beta.2.

```toml
members = ["packages/core", "packages/memory"]
prefer-local = true
```

If `packages/core` declares `example/core` version `0.1.0`, add this to
`packages/memory/depbolt.toml` to use it.

```toml
[dependencies]
"example/core" = "^0.1.0"
```

Run `depbolt update` at the root and inspect `depbolt tree` in
`packages/memory`. Expect `example/core (path ../core)`. The lockfile
records the relative path. Source edits take effect on the next build.
Review both projects before running `depbolt test --allow-package-builds`.
Local builds without Zot run with your user permissions.

Match qualified package names regardless of directory name or member
order. Duplicate qualified names or incompatible versions fail. Only
listed projects in the nearest workspace participate. Test dependencies
can select siblings too. Each consuming project must configure the
registries it needs, including those used by local members. An explicit
registry alias or [override](../reference/configuration.md#development-overrides)
takes priority. Dependencies inside signed releases retain their origins.

Packaging keeps the registry version requirement. Release `example/core`
first. To check the published version, set `prefer-local = false` in a
separate checkout without overrides, run `depbolt update` and inspect the
new lockfile for the registry URL and digests. A locked build cannot
switch sources automatically.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Package Adapters](package-adapters.md)
