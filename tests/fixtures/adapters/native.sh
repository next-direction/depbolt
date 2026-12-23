#!/usr/bin/env bash
set -euo pipefail
cd "${1:?directory with five unpacked sources}"
prefix=$PWD/prefix
build() {
    local src=$1
    shift
    cmake -G Ninja -S "$src" -B "native/$src" -DCMAKE_BUILD_TYPE=Debug \
        -DCMAKE_CXX_STANDARD=20 -DCMAKE_PREFIX_PATH="$prefix" -DCMAKE_INSTALL_PREFIX="$prefix" "$@"
    cmake --build "native/$src"
    cmake --install "native/$src"
}
build fmt -DFMT_DOC=OFF -DFMT_TEST=OFF
build spdlog -DSPDLOG_BUILD_EXAMPLE=OFF -DSPDLOG_FMT_EXTERNAL=ON
build yaml -DYAML_CPP_BUILD_TESTS=OFF -DYAML_CPP_BUILD_TOOLS=OFF -DBUILD_SHARED_LIBS=ON
build json -DJSON_BuildTests=OFF -DJSON_Diagnostics=ON
build catch -DBUILD_TESTING=OFF
cmake -G Ninja -S app -B native/app -DCMAKE_BUILD_TYPE=Debug -DCMAKE_PREFIX_PATH="$prefix"
cmake --build native/app
ctest --test-dir native/app --output-on-failure
