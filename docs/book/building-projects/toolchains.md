# Toolchains

The default toolchain uses `gcc` for C and `g++` for C++. Select `clang` and `clang++` for one invocation with `--compiler clang`. Both drivers must be on `PATH`, even for a C++ application. A dependency may use C. depbolt sets both compiler paths for library builds, so setting `CC` will no longer select a different C compiler.

```sh
depbolt build --compiler clang
depbolt test --compiler clang --release
depbolt build --compiler gcc
```

The selection covers the application and compiled dependencies. You can also use it with `run` and `install`. depbolt reports the compiler path, version and detected standard library. Two different compilers can use the same standard library.

GCC and Clang have separate build directories, so switching requires no clean or update. If the requested compiler is missing from `PATH`, the build stops. See [Installation](../getting-started/installation.md) for minimum versions.

## Reading build identifiers

A **Build ID** identifies local inputs. The first build after upgrading to the new toolchain detection rebuilds cached libraries because the key now includes the C compiler. Your lockfile stays valid.

For supported isolated Zot builds, depbolt also prints a **Compatibility ID** for each package. This lets you compare requested variants across build directories. A change to a dependency can change the identifier of its consumers. Matching identifiers alone cannot prove that a binary is safe to use. depbolt still builds Zot packages from source.

The first version covers Linux x86_64 with glibc, libstdc++, the system linker and Debug or Release settings. It accepts an optional `-D_GLIBCXX_USE_CXX11_ABI=0` or `=1` compiler definition. Other custom flags, missing tool information or dependencies without an identifier can leave this line absent. You can continue building from source without adding any manifest fields.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Static and Shared Libraries](linkage.md)
