"""Run the Rust reader and CLI against a disposable Zot behind a local HTTPS proxy."""
import base64
import time
import http.server
import json
import os
from pathlib import Path
import runpy
import ssl
import subprocess
import tempfile
import threading
import tomllib
from urllib.parse import urljoin

import requests

here = Path(__file__).resolve().parent
zot = runpy.run_path(str(here / "registry-events.py"))
binary = Path("target/debug/depbolt").resolve()
digest = zot["digest"]


def setup(root, registry, vendors):
    global signing_key, signing_registry
    signing_registry = registry
    signing_key = root / "publisher"
    operator = binary.with_name("depbolt-trust")

    def run(*cmd):
        return subprocess.check_output(cmd, cwd=root, text=True, timeout=30)

    run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", signing_key)
    run("ssh-add", signing_key)
    key, = run(binary, "trust", "keys").splitlines()
    for name in ("root", "targets", "snapshot", "timestamp", "observer"):
        run(operator, "keygen", name)
    (root / "zot_password").write_text(zot["USERS"]["trust-admin"])
    run(operator, "root", registry, ".", "roots.json")
    run(binary, "trust", "init", "roots.json", "--registry", registry)
    policy = dict(registry=registry, observer=(root / "observer.pub").read_text().strip(),
                  publishers=[dict(vendor=v, key=key, status="active")
                              for v in vendors])
    (root / "policy.json").write_text(json.dumps(policy))
    run(operator, "sign", "roots.json", "targets.key", "policy.json", "1", "approval.json")
    run(operator, "refresh", registry, ".", ".", "state")


def signed(data, name):
    def canonical(doc):
        return json.dumps(doc, sort_keys=True, separators=(",", ":")).encode()

    doc = json.loads(data)
    msg = f"{signing_registry}\n{name}\n{digest(canonical(doc))}\n".encode()
    ssh = subprocess.check_output(["ssh-keygen", "-Y", "sign", "-n", "depbolt-event-v1",
                                   "-f", str(signing_key) + ".pub"], input=msg, stderr=subprocess.PIPE)
    raw = base64.b64decode(b"".join(ssh.splitlines()[1:-1]))[-64:]
    public = base64.b64decode(signing_key.with_suffix(".pub").read_text().split()[1])[-32:]
    doc["annotations"] = {"dev.depbolt.key": public.hex(), "dev.depbolt.signature": raw.hex()}
    return canonical(doc)


def publish(origin, vendor, payload, registry, *, withdraw=None, replacement=False):
    data, config, layer = list(zot["package_events"](vendor, payload))[int(withdraw is not None)]
    event = json.loads(config)
    event["version"] = "0.1.1"
    if withdraw is None and vendor == "alice":
        event["dependencies"] = {"next-direction/sample": {
            "version": "^0.1.0", "registry": registry, "default-features": False
        }}
    if replacement:
        event["description"] = "Changed release"
    return upload(origin, event, layer, json.loads(data)["layers"][0]["mediaType"], withdraw)


def upload(origin, event, layer, media="application/vnd.depbolt.source.v1.tar+gzip", withdraw=None):
    base = f"{origin}/v2/depbolt/{event['name']}/"
    config = json.dumps(event, sort_keys=True).encode()
    data = json.dumps({
        "schemaVersion": 2, "mediaType": zot["MEDIA"],
        "artifactType": "application/vnd.depbolt.event.v1",
        "config": zot["descriptor"]("application/vnd.depbolt.event.config.v1+json", config),
        "layers": [zot["descriptor"](media, layer)],
    }, sort_keys=True).encode()
    data = signed(data, event["name"])
    with requests.Session() as session:
        session.trust_env = False
        session.auth = ("alice", zot["USERS"]["alice"])
        for blob in (config, layer):
            post = session.post(base + "blobs/uploads/", timeout=10, allow_redirects=False)
            assert post.status_code == 202
            url = urljoin(origin, post.headers["Location"])
            assert url.startswith(base)
            put = session.put(url, params={"digest": digest(blob)}, data=blob,
                              headers={"Content-Type": "application/octet-stream"},
                              timeout=10, allow_redirects=False)
            assert put.status_code == 201
        put = session.put(base + "manifests/" + zot["tag"](data), data=data,
                          headers={"Content-Type": zot["MEDIA"]}, timeout=10, allow_redirects=False)
        assert put.status_code == 201
        if withdraw:
            original = "v1-" + withdraw.removeprefix("sha256:")
            overwrite = session.put(base + "manifests/" + original, data=data,
                                    headers={"Content-Type": zot["MEDIA"]},
                                    timeout=10, allow_redirects=False)
            assert overwrite.status_code == 403
    return digest(data)


