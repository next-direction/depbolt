# Local Dependencies

Use a path while editing a library alongside an application. From the application directory, run `depbolt add greeting --path ../greeting`. The resulting entry in `depbolt.toml` looks like this.

```toml
[dependencies]
greeting = { path = "../greeting" }
```

The path is relative to the declaring project. Keep the two directories together when moving your checkout. The package name must match its manifest. For external sources without a manifest, supply an [adapter](../advanced-usage/package-adapters.md).

Run `depbolt update` after changing dependency declarations. Source edits are live, so editing a header only requires another build. A lockfile cannot restore previous contents of a local directory.

See [Adding Dependencies](../getting-started/adding-dependencies.md) for a complete example.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Registries](registries.md)
