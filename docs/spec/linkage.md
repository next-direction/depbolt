# Linux linkage

Schema 1 manifests and local indexes describe library variants. Lockfile schema 5 introduced explicit shared requests.

- Path, Git and registry dependency tables, including index dependencies, accept `linkage = "static"` (default) or `"shared"`. Shorthand is static.
- For `library` and `cmake-library`, `build.linkage` (or `adapters.<name>.linkage` for CMake adapters) lists supported variants as a nonempty array of unique strings, default `["static"]`. Header-only packages require no linkage and reject shared requests.
- All active consumers must agree. The index supplies requirements and the selected package manifest or adapter confirms support. Conflicts or missing support fail before writing the lock.
- Direct and transitive consumer `requests` record `linkage = "shared"`. Absence means static, including in older locks. Changes require an update. Locked builds recheck requests and support.
- Set `BUILD_SHARED_LIBS` per package and enable position-independent code for mixed builds. Require imported `STATIC_LIBRARY` or `SHARED_LIBRARY` as selected. Shared targets must export an installed library in their own prefix with a usable SONAME.
- The application uses `$ORIGIN/../lib` and shared libraries use `$ORIGIN` to find dependencies. Store exports by SONAME in `work/lib` and then `<prefix>/lib`. Reject collisions. Publish libraries before the executable without replacing existing entries. On failure try to remove newly published files.
- Keep the prefix together when moving it. Building CMake packages requires `--allow-package-builds`.

## Portable Linux application

Use a fresh empty prefix for `depbolt install --release`. Transfer the directory or a tar.gz containing relative entries. Preserve `bin/<target>` (default `bin/app`), any `lib/<SONAME>` files and executable permissions when extracting into an empty destination. Run `<destination>/bin/<target>` directly without a build tree, depbolt, compiler or manual library path.

The [portability check](../development.md#portable-linux-application) builds on Ubuntu 24.04 with GCC 13 and runs on a compatible Debian 13 Linux x86_64 runtime. The destination supplies the ELF loader, glibc, libm, libgcc_s and libstdc++ with compatible symbol versions. Missing libraries or symbols may prevent startup. Authors must account for CPU requirements, other system dependencies, plugins, data and redistribution rights. depbolt copies exported package libraries only. It derives no general minimum platform version. The transport archive is unsigned.
