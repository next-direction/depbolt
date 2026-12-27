# Lockfiles

The manifest describes what you want. Run `depbolt update` to write the selected dependency graph to `depbolt.lock`. Commit the lockfile with your application. A dependency-free project can build without it.

| Command | Behavior |
|---|---|
| `depbolt build --locked --offline` | Uses locked selections, cached Git sources and live local paths. Both flags are the defaults for build, run, test and install. |
| `depbolt fetch [--offline]` | Verify [locked sources](registries.md#fetch-locked-sources). Without the flag, fetch missing objects. |
| `depbolt update --locked` | Fails if resolution would change the lockfile. New releases can cause this even when a locked build succeeds. |
| `depbolt update --offline` | May update the lockfile using local sources and cached references. Cached HTTPS Git branches and tags may be stale. Zot resolution requires fresh tag lists and fails offline. |
| `depbolt update --incremental --offline` | Recompute local edges with the existing Zot releases. Each retained release needs its verified metadata, archive and valid trust data. New registry selections or incompatible versions require an online update. Failure preserves the previous lockfile. |
| `depbolt update image-codec --locked --offline` | Checks a targeted update locally without changing the lockfile. |

Offline mode governs depbolt's fetching. Only [builds and tests with Zot dependencies](registries.md#build-from-zot) use network isolation. Applications started with `run` have normal host access.

## Targeted updates

With a matching lockfile, run `depbolt update image-codec` to update one direct or transitive package. Other registry versions may change if necessary to resolve the graph. Other direct Git references remain pinned. A conflict leaves the previous lockfile intact.

## Inspect the graph

Run `depbolt tree` to see the locked graph in alphabetical order at each level.

```text
photo-editor v0.1.0
  image-codec v0.1.2
  thumbnailer v1.0.0
    image-codec v0.1.2 (*)
```

Direct [test dependencies](../reference/manifest.md#test-dependencies) carry a `[dev]` label. The marker `(*)` points to a package already expanded above. Git entries show the full commit and path entries show a project-relative path. The command checks the manifest, lockfile and registry mapping without reading package sources, cache entries or index files. Run an update to reflect changes inside path packages. An invalid or required but missing lockfile produces no tree.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Build Profiles](../building-projects/profiles.md)
