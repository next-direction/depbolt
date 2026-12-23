#!/usr/bin/env bash
set -euo pipefail

fixture=$(mktemp -d)
server_pid=
cleanup() {
  if [[ -n "$server_pid" ]]; then
    kill "$server_pid" 2>/dev/null || true
    wait "$server_pid" 2>/dev/null || true
  fi
  rm -rf -- "$fixture"
}
trap cleanup EXIT

export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
git init --quiet -b main "$fixture/work"
git -C "$fixture/work" -c user.name=Fixture -c user.email=fixture@example.invalid \
  -c core.hooksPath=/dev/null commit -qm first --allow-empty
export DEPBOLT_TEST_FIRST=$(git -C "$fixture/work" rev-parse HEAD)
git -C "$fixture/work" -c user.name=Fixture -c user.email=fixture@example.invalid \
  -c core.hooksPath=/dev/null commit -qm second --allow-empty
export DEPBOLT_TEST_SECOND=$(git -C "$fixture/work" rev-parse HEAD)
git clone --quiet --bare --no-hardlinks -- "$fixture/work" "$fixture/core.git"
git -C "$fixture/core.git" update-ref refs/heads/main "$DEPBOLT_TEST_FIRST"
git -C "$fixture/core.git" update-server-info
export DEPBOLT_TEST_REPOSITORY="$fixture/core.git"
export DEPBOLT_TEST_REQUESTS="$fixture/requests"
: > "$DEPBOLT_TEST_REQUESTS"

openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=127.0.0.1' \
  -addext 'subjectAltName=IP:127.0.0.1' \
  -keyout "$fixture/key.pem" -out "$fixture/cert.pem" 2> "$fixture/openssl.log" || {
  cat "$fixture/openssl.log" >&2
  exit 1
}

python3 - "$fixture" <<'PY' &
import functools
import http.server
import pathlib
import ssl
import sys

root = pathlib.Path(sys.argv[1])

class Handler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        with (root / "requests").open("a") as requests:
            requests.write(self.path + "\n")
        if self.path.startswith("/redirect.git/"):
            self.send_response(302)
            self.send_header("Location", self.path.replace("/redirect.git/", "/core.git/", 1))
            self.end_headers()
        else:
            super().do_GET()

    def log_message(self, *_):
        pass

handler = functools.partial(Handler, directory=root)
with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(root / "cert.pem", root / "key.pem")
    server.socket = context.wrap_socket(server.socket, server_side=True)
    (root / "port").write_text(str(server.server_port))
    server.serve_forever()
PY
server_pid=$!
for ((attempt=0; attempt<100; attempt++)); do
  [[ -s "$fixture/port" ]] && break
  if ! kill -0 "$server_pid" 2>/dev/null; then
    wait "$server_pid"
    exit 1
  fi
  sleep 0.05
done
export DEPBOLT_TEST_HTTPS_URL="https://127.0.0.1:$(cat "$fixture/port")"

env -u GIT_SSL_CAINFO GIT_SSL_NO_VERIFY=1 \
  cargo test --locked --test https_source rejects_untrusted_certificate -- --ignored --exact
GIT_SSL_CAINFO="$fixture/cert.pem" \
  cargo test --locked --test https_source uses_https_cache_and_refuses_redirects -- --ignored --exact
GIT_SSL_CAINFO="$fixture/cert.pem" \
  cargo test --locked --test https_source cli_update_refreshes_https_refs_and_preserves_the_previous_lock_on_failure -- --ignored --exact
GIT_SSL_CAINFO="$fixture/cert.pem" \
  cargo test --locked --test https_source locked_projects_keep_their_https_commits_without_accessing_the_server -- --ignored --exact

# A remote parent with a pinned remote child, followed by a forbidden local requirement.
git init --quiet -b main "$fixture/parent-work"
cat > "$fixture/parent-work/depbolt.toml" <<MANIFEST
schema-version = 1
[package]
name = "parent"
version = "0.1.0"
[build]
kind = "executable"
cpp-standard = 20
[dependencies]
core = { git = "$DEPBOLT_TEST_HTTPS_URL/core.git", commit = "$DEPBOLT_TEST_FIRST" }
MANIFEST
git -C "$fixture/parent-work" add depbolt.toml
git -C "$fixture/parent-work" -c user.name=Fixture -c user.email=fixture@example.invalid \
  -c core.hooksPath=/dev/null commit -qm remote-child
export DEPBOLT_TEST_PARENT=$(git -C "$fixture/parent-work" rev-parse HEAD)
cat >> "$fixture/parent-work/depbolt.toml" <<MANIFEST
local-child = { git = "../core.git", commit = "$DEPBOLT_TEST_FIRST" }
MANIFEST
git -C "$fixture/parent-work" add depbolt.toml
git -C "$fixture/parent-work" -c user.name=Fixture -c user.email=fixture@example.invalid \
  -c core.hooksPath=/dev/null commit -qm local-child
export DEPBOLT_TEST_PARENT_INVALID=$(git -C "$fixture/parent-work" rev-parse HEAD)
git clone --quiet --bare --no-hardlinks -- "$fixture/parent-work" "$fixture/parent.git"
git -C "$fixture/parent.git" update-server-info
GIT_SSL_CAINFO="$fixture/cert.pem" \
  cargo test --locked --test https_source dependency_graph_resolves_https_children -- --ignored --exact