def exercise(root, origin, registry, paths, corrupt, payload):
    config = root / ".depbolt/config.toml"
    config.parent.mkdir()
    (root / "src").mkdir()
    (root / "src/main.cpp").write_text("int main() {\n    return 0;\n}\n")
    mapping = f"[registries.team]\nurl='{registry}'\n"
    config.write_text(mapping)
    (root / "depbolt.toml").write_text("""
schema-version=1
[package]
name='app'
version='1.0.0'
[build]
kind='executable'
cpp-standard=20
[dependencies]
'alice/sample'='^0.1.0'
[[overrides]]
name='alice/sample'
registry='team'
""")
    lock = root / "depbolt.lock"
    env = dict(os.environ, SSL_CERT_FILE=str(root / "ca.pem"), NO_PROXY="127.0.0.1")

    def cli(*args, cache="cache", failure=None):
        paths.clear()
        result = subprocess.run([binary, *args], cwd=root, text=True, capture_output=True,
                                timeout=20, env=dict(env, XDG_CACHE_HOME=str(root / cache)))
        assert result.returncode == int(failure is not None), (args, result.stderr)
        if failure:
            assert failure in result.stderr, result.stderr
        return result.stdout

    def package_requests():
        return [path for path in paths if "/0-trust/" not in path]

    def search():
        result = cli("search", "SAMPLE", "--registry", registry)
        assert all(archive not in path for path in paths)
        return [" ".join(line.split()[:2]) for line in result.splitlines()]

    def info(name):
        result = cli("info", name, "--registry", registry)
        assert all(archive not in path and "_catalog" not in path for path in paths)
        return result

    archive = digest(payload)
    publish(origin, "next-direction", payload, registry)
    manifest = publish(origin, "alice", payload, registry)
    assert search() == ["alice/sample 0.1.1", "next-direction/sample 0.1.1"]
    details = info("alice/sample")
    assert manifest in details and archive in details and "0.1.1 available" in details
    cli("update")
    assert all(archive not in path for path in paths)
    original = lock.read_bytes()
    doc = tomllib.loads(original.decode())
    assert doc["schema-version"] == 7
    parent = doc["packages"]["alice/sample"]
    assert parent["manifest-digest"] == manifest and parent["archive-digest"] == archive
    assert parent["index"] == registry and parent["registries"]["next-direction/sample"] == registry
    cli("update", "alice/sample", "--locked")
    assert len(package_requests()) == 2 and all("/tags/list" in path for path in package_requests())
    assert "    next-direction/sample v0.1.1" in cli("tree") and not paths
    cli("update", "--offline", failure="requires network access")
    assert not paths
    config.write_text(mapping.replace("/depbolt", "/other"))
    cli("fetch", failure="differ")
    assert not paths
    config.write_text(mapping)
    cli("fetch", "--offline", failure="offline registry cache miss")
    assert not paths
    print("Search, fork, transitive source, targeted update and offline cache miss verified")

    # A configured URL still has to agree with the original release metadata.
    changed = b"".join(line for line in original.splitlines(True) if not line.startswith(b"registries ="))
    assert changed != original
    lock.write_bytes(changed)
    cli("fetch", failure="locked graph differs")
    assert not package_requests()
    lock.write_bytes(original)
    config.write_text(mapping + "[security]\nminimum-release-age='7d'\n")
    cli("update", failure="minimum-release-age")
    assert lock.read_bytes() == original
    config.write_text(mapping)
    publish(origin, "alice", payload, registry, withdraw=manifest)
    assert search() == ["next-direction/sample 0.1.1"]
    assert "0.1.1 yanked" in info("alice/sample")
    cli("update", failure="alice/sample")
    assert lock.read_bytes() == original
    cli("fetch", cache="cold")
    assert len(package_requests()) == 6 and all("/manifests/sha256:" in p or "/blobs/sha256:" in p for p in package_requests())
    cli("fetch", "--offline", cache="cold")
    assert not paths
    cli("build", "--offline", cache="cold", failure="invalid Zot archive")
    print("Yank excluded from resolution, original lock fetched by digest and verified offline")

    corrupt.add(archive)
    cli("fetch", failure="archive digest mismatch")
    assert not list((root / "cache").rglob(archive[7:]))
    corrupt.clear()
    cli("fetch")
    assert len(package_requests()) == 2 and all(archive in p for p in package_requests())
    cached = next((root / "cache").rglob(archive[7:]))
    cached.write_bytes(bytes(len(payload)))
    cli("fetch", "--offline", failure="archive digest mismatch")
    assert not paths
    publish(origin, "next-direction", payload, registry, replacement=True)
    assert search() == []
    assert "0.1.1 conflict" in info("next-direction/sample")
    cli("fetch", "--offline", cache="cold")
    assert not paths and lock.read_bytes() == original
    print("Corrupt download and cache rejected, conflicting release excluded, lock unchanged")

    # The worker has not seen either release yet. Check direct and transitive pins.
    age = mapping + "[security]\nminimum-release-age='7d'\n"
    config.write_text(age)
    cli("fetch", "--offline", cache="cold", failure="missing signed first observation")
    assert not paths
    operator = binary.with_name("depbolt-trust")

    def refresh():
        subprocess.run([operator, "refresh", registry, ".", ".", "state"], cwd=root,
                       check=True, timeout=30)

    refresh()
    cli("fetch", cache="cold", failure="eligible at")
    for package in ("alice/sample", "next-direction/sample"):
        pin = doc["packages"][package]
        age += (f"[[security.exceptions]]\nregistry='{registry}'\npackage='{package}'\n"
                f"digest='{pin['manifest-digest']}'\nreason='emergency test'\n")
        config.write_text(age)
        if package == "alice/sample":
            cli("fetch", "--offline", cache="cold", failure="minimum-release-age blocks " + registry + " next-direction/sample")
            assert not paths
    cli("fetch", "--offline", cache="cold")
    assert not paths
    policy = json.loads((root / "policy.json").read_bytes())
    for publisher in policy["publishers"]:
        if publisher["vendor"] == "alice":
            publisher["status"] = "revoked"
    (root / "policy.json").write_text(json.dumps(policy))
    subprocess.run([operator, "sign", "roots.json", "targets.key", "policy.json", "2",
                    "approval.json"], cwd=root, check=True, timeout=30)
    refresh()
    assert "0.1.1 untrusted" in info("alice/sample")
    cli("fetch", "--offline", cache="cold", failure="revoked publisher key")
    assert not paths and lock.read_bytes() == original
    print("Age, exact exceptions and revocation of a cached signed release verified")


