# Configuration

| Location | Role |
|---|---|
| `depbolt.toml` | Project requirements and build settings |
| `depbolt.lock` | Resolved dependency graph maintained by `depbolt update` |
| `.depbolt/config.toml` | Project-specific [registry mappings](../dependencies/registries.md), [minimum release age](../dependencies/trust.md#minimum-release-age) and [development overrides](#development-overrides) |
| `depbolt-workspace.toml` | [Member directories and shared profiles](../advanced-usage/workspaces.md) |
| `.depbolt/build/` | Generated project builds, logs and private inputs |
| `$XDG_CACHE_HOME/depbolt/` | Shared local cache, normally under `$HOME/.cache/depbolt/` |

Run commands from the project root or a subdirectory. To operate on the group, run supported commands from the workspace root. After moving a checkout, check relative paths and registry mappings. You may need to populate the source cache again before building offline.

The default GCC debug build lives in `.depbolt/build/debug/`. Clang uses `.depbolt/build/clang/debug/`. Choose a compiler and profile on each invocation.

## Development overrides

Keep the published dependency in `depbolt.toml`.

```toml
[dependencies]
"acme/image-codec" = "^1.2.0"
```

To use a checkout beside your project, add this entry to the root project's
`.depbolt/config.toml`. Paths start at the project root.

```toml
[overrides."acme/image-codec"]
path = "../image-codec"
```

For a pinned checkout, replace `path` with `git = "../image-codec"` and
`commit = "..."`, using the full 40- or 64-digit commit ID. Run
`depbolt update` and inspect `depbolt tree`. The lockfile records the
effective source. Removing or changing the override requires another update.
Share the same relative layout and settings if you share that lockfile.
A path tracks live edits. Git reads the specified commit.

The replacement must declare the same qualified name and a compatible
version. This applies to default registry requests from the root and local
path packages. Only the root config is read. An override cannot redirect
a dependency inside a downloaded Zot package. Avoid combining a development
override with an explicit registry or a registry redirect for the same name.
[Packaging](manifest.md#package-a-library) always uses the original manifest.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Troubleshooting](../troubleshooting.md)
