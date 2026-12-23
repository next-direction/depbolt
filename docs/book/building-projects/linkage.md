# Static and Shared Libraries

Static linking is the default. The linker incorporates library code into the application. A shared library must also be available when the program starts. To request shared linkage, edit the application's dependency.

```toml
[dependencies]
graphics = { path = "../graphics", linkage = "shared" }
```

All consumers of a package must agree on linkage. As a library author, declare which variants you support.

```toml
[build]
kind = "cmake-library"
cpp-standard = 20
cmake-package = "Graphics"
target = "Graphics::graphics"
linkage = ["static", "shared"]
```

Use `add_library(graphics src/graphics.cpp)` so CMake honors `BUILD_SHARED_LIBS`. Install and export the target for both variants. For a third-party library, put the supported variants in its adapter. After reviewing the package sources, install into a fresh directory.

```sh
depbolt update
depbolt install --release --prefix ./dist --allow-package-builds
```

Move `dist/bin` and `dist/lib` together. The executable finds libraries relative to itself via `$ORIGIN/../lib`. The loader looks for the recorded library name, often a versioned SONAME such as `libgraphics.so.2`. A matching name alone cannot guarantee binary compatibility. Rebuild consumers after changing public data layouts.

## Ship a Linux application

From the same project directory, archive the entire fresh installation.
Extract your archive into a new directory to try it from another path.
Replace `app` in the last command if you set a custom `build.target`.

```sh
tar -C dist -czf app-linux-x86_64.tar.gz .
mkdir relocated
tar -C relocated -xzf app-linux-x86_64.tar.gz
./relocated/bin/app
```

The recipient needs neither depbolt nor a compiler. Keep the executable
bit and the relative directory structure intact. If the loader reports a
missing library, check that the corresponding file in `lib/` travelled
with the executable. Static-only projects may have no `lib/` directory.

Test on your target system before sharing. Our reference build uses GCC 13
on Ubuntu 24.04 x86_64 and runs on a Debian 13 x86_64 C++ runtime. The host
provides the dynamic loader, glibc, libm, libgcc_s and libstdc++ with
compatible symbol versions. Older runtimes and other architectures may
fail. Check any additional system libraries, plugins, data files and
redistribution requirements for your application separately. This tarball
is for delivering an application and carries no depbolt signature.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Platform-specific Configuration](platforms.md)
