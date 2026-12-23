# Linux toolchain detection

The [managed build](build.md) uses locally installed tools. Minimum versions establish the supported C++20 baseline. Individual features still depend on the installation.

| Tools | Minimum | Version probe |
|---|---|---|
| `gcc`, `g++` | 13.0.0 | `-v`, stderr line starting with `gcc version ` |
| `clang`, `clang++` | 18.0.0 | `--version`, stdout field following `clang version `, distribution prefixes allowed |
| `cmake` | 3.20.0 | `--version`, stdout line starting with `cmake version ` |
| `ninja` | 1.11.0 | `--version`, entire trimmed stdout |

## Selection and validation

`build`, `run`, `test` and `install` accept one `--compiler gcc` (default) or `--compiler clang`. Missing values, unknown choices or repeated options return 2. The selection applies to every CMake invocation and workspace member. No fallback or manifest or lockfile changes occur.

1. Require `PATH`. Search in order relative to the working directory for relative entries. Empty entries denote the current directory.
2. Keep the absolute path of the first executable regular file for each tool, preserving valid symlink names.
3. Probe directly without a shell under `LC_ALL=C`. Require status 0 and a SemVer version with major, minor and patch meeting the minimum. For GCC and CMake read the first whitespace-delimited field after the prefix.
4. Run the C++ driver with `-std=c++20 -dM -E -x c++ -include version /dev/null`. Identify default headers via `_GLIBCXX_RELEASE` and `__GLIBCXX__` (date) for libstdc++ or `_LIBCPP_VERSION` for libc++. Reject missing or unknown results. This probe cannot identify runtime libraries or verify ABI compatibility.
5. `Toolchain::detect_for(Compiler)` returns family, standard library and absolute paths with parsed versions. `Toolchain::detect()` selects GCC. Report the selection on stderr. Libraries receive `CMAKE_C_COMPILER` and `CMAKE_CXX_COMPILER`, generated applications only the latter. Both drivers must independently qualify within the selected family. `CC` does not select the C driver. Zot requires both under `/usr`. The [compatibility ID](binary-compatibility.md) is optional.

Missing tools, failed probes, malformed output and old versions report tool or path and cause. Detection stops on failure of the first candidate. It reads no project sources and runs no build steps.

## Verification

Run `cargo test --locked toolchain::tests` for simulated tools and errors. With all four tools on `PATH`, `cargo test --locked toolchain::tests::installed_toolchain -- --ignored --nocapture` reports paths and versions. With both families installed, `cargo test --locked --test build compiler_selection -- --ignored` switches from GCC to Clang and back. Both applications must survive and report their respective library compiler.
