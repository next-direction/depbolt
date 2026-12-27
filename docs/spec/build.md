# Managed application builds

## Inputs and outputs

`depbolt build` uses [project discovery](manifest.md#project-discovery). This section covers C++20 executables. See [library projects](library-projects.md) for library roots. Build configuration comes from the manifest and source conventions. An existing root `CMakeLists.txt` remains independent and untouched.

| Input | Requirements |
|---|---|
| Sources | Regular `src/` directory with at least one `.cpp` file. Discover recursively without following directory symlinks. Use optional `include/` and [target selection](targets.md). |
| Dependencies | Direct and transitive headers or [CMake libraries](cmake-library.md) with a manifest or [adapter](package-adapters.md). External adapters also support `cmake-interface`. |
| Lockfile | Required with dependencies. If present, must be valid and current. |
| Cache | Dependencies require a cache root and [offline source access](build-sources.md). Run `depbolt fetch` for missing cached sources or `depbolt update` for a missing or stale lock. |
| Tools | [GCC or Clang, CMake and Ninja](toolchain.md) on `PATH` |

`build`, `run`, `test` and `install` accept `--compiler gcc` (default) or `--compiler clang`, a profile selection, `--allow-package-builds`, `--locked` and `--offline`. Options may appear once each in any order before any argument separator. Unknown or repeated options and unexpected arguments return 2. Locking and offline resolution already apply to package management. [Build isolation](#linux-isolation-for-zot) depends on the active graph.

| Path below project root | Use |
|---|---|
| `.depbolt/config.toml` | Optional [project configuration](manifest.md#registry-dependencies) |
| `.depbolt/.owner` | Ownership marker containing `depbolt-build-v1` followed by LF |
| `.depbolt/build/<profile>/configure/CMakeLists.txt` | Generated project |
| `.depbolt/build/<profile>/sources/` | Temporary Git trees |
| `.depbolt/build/<profile>/libraries-*/` | Temporary package build and install directories |
| `.depbolt/build/<profile>/work/` | CMake binary tree, Ninja rules and objects |
| `.depbolt/build/<profile>/work/bin/<target>` | Local executable |

These are GCC paths. Clang adds `clang/` before the profile. Versions within one family share directories.

## Build profiles

The default `debug` uses CMake Debug. `--release` selects `release` and CMake Release. Use `--profile <name>` for built-in or [custom profiles](profiles.md). The selected configuration applies to the application and all compiled dependencies. CMake and the toolchain supply base flags. Profiles share lock and source cache but have separate build trees.

## Procedure

1. Locate and lock the project directory. Validate the manifest, executable kind and any lockfile under the lock.
2. Detect tools and validate `src/`. Create managed directories. Existing `.depbolt` must have the correct marker, be empty or contain only a regular `config.toml`. Reject symlinks and type conflicts at managed directories and the generated CMake file.
3. Prepare all locked sources offline. Check package metadata, adapter consistency, header include directories, regular library `CMakeLists.txt` files and unique Config and target names before running CMake. `build` authorizes application code including headers. `--allow-package-builds` authorizes CMake scripts and installation for all locked packages in this invocation. Alternatively, a [personal workspace grant](workspaces.md#personal-build-grants) can authorize a matching path member. Verify permission before build or reuse.
4. Report isolation mode. Process libraries in dependency order using [verified caches and stable paths](artifact-cache.md#stable-build-paths) where eligible or fresh private build and installation directories.
5. Atomically replace the generated CMake file. Use `project`, `add_executable`, C++20 without extensions and separate variables for root and alphabetical header package include paths. Load installed Config packages in dependency order and link targets in reverse order.
6. Configure separate source and binary trees using Ninja, validated tool paths and the profile's `CMAKE_BUILD_TYPE`. Run `cmake --build` for the declared target. Forward output and print the resulting application path on success.
7. Clean temporary sources, builds and prefixes even on failure. Local Ninja builds can reuse objects in the same profile. Errors return 1 with diagnostics. Partial output may survive until reconfiguration. Preserve manifest, lock and native build files.

## Run

`depbolt run` builds first and forwards everything after the first `--` verbatim.

```sh
depbolt run --allow-package-builds -- add "Buy milk"
```

On success flush build output and replace depbolt via Linux `exec`, releasing the project lock at the transition. The program inherits the original working directory, environment and standard streams. The caller observes its exit status or signal. Build or startup failure returns 1. Never launch stale output.

## Test

`depbolt test` rebuilds test registrations for CTest on each invocation. Register each immediate `tests/*.cmake` file by filename including extension. Run `cmake -DDEPBOLT_EXECUTABLE=... -P <script>` in the managed binary tree with the absolute executable path. Without scripts register `app_starts`, expecting exit 0 with no arguments. Native CMake may reuse the scripts through `add_test`. Managed tests do not generate separate test executables.

After a successful build run `cmake --build <binary-tree> --target test` with `CTEST_OUTPUT_ON_FAILURE=1` under the same lock and isolation. CTest evaluates script exit codes, summarizes results and shows failures. Return 0 on success or 1 for build or test failure.

## Clean

`depbolt clean` takes no arguments. Require a valid manifest and the project lock. No toolchain, source cache or lockfile is required.

1. If `.depbolt/` is absent or contains only a regular `config.toml`, succeed without creating files.
2. Otherwise require a real directory with valid `.owner`. Reject type conflicts or symlinks at managed directory boundaries.
3. If present, require a real `.depbolt/build/` and remove it recursively, including all profiles, temporary sources and tests. Remove internal links without following them.
4. Preserve the marker, other entries, sources, manifests, locks, native build files and shared caches. Repeating cleanup is safe after success or partial failure. Report validation or deletion errors with status 1.

## Install

`depbolt install` requires one `--prefix <directory>`. Resolve relative paths from the invocation directory. Reject empty values or leading hyphens (use `./` for such relative names).

1. Build successfully and hold the project lock through installation. Never install stale output.
2. Create the prefix if necessary using caller permissions. Require or create a regular `bin/` directory under the canonical prefix.
3. Copy the executable to a temporary file there, set mode `0755` and sync contents.
4. For [shared linkage](linkage.md), publish libraries under a regular `lib/` first. Publish `bin/<target>` last. Never replace existing files, directories or links, even under concurrent installs.
5. Print the absolute installed path and release the lock. Build failures, I/O errors or conflicts return 1. Try to roll back new files on failure. Empty directories may remain.

```sh
depbolt install --release --prefix "$HOME/.local"
```

## Verification

Run `cargo test --locked --test build -- --include-ignored` with both supported toolchains. Expect valid applications to run, moved tags to preserve locked sources, local edits to take effect and invalid inputs or compiler errors to return 1.

## Linux isolation for Zot

One active Zot dependency, even headers alone, enables Bubblewrap across the graph including application and CTest. Without Zot builds run locally without isolation. CMake permission remains mandatory.

1. Recheck all locked archives offline by digest and [extract temporarily](registry.md#local-packaging). Require the manifest to reproduce the full release. Check linkage and derive options from locked features.
2. Run configure, build, install and test processes via `/usr/bin/bwrap` in separate network, PID, mount and user namespaces with further user namespaces disabled. Start from an empty environment, fixed PATH and temporary HOME. Exclude host sockets and user directories outside declared inputs. Fail without fallback.
3. Mount `/usr`, package source, required headers and installed dependencies read-only. Expose generated application configuration, `src`, optional `include` and test inputs when applicable. Keep all inputs free of secrets. Allow writes to fresh work and installation directories, private temporary storage and virtual devices.
4. Start fresh CMake trees. Allow [local artifact reuse](artifact-cache.md) for eligible Zot packages only. Retain regular application files and runtime libraries under profile `isolated/bin` and `isolated/lib`. Tests use the temporary tree. **`run` and installed programs execute on the host without runtime isolation.**

The host, system tools, depbolt and root project are trusted. Isolation provides no resource quotas, full hermeticity or protection guarantee against kernel attacks.
