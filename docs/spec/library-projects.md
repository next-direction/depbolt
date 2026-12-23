# Library projects

Manifest schema 1 adds `build.kind = "library"` for C++20 packages with
regular `include/` and `src/` directories. At least one public file and
one recursive `src/**/*.cpp` are required for distribution. Optional
`linkage` follows the cmake-library rules. The first declared mode is
used for standalone builds. A dependency uses the consumer's choice.
Adapters cannot select this kind. Older clients reject the new kind.

Generate an out-of-tree CMake project. Use package name `depbolt_` plus
the package identity with slash replaced by underscore, and export
`<package>::<package>`. Install the headers, library and Config export
into a private prefix. Link the resolved compiled dependency targets
and expose the public headers. Never execute a checkout CMakeLists.txt
for this kind. Apply the usual compiled dependency permission, profile,
isolation and cache checks. Use a distinct recipe identity.

Standalone and workspace build and test accept library, header-only and
cmake-library projects. Build an existing cmake-library through its own
CMake project with explicit package build permission. Keep the executable
requirement for run and install. Use the same offline lock checks as apps.
Validate the exported target through a generated consumer. Header-only
builds validate the include directory. Report the resulting prefix or
header directory. Tests additionally compile each direct tests/*.cpp as
a separate executable with its own main, using the public interface and
resolved dependencies. Run with CTest. Missing tests and any build or test
failure return status 1. Never run dependency tests. Workspace ordering,
independent lockfiles and explicit dependency selection remain unchanged.

## Test dependencies

Schema 1 accepts an optional top-level `[dev-dependencies]` table on
library, cmake-library and header-only projects. Use the same source
syntax as dependencies, without adapters, optional, feature or linkage modifiers. Use aliases for explicit registries.
A name cannot also be a normal requirement on any platform. Only the
invoking root adds these edges to update, fetch, tree and lock checks.
One lock covers both sets with the existing version and feature rules.
The manifest determines scope. Normal builds traverse only normal edges.
Test builds additionally prepare the test closure under the same trust,
isolation and build permission rules. Only test consumers link the extra
inputs. Shared dependencies are built once. A test runner may supply main.
Remove the table from both the release metadata and archived manifest.
Keep original manifest bytes for packages without this table.