def check(origin, payload, scenario=exercise, *, signing=True, vendors=("next-direction", "alice")):
    paths = []
    corrupt = set()

    class Proxy(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            self.forward()

        def do_PUT(self):
            self.forward()

        def do_GET(self):
            self.forward()

        def forward(self):
            paths.append(self.path)
            assert self.path == "/v2/_catalog" or self.path.startswith("/v2/depbolt/")
            with requests.Session() as session:
                session.trust_env = False
                headers = {k: self.headers[k] for k in ("Accept", "Content-Type", "Authorization")
                           if k in self.headers}
                body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                manifest = self.command == "PUT" and "/manifests/" in self.path
                if manifest and "before" in corrupt:
                    corrupt.remove("before")
                    self.send_error(503)
                    return
                res = session.request(self.command, origin + self.path, headers=headers,
                                      data=body, timeout=5, allow_redirects=False)
                if manifest and res.status_code == 201:
                    for callback in list(corrupt):
                        if callable(callback):
                            corrupt.remove(callback)
                            callback()
                if manifest and "after" in corrupt and res.status_code == 201:
                    corrupt.remove("after")
                    self.send_error(503)
                    return
            self.send_response(res.status_code)
            for key in ("Content-Type", "Docker-Content-Digest", "Link", "Location"):
                if key in res.headers:
                    self.send_header(key, res.headers[key])
            body = res.content
            if self.path.split("/")[-1] in corrupt:
                body = bytes(len(body))
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)

        def openssl(command):
            subprocess.run(["openssl", *command.split()], cwd=root, check=True)

        key = "-newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes"
        openssl(f"req -x509 {key} -days 1 -subj /CN=LocalTest -keyout ca.key -out ca.pem "
                "-addext basicConstraints=critical,CA:TRUE")
        openssl(f"req {key} -subj /CN=localhost -keyout server.key -out server.csr "
                "-addext subjectAltName=IP:127.0.0.1")
        openssl("x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial "
                "-days 1 -copy_extensions copy -out server.pem")
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(root / "server.pem", root / "server.key")
        with http.server.HTTPServer(("127.0.0.1", 0), Proxy) as server:
            server.socket = tls.wrap_socket(server.socket, server_side=True)
            threading.Thread(target=server.serve_forever, daemon=True).start()
            registry = f"https://127.0.0.1:{server.server_port}/depbolt"
            previous = os.environ.copy()
            agent = None
            try:
                if signing:
                    sock = root / "agent"
                    os.environ.update(SSH_AUTH_SOCK=str(sock), XDG_STATE_HOME=str(root / "client"),
                                      SSL_CERT_FILE=str(root / "ca.pem"), NO_PROXY="127.0.0.1")
                    agent = subprocess.Popen(["ssh-agent", "-D", "-a", sock], stdout=subprocess.DEVNULL)
                    for _ in range(100):
                        if sock.exists():
                            break
                        time.sleep(0.02)
                    setup(root, registry, vendors)
                    paths.clear()
                scenario(root, origin, registry, paths, corrupt, payload)
            finally:
                if agent:
                    agent.terminate()
                    agent.wait(timeout=10)
                os.environ.clear()
                os.environ.update(previous)
                server.shutdown()


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable assertions")
    zot["run"](directory_mount=True, acceptance=check)
