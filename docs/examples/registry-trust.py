"""Exercise the trust operator and reader against disposable HTTPS Zot."""
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import time

import requests

fixture = runpy.run_path(str(Path(__file__).with_name("registry-acceptance.py")))
zot = fixture["zot"]
binary = fixture["binary"]
operator = binary.with_name("depbolt-trust")


def compose_check(root, registry, env):
    # Copy only Compose definitions. Never use live state or mount the admin directory.
    source = Path("depbolt-infrastructure/registry").resolve()
    for name in ("compose.yaml", "compose.trust.yaml"):
        shutil.copyfile(source / name, root / name)
    trust = root / "trust"
    (trust / "approval").mkdir(parents=True)
    (trust / "secrets").mkdir()
    shutil.copyfile(root / "approval.json", trust / "approval/approval.json")
    for secret in ("snapshot.key", "timestamp.key", "observer.key", "zot_password"):
        shutil.copyfile(root / secret, trust / "secrets" / secret)
    (root / "state").rename(trust / "state")
    override = {"services": {"depbolt-trust": {
        "network_mode": "host", "user": f"{os.getuid()}:{os.getgid()}",
        "volumes": ["./ca.pem:/test-ca.pem:ro"],
        "environment": {"SSL_CERT_FILE": "/test-ca.pem", "NO_PROXY": "127.0.0.1"},
    }}}
    (root / "test.json").write_text(json.dumps(override))
    cmd = ["docker", "compose", "-p", "trust-" + root.name.lower(), "-f", "compose.yaml",
           "-f", "compose.trust.yaml", "-f", "test.json"]

    def compose(*args, check=True):
        return subprocess.run([*cmd, *args], env=dict(env, DEPBOLT_REGISTRY=registry),
                              cwd=root, check=check, timeout=40)

    previous = (trust / "state/success").stat().st_mtime_ns
    try:
        compose("up", "--pull", "never", "--no-deps", "-d", "depbolt-trust")
        for _ in range(60):
            if (trust / "state/success").stat().st_mtime_ns != previous:
                break
            time.sleep(0.5)
        else:
            compose("logs", "depbolt-trust")
            raise AssertionError("Compose worker did not refresh")
        compose("exec", "-T", "depbolt-trust", "depbolt-trust", "health", "/state")
        print("Read-only Compose worker recovered current publication and reported healthy")
    finally:
        compose("down", "--volumes", "--timeout", "2")


def exercise(root, origin, registry, paths, corrupt, payload):
    env = dict(os.environ, XDG_STATE_HOME=str(root / "client"),
               SSL_CERT_FILE=str(root / "ca.pem"), NO_PROXY="127.0.0.1")

    def run(*cmd, error=None):
        result = subprocess.run(cmd, capture_output=True, text=True, timeout=30, cwd=root, env=env)
        assert result.returncode == int(error is not None), (cmd, result.stderr)
        if error:
            assert error in result.stderr, result.stderr
        return result.stdout

    def trust(*args, **kwargs):
        return run(binary, "trust", *args, "--registry", registry, **kwargs)

    def publish(version, publishers):
        policy = dict(registry=registry, observer=public("observer"), publishers=publishers)
        (root / "policy.json").write_text(json.dumps(policy))
        run(operator, "sign", "roots.json", "targets.key", "policy.json", str(version),
            "approval.json")
        run(operator, "refresh", registry, ".", ".", "state")

    def public(name):
        return (root / (name + ".pub")).read_text().strip()

    for name in ("root", "targets", "snapshot", "timestamp", "observer", "developer", "ci"):
        run(operator, "keygen", name)
    run(operator, "keygen", "root", error="exists")
    (root / "zot_password").write_text(zot["USERS"]["trust-admin"])
    run(operator, "root", registry, ".", "roots.json")
    trust("init", "roots.json")
    trust("init", "roots.json", error="exists")
    run(binary, "trust", "init", "roots.json", "--registry", registry + "/other",
        error="registry")
    trust("status", error="trust state unavailable")
    developer = dict(vendor="alice", key=public("developer"), status="active")
    ci = dict(vendor="alice", key=public("ci"), status="active")
    publish(1, [developer])
    run(operator, "health", "state")
    assert "Active" in trust("update")
    paths.clear()
    assert "snapshot 1" in trust("status") and not paths
    local = next((root / "client").rglob("current.json"))
    first = json.loads(local.read_bytes())
    seen = json.loads(first["observations"])["seen"]
    assert len(seen["alice/sample"]) == 4
    url = origin + "/v2/depbolt/0-trust/manifests/current"
    headers = {"Accept": zot["MEDIA"], "Content-Type": zot["MEDIA"]}
    old = requests.get(url, headers=headers, timeout=5).content
    run(operator, "refresh", registry, ".", ".", "empty-state", error="restore worker state")
    run(operator, "sign", "roots.json", "snapshot.key", "policy.json", "2",
        "forged.json", error="")
    run(operator, "sign", "roots.json", "targets.key", "policy.json", "2",
        "approval.json")
    corrupt.add("before")
    run(operator, "refresh", registry, ".", ".", "state", error="503")
    assert "snapshot 1" in trust("update")
    print("Registry-bound bootstrap, observations and offline trust verification passed")

    run(operator, "refresh", registry, ".", ".", "state")
    assert "snapshot 3" in trust("update")
    assert seen == json.loads(json.loads(local.read_bytes())["observations"])["seen"]
    (root / "root.key").rename(root / "old.key")
    (root / "root.pub").rename(root / "old.pub")
    run(operator, "keygen", "root")
    run(operator, "root", registry, ".", "roots.json", "old.key")
    developer.update(status="retired", history=list(seen["alice/sample"]))
    publish(3, [developer, ci])
    assert "Retired" in trust("update")
    developer.update(status="revoked", history=[])
    publish(4, [developer, ci])
    assert "Revoked" in trust("update")
    good = local.read_bytes()
    for field in ("observations", "signature", "snapshot", "timestamp", "targets"):
        doc = json.loads(good)
        if field == "targets":
            doc["approval"][field] = doc["approval"][field].replace("revoked", "active")
        elif field == "signature":
            doc[field] = "00" * 64
        elif field == "observations":
            doc[field] += " "
        else:
            role = json.loads(doc[field])
            role["signed"]["version"] += 1
            doc[field] = json.dumps(role)
        local.write_text(json.dumps(doc))
        trust("status", error="")
    local.write_bytes(good)
    assert requests.put(url, data=old, headers=headers, timeout=5,
                        auth=("trust-admin", zot["USERS"]["trust-admin"])).status_code == 201
    trust("update", error="rollback")
    assert local.read_bytes() == good and "Revoked" in trust("status")
    if env.get("DEPBOLT_TRUST_IMAGE"):
        compose_check(root, registry, env)
        assert "Revoked" in trust("update")
    print("Renewal, root rotation, retirement, revocation, tampering and rollback checks passed")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable assertions")
    zot["run"](directory_mount=True, acceptance=lambda *args: fixture["check"](*args, scenario=exercise, signing=False))
