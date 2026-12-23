# Workspaces

Group independent applications by creating `depbolt-workspace.toml` in a common parent directory without its own package manifest.

```toml
members = ["apps/cli", "apps/server"]
```

From that directory, run `depbolt update`, `depbolt build` or `depbolt test`. Each command visits members in order and stops at the first failure. Earlier successful updates remain in place. Each project keeps its manifest, registry configuration and lockfile, so members can use different versions of a dependency.

From `apps/cli`, only the CLI project runs. It can still use shared [profiles](../building-projects/profiles.md) defined below the members list in the nearest parent workspace. Only listed members inherit these profiles.

Members can independently define a local profile with the same name and different flags. A local definition cannot override a shared one. Workspace builds and tests check profile selection for every member before starting. If you copy a project out, its local profiles remain available. Requesting a missing shared profile fails.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Package Adapters](package-adapters.md)
