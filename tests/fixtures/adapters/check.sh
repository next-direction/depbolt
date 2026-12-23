#!/usr/bin/env bash
# Run only with trusted packages. CMake executes upstream scripts.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bin="$here/../../../target/debug/depbolt"
work=$(mktemp -d)
echo "Adapter test directory $work"
export XDG_CACHE_HOME="$work/cache" CMAKE_BUILD_PARALLEL_LEVEL=${CMAKE_BUILD_PARALLEL_LEVEL:-6}
fetch() {
    local name=$1 repo=$2 tag=$3 hash=$4 archive="$work/$3.tgz"
    if [[ -n ${ARCHIVES:-} ]]; then
        archive="$ARCHIVES/$tag.tgz"
    else
        curl -fsSL "https://codeload.github.com/$repo/tar.gz/refs/tags/$tag" -o "$archive"
    fi
    echo "$hash  $archive" | sha256sum --check
    mkdir "$work/$name"
    tar -xzf "$archive" --strip-components=1 -C "$work/$name"
}
fetch fmt fmtlib/fmt 11.2.0 bc23066d87ab3168f27cef3e97d545fa63314f5c79df5ea444d41d56f962c6af
fetch spdlog gabime/spdlog v1.15.3 15a04e69c222eb6c01094b5c7ff8a249b36bb22788d72519646fb85feb267e67
fetch json nlohmann/json v3.12.0 4b92eb0c06d10683f7447ce9406cb97cd4b453be18d7279320f7b2f025c10187
fetch yaml jbeder/yaml-cpp 0.8.0 fbe74bbdcee21d656715688706da3c8becfd946d92cd44705cc6098bb23b3a16
fetch catch Catchorg/Catch2 v3.8.1 18b3f70ac80fccc340d8c6ff0f339b2ae64944782f8d2fca2bd705cf47cadb79
cp -r "$here" "$work/app"
bash "$here/native.sh" "$work"
cd "$work/app"
"$bin" update --offline
cp depbolt.lock ../original.lock
"$bin" update --offline
cmp depbolt.lock ../original.lock
for pass in cold warm; do
    "$bin" test --locked --offline --allow-package-builds 2>&1 | tee "../$pass.log"
    cmp depbolt.lock ../original.lock
done
for name in catch fmt spdlog yaml; do
    grep -Fx "Cache miss $name" ../cold.log
    grep -Fx "Cache hit $name" ../warm.log
done
grep '^Cache bypass json: interface' ../warm.log
diff <(grep '^Build ID ' ../cold.log) <(grep '^Build ID ' ../warm.log)
grep -F 'ninja: no work to do.' ../warm.log
if grep -F 'Building CXX object' ../warm.log; then
    echo 'Unexpected recompilation during warm build' >&2
    exit 1
fi
