#!/usr/bin/env bash
# Can another CMake project use only the installed files from a pinned fmt build?
set -euo pipefail
export PATH=/usr/bin:$PATH LC_ALL=C
if [[ $# == 0 ]]; then
    cd "$(dirname "$0")/../.."
    exec cargo test --locked --lib fmt_binary_round_trip -- --ignored --nocapture
fi

# Rust owns the temporary directories and verifies the package between phases.
export PATH=/usr/bin
work=$2
cd "$(dirname "$0")/../.."
sandbox=(bwrap --unshare-all --unshare-user --disable-userns --die-with-parent
    --new-session --clearenv --setenv PATH /usr/bin --setenv LC_ALL C
    --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib
    --symlink usr/lib64 /lib64 --dev /dev --proc /proc --tmpfs /tmp)

if [[ $1 == produce ]]; then
    archive=depbolt-packages/.work/packages/fmt-11.2.0.tar.gz
    digest=$(cat depbolt-packages/packages/fmt/11.2.0/archive.sha256)
    [[ $digest == "$FMT_ARCHIVE_SHA256" ]]
    printf '%s  %s\n' "$digest" "$archive" | sha256sum --check -
    mkdir "$work"/{source,producer,consumer}
    tar -xzf "$archive" -C "$work/source"

    "${sandbox[@]}" --ro-bind "$work/source" /source --bind "$work/producer" /producer \
        --chdir /producer bash -ec '
        cmake -S /source -B build -G Ninja -DCMAKE_BUILD_TYPE=Release \
            -DCMAKE_CXX_STANDARD=20 -DCMAKE_CXX_COMPILER=g++ -DBUILD_SHARED_LIBS=OFF \
            -DFMT_DOC=OFF -DFMT_TEST=OFF -DFMT_INSTALL=ON -DCMAKE_INSTALL_PREFIX=/producer/install
        cmake --build build --target install
    '

    prefix=$work/producer/install
    if grep -rFn /producer/install "$prefix" --include='*.pc'; then
        echo 'Found original prefix in pkg-config metadata. Only CMake is tested here.'
    fi

    exit 0
fi

[[ $1 == consume ]]
cat > "$work/consumer/CMakeLists.txt" <<'CMAKE'
cmake_minimum_required(VERSION 3.20)
project(consumer LANGUAGES CXX)
enable_testing()
find_package(fmt 11.2.0 EXACT CONFIG REQUIRED PATHS /relocated NO_DEFAULT_PATH)
get_target_property(library fmt::fmt IMPORTED_LOCATION_RELEASE)
if(NOT library MATCHES "^/relocated/.*/libfmt[.]a$")
    message(FATAL_ERROR "Unexpected fmt library ${library}")
endif()
message(STATUS "Using ${library}")
add_executable(consumer main.cpp)
target_compile_features(consumer PRIVATE cxx_std_20)
target_link_libraries(consumer PRIVATE fmt::fmt)
add_test(NAME format COMMAND consumer)
CMAKE
cat > "$work/consumer/main.cpp" <<'CPP'
#include <fmt/format.h>

int main() {
    return fmt::format("{}", 42) == "42" ? 0 : 1;
}
CPP
"${sandbox[@]}" --ro-bind "$3" /relocated --bind "$work/consumer" /consumer \
    --chdir /consumer bash -ec '
    test ! -e /source && test ! -e /producer || exit 1
    cmake -S . -B build -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_CXX_COMPILER=g++
    cmake --build build --verbose
    ctest --test-dir build --output-on-failure
'
