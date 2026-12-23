#!/usr/bin/env bash
# Use a private session bus, temporary home and synthetic credentials only.
set -euo pipefail
export PATH=/usr/bin:/bin
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
export HOME=$root XDG_RUNTIME_DIR=$root/run XDG_DATA_HOME=$root/data XDG_CONFIG_HOME=$root/config XDG_CACHE_HOME=$root/cache
mkdir -m 700 "$XDG_RUNTIME_DIR"
unset BASH_ENV DBUS_SESSION_BUS_ADDRESS GNOME_KEYRING_CONTROL DISPLAY WAYLAND_DISPLAY
dbus-run-session -- bash --norc -eu <<'TEST'
printf '%s' test-only | gnome-keyring-daemon --unlock --components=secrets >/dev/null
cli=$PWD/target/debug/depbolt
url=https://registry.example.org/team
other=https://registry.example.org/other
lookup() {
    secret-tool lookup application depbolt registry "$1" user "$2"
}
printf '%s' first | "$cli" login --username alice --password-stdin --registry "$url"
printf '%s' second | "$cli" login --username alice --password-stdin --registry "$url"
test "$(lookup "$url" alice)" = second
mkdir -p "$HOME/project/include"
cd "$HOME/project"
printf 'sample' > include/a.hpp
printf '%s\n' 'schema-version = 1' '[package]' 'name = "alice/test"' 'version = "1.0.0"' \
  'description = "Test"' 'license = "MIT"' '[distribution]' 'include = ["include/"]' \
  '[build]' 'kind = "header-only"' 'cpp-standard = 20' 'include-dir = "include"' > depbolt.toml
# Force failure before transport using a local unreachable port and no proxy.
local_url=https://127.0.0.1:1/team
printf '%s' test-only | "$cli" login --username alice --password-stdin --registry "$local_url"
if output=$(NO_PROXY=127.0.0.1 "$cli" publish --username alice --registry "$local_url" 2>&1); then exit 1; fi
[[ "$output" == *"trust anchor unavailable"* && "$output" != *"test-only"* ]]
"$cli" logout --username alice --registry "$local_url"
if output=$("$cli" publish --username alice --registry "$local_url" 2>&1); then exit 1; fi
[[ "$output" == *"Secret Service lookup failed"* ]]
if lookup "$other" alice || lookup "$url" bob; then exit 1; fi
printf '%s' third | "$cli" login --username alice --password-stdin --registry "$other"
"$cli" logout --username alice --registry "$url"
if lookup "$url" alice; then exit 1; fi
test "$(lookup "$other" alice)" = third
echo "Isolated keyring stored, replaced and cleared credentials by registry and account."
TEST
