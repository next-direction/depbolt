#!/usr/bin/env bash
# Build the reviewed fmt sources as a local shared dependency for this test only.
set -euo pipefail
export PATH=/usr/bin:$PATH LC_ALL=C
unset LD_LIBRARY_PATH LD_PRELOAD
cd "$(dirname "$0")/../.."
archive=depbolt-packages/.work/packages/fmt-11.2.0.tar.gz
digest=0df52a9e12bf67fba981a6f72da8419d4d450c72ecf2d316b9a39e66ccb96573
printf '%s  %s\n' "$digest" "$archive" | sha256sum --check -
image=$(awk 'NR == 1 {print $2}' Dockerfile.trust)
[[ $image == gcr.io/distroless/cc-debian13:nonroot@sha256:* ]]
cli=$PWD/target/debug/depbolt
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export XDG_CACHE_HOME=$work/cache
mkdir -p "$work"/{fmt,app/src,unpacked}
tar -xzf "$archive" -C "$work/fmt"
# The registry release is static. Change only this disposable path fixture.
sed -i 's|^name = "depbolt/fmt"$|name = "fmt"|; /^\[build\]$/a linkage = ["shared"]' "$work/fmt/depbolt.toml"
cd "$work/app"
cat >depbolt.toml <<'TOML'
schema-version = 1

[package]
name = "portable"
version = "1.0.0"

[build]
kind = "executable"
cpp-standard = 20

[dependencies]
fmt = { path = "../fmt", linkage = "shared" }
TOML
cat >src/main.cpp <<'CPP'
#include <fmt/format.h>
#include <iostream>

int main() {
    std::cout << fmt::format("answer={}", 42) << '\n';
}
CPP
"$cli" update
"$cli" install --release --prefix ./dist --allow-package-builds
tar -C dist -czf ../portable.tar.gz bin lib
cd "$work"
tar -C unpacked -xzf portable.tar.gz
test -x unpacked/bin/app
test -f unpacked/lib/libfmt.so.11
readelf -d unpacked/bin/app | grep -E 'NEEDED|RUNPATH|RPATH'

run_app() {
    docker run --rm --pull=never --network none --read-only --cap-drop ALL \
        --security-opt no-new-privileges --user 65532:65532 \
        --mount "type=bind,src=$work/unpacked,dst=/opt/relocated,readonly" \
        --entrypoint /opt/relocated/bin/app "$image"
}

output=$(run_app)
echo "$output"
[[ $output == answer=42 ]]
mv unpacked/lib/libfmt.so.11 .
if run_app >missing.log 2>&1; then
    echo "Unexpected success without the packaged fmt library" >&2
    exit 1
fi
grep -F 'libfmt.so.11: cannot open shared object file' missing.log
echo "Verified relocated application and missing-library failure"
