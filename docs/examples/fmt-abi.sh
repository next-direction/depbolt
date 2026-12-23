#!/usr/bin/env bash
# Native ABI regression for the reviewed, pinned fmt release. No network or upstream build scripts.
set -euo pipefail
export LC_ALL=C
cd "$(dirname "$0")/../.."
archive=depbolt-packages/.work/packages/fmt-11.2.0.tar.gz
digest=$(cat depbolt-packages/packages/fmt/11.2.0/archive.sha256)
printf '%s  %s\n' "$digest" "$archive" | sha256sum --check -
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
tar -xzf "$archive" -C "$work"
cd "$work"
cat > main.cpp <<'CPP'
#include <fmt/format.h>

int main() {
    int value = 42;

    return fmt::vformat("{}", fmt::make_format_args(value)) == "42" ? 0 : 1;
}
CPP
cat > CMakeLists.txt <<'CMAKE'
cmake_minimum_required(VERSION 3.20)
project(fmt_abi LANGUAGES CXX)
enable_testing()
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
foreach(abi IN ITEMS 0 1)
    add_library(fmt${abi} STATIC src/format.cc)
    target_include_directories(fmt${abi} PUBLIC include)
    target_compile_definitions(fmt${abi} PRIVATE _GLIBCXX_USE_CXX11_ABI=${abi})
    add_executable(match${abi} main.cpp)
    target_compile_definitions(match${abi} PRIVATE _GLIBCXX_USE_CXX11_ABI=${abi})
    target_link_libraries(match${abi} PRIVATE fmt${abi})
    add_test(NAME match${abi} COMMAND match${abi})
endforeach()
add_executable(mismatch EXCLUDE_FROM_ALL main.cpp)
target_compile_definitions(mismatch PRIVATE _GLIBCXX_USE_CXX11_ABI=1)
target_link_libraries(mismatch PRIVATE fmt0)
CMAKE
cmake -S . -B build -G Ninja -DCMAKE_CXX_COMPILER=g++
cmake --build build
ctest --test-dir build --output-on-failure
if cmake --build build --target mismatch >link.log 2>&1; then
    echo 'Unexpected success linking incompatible libstdc++ ABIs' >&2
    exit 1
fi
grep -E 'undefined reference.*fmt::.*vformat\[abi:cxx11\]' link.log || {
    cat link.log >&2
    exit 1
}
echo 'Expected ABI mismatch confirmed'
