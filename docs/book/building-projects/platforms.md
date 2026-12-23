# Platform-specific Configuration

By default the application includes all `.cpp` files under `src/`. Assign files to targets in `depbolt.toml` to compile them only on matching systems.

```toml
[target.linux.dependencies]
linux-utils = { path = "../linux-utils" }

[target.linux-x86_64]
sources = ["src/optimized.cpp"]

[target.linux-aarch64]
sources = ["src/arm.cpp"]
```

Linux x86_64 uses `linux-utils` and `optimized.cpp`. The inactive `arm.cpp` file may be absent. An unlisted `src/main.cpp` is compiled on either architecture. The conditions select sources for the native machine. They do not configure a cross-compiler.

Use the usual `registry` and `version` fields for registry dependencies. Run `depbolt update` when the active dependency graph changes. For source changes alone, run `depbolt build`.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Features](../advanced-usage/features.md)
