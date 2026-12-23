#!/usr/bin/env bash
set -euo pipefail

# Optional network smoke test. These exact upstream sources are approved for this test.
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
fixture=$(mktemp -d)
trap 'rm -rf -- "$fixture"' EXIT
export XDG_CACHE_HOME="$fixture/cache"

cd "$repo"
cargo build --locked
package_manager="$repo/target/debug/depbolt"

cd "$fixture"
"$package_manager" new smoke
cd smoke
"$package_manager" add json --git https://github.com/nlohmann/json.git \
    --commit 55f93686c01528224f448c19128836e7df245f72
"$package_manager" add fmt --git https://github.com/fmtlib/fmt.git \
    --commit 40626af88bd7df9a5fb80be7b25ac85b122d6c21

cat >> depbolt.toml <<'MANIFEST'

[adapters.json]
kind = "header-only"
cpp-standard = 20
include-dir = "single_include"

[adapters.fmt]
kind = "cmake-library"
cpp-standard = 20
cmake-package = "fmt"
target = "fmt::fmt"

[adapters.fmt.cmake-options]
FMT_TEST = false
FMT_DOC = false
FMT_INSTALL = true
MANIFEST

cat > src/main.cpp <<'CPP'
#include <fmt/format.h>
#include <nlohmann/json.hpp>

int main() {
    const auto document = nlohmann::json::parse(R"({"answer":42})");
    fmt::print("answer={}\n", document.at("answer").get<int>());
}
CPP

mkdir -p tests
cat > tests/output.cmake <<'CMAKE'
execute_process(COMMAND "${DEPBOLT_EXECUTABLE}"
    RESULT_VARIABLE status OUTPUT_VARIABLE output ERROR_VARIABLE error)
if(NOT status STREQUAL "0" OR NOT output STREQUAL "answer=42\n" OR NOT error STREQUAL "")
    message(FATAL_ERROR "Unexpected smoke-test result: ${status}, ${output}, ${error}")
endif()
CMAKE

"$package_manager" update
cp depbolt.lock "$fixture/expected.lock"
"$package_manager" test --allow-package-builds
cmp depbolt.lock "$fixture/expected.lock"
