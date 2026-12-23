#!/usr/bin/env bash
# Local format experiment only. Never unpack downloaded data here.
set -euo pipefail
export LC_ALL=C
unset TAR_OPTIONS GZIP
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
files=(CMakeLists.txt depbolt.toml src/main.cpp)

write_archive() {
    tar --directory="$work/tree" --format=ustar --mtime=@0 --owner=0 --group=0 \
        --numeric-owner --mode=0644 --no-recursion -cf - -- "${files[@]}" |
        gzip -n -6 > "$work/$1.tar.gz"
}

for file in "${files[@]}"; do
    mkdir -p "$work/tree/$(dirname "$file")"
    cp -- "tests/fixtures/adapters/$file" "$work/tree/$file"
done
write_archive first
touch -d @123456789 "$work/tree/src/main.cpp"
chmod 0600 "$work/tree/src/main.cpp"
write_archive repeated
cmp "$work/first.tar.gz" "$work/repeated.tar.gz"

# A changed source byte must produce a different archive checksum.
printf '\n' >> "$work/tree/src/main.cpp"
write_archive changed
cd "$work"
expected=$(sha256sum first.tar.gz)
repeated=$(sha256sum repeated.tar.gz)
changed=$(sha256sum changed.tar.gz)
printf '%s\n' "$expected" "$repeated" "$changed"
if [[ ${expected%% *} == ${changed%% *} ]]; then
    echo 'Unexpected checksum match for changed source' >&2
    exit 1
fi
echo 'Identical after metadata changes. Changed source rejected.'
