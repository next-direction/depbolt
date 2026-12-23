# Linux targets and build identity

## Target selection

Schema 1 manifests and local index entries use the native Linux platform running depbolt. Tests run on x86_64 and exercise inactive branches for the other architecture. There is no cross-compilation or target flag.

| Optional field | Type and constraints |
|---|---|
| `target` | Table keyed by `linux`, `linux-x86_64` or `linux-aarch64` |
| `target.<platform>.sources` | Unique executable source paths below `src/` ending in `.cpp`. Components use ASCII letters, digits, dots, underscores or hyphens. Reject empty components, `.` and `..`. |
| `target.<platform>.dependencies` | Same table as `dependencies` in the corresponding manifest or index entry |

Missing collections are empty. Combine global, Linux and matching architecture entries. Reject duplicate active names or paths. Validate both branches, but only active edges affect feature selection, resolution, locking and builds. Run `update` for a stale graph. In the index each version owns its `target` table. Global adapters must match active packages. CMake libraries manage their sources directly.

Discovery includes unlisted files under `src/`. Only files listed exclusively in inactive branches are excluded. Explicit active files must exist as regular files before building.

## Build identity v3

Each application and package has a SHA-256 ID. Version 3 adds the C compiler path, version and local file metadata, invalidating older cache entries.

- Hash the target, tool paths and versions, [default standard library](toolchain.md), profile name and ordered flags, base CMake configuration, C++20 recipe, effective CMake options, features, linkage, sources and direct dependency IDs. Include defined `CXXFLAGS`, `LDFLAGS`, `CPATH`, `CPLUS_INCLUDE_PATH` and `LIBRARY_PATH`.
- Use the locked Git commit or local relative names and contents excluding `.git`, `.depbolt` and `build`. Applications include selected `src` files and `include`. Record symlink targets without following directory links. Omit temporary work paths.
- Sort files and package names. Preserve flag order. Prefix field names and values individually with a little-endian 64-bit length.

Before configuring the application, atomically update `configure/build-id` in the profile directory if the ID changed. The 64 ASCII hex characters identify the planned build and can survive failure. Ninja tracks the file for compilation and linking. Identical IDs preserve timestamps. CMake rereads environment flags on every configuration. Successful builds report IDs on stderr and leave the lock intact. IDs distinguish modeled variants without proving ABI compatibility.

## Linux x86_64 checks

With Rust, GCC, CMake and Ninja run

```sh
cargo test --locked target
cargo test --locked --test build target_selection -- --ignored
cargo test --locked --test build changed_environment -- --ignored
```

These tests cover invalid conditions, index selection, inactive files, stale locks, transitive changes and environment flags.
