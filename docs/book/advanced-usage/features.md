# Features

A library defines a feature and its consumers request it by name. Suppose your CMake library `image-codec` has an option called `IMAGE_CODEC_PNG` that defaults to off.

## Define a feature in the library

Add this table to the library's `depbolt.toml`.

```toml
[features.png]
cmake-options = { IMAGE_CODEC_PNG = true }
```

When enabled, depbolt passes `-DIMAGE_CODEC_PNG:BOOL=ON` to CMake. The library's `CMakeLists.txt` decides which files to compile. When disabled, the feature contributes no argument and the CMake default applies.

If PNG support also needs a library called `png-lib`, use this variant instead. The path is relative to `image-codec`.

```toml
[dependencies.png-lib]
path = "../png-lib"
optional = true

[features.png]
dependencies = ["png-lib"]
cmake-options = { IMAGE_CODEC_PNG = true }
```

The optional package enters the graph only when the feature is active. To enable the feature by default, add `default = true` under `[features.png]`.

## Enable a feature in the application

Edit the dependency in the application's `depbolt.toml`.

```toml
[dependencies]
image-codec = { path = "../image-codec", features = ["png"] }
```

For a Git or registry dependency, keep its source fields and add the same `features` list. Request several names in one list. Set `default-features = false` on the dependency to skip its defaults for this consumer. depbolt combines requests, so another consumer can still enable them.

Run `depbolt update` to record the selection. Conflicting values for the same CMake option fail resolution and preserve the previous lockfile. Review package sources before running `depbolt build --allow-package-builds`. See [build isolation for Zot packages](../dependencies/registries.md#build-from-zot).

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Workspaces](workspaces.md)
