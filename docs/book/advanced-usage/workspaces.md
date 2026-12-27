# Workspaces

Group applications and [libraries](../reference/manifest.md#build-and-test-a-library) by creating `depbolt-workspace.toml` in a common parent directory without its own package manifest.

```toml
members = ["packages/core", "apps/cli", "apps/server"]
```

Membership groups commands. Declare dependencies explicitly. By default, registry requirements still use the registry.

From that directory, run `depbolt update`, `depbolt build` or `depbolt test`. Each command visits members in order and stops at the first failure. Earlier successful updates remain in place. Each project keeps its manifest, registry configuration and lockfile, so members can use different versions of a dependency.

From `apps/cli`, only the CLI project runs. It can still use shared [profiles](../building-projects/profiles.md) defined below the members list in the nearest parent workspace. Only listed members inherit these profiles.

Members can independently define a local profile with the same name and different flags. To replace a shared profile, set `override-workspace = true` in the member’s profile alongside `inherits`. This replaces both flag lists, so a member can use a different sanitizer without combining incompatible flags. Accidental duplicates fail. Workspace builds and tests check profile selection for every member before starting. If you copy a project out, its local profiles remain available. Requesting a missing shared profile fails.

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

Alternatively, from `packages/memory`, run `depbolt add example/core --version "^0.1.0"` to write the same requirement and update the member lockfile. This can update other dependencies too. Append `--offline` to retain existing verified Zot selections when adding a local member. If resolution fails, depbolt restores the manifest unless another edit intervened.

After a manual edit, run `depbolt update` at the root and inspect `depbolt tree` in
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

## Approve a workspace member

Compiled dependencies need permission even on a cache hit. After reviewing
the workspace and the source of `example/core`, you can approve that one
member for repeated builds. From the workspace root, run

```sh
depbolt permissions grant example/core
depbolt permissions list
depbolt build --locked --offline
```

The grant covers future edits at the same workspace path, member path
and package name. Review changes before rebuilding. Moving a project
requires a new grant. To withdraw approval, run
`depbolt permissions revoke example/core` at the original workspace root.

Grants live in your private `$XDG_CONFIG_HOME/depbolt/build-grants.json`
or `~/.config/depbolt/build-grants.json`. Keep that directory outside the
checkout. Git, registry and external path dependencies receive no permission
from this grant. If your tests compile Catch2, review all dependencies before
passing `--allow-package-builds` for that invocation. This wider flag covers
every compiled package in the graph.

## Editor setup

For a library using [Catch2](../reference/manifest.md#test-dependencies),
fetch the reviewed locked sources first. From the member directory run

```sh
depbolt test --locked --offline --allow-package-builds --export-compile-commands
```

Point your editor at the printed `compile_commands.json`. For GCC Debug
the member-relative path is `.depbolt/build/debug/editor/compile_commands.json`.
For clangd, pass the containing directory to `--compile-commands-dir`.
For VS Code C/C++, set `compileCommands` to the file path in the applicable
configuration. Each workspace member has its own export.

The export includes per-source compiler settings and snapshots of dependency
headers, including generated headers installed under `include/`. Test tools
are visible to test files only. Use `build --export-compile-commands` for
a production-only export. Repeat the export after dependency, source or
profile changes. The next successful export replaces the previous one for
that profile. `depbolt clean` removes it. Only load compilation databases
from reviewed projects and packages. Editor tools run on the host.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Package Adapters](package-adapters.md)
