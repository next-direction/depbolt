"""Build a locked two-package graph from temporary Zot without private checkouts."""
import io
import json
import os
import tarfile
from pathlib import Path
import runpy
import socket
import subprocess
import tomllib

test = runpy.run_path(str(Path(__file__).with_name("registry-acceptance.py")))
digest = test["digest"]


def verify(root, origin, registry, paths, corrupt, releases, main, query, consumer=None):
    core, common = (event["name"] for event, _, _ in releases)
    app = root / "consumer"
    (app / ".depbolt").mkdir(parents=True)
    (app / ".depbolt/config.toml").write_text(f'[registries.local]\nurl = "{registry}"\n')
    (app / "src").mkdir()
    (app / "src/main.cpp").write_bytes(main)
    (app / "depbolt.toml").write_text(f"""
schema-version = 1
[package]
name = "consumer"
version = "0.1.0"
[build]
kind = "executable"
cpp-standard = 20
[dependencies]
"{common}" = {{ version = "^1.1.0", registry = "local" }}
""")
    cache = root / "cache"
    env = dict(os.environ, SSL_CERT_FILE=str(root / "ca.pem"), NO_PROXY="127.0.0.1",
               XDG_CACHE_HOME=str(cache))

    def cli(*args, failure=None):
        paths.clear()
        result = subprocess.run([test["binary"], *args], cwd=app, env=env,
                                text=True, capture_output=True, timeout=30)
        assert result.returncode == int(bool(failure)), result.stderr
        if failure:
            assert failure in result.stderr, result.stderr
        return result.stdout

    def publish(source, user="alice", password=None, failure=None, key=None):
        value = password or test["zot"]["USERS"][user]
        paths.clear()
        selection = ["--signing-key", key] if key else []
        result = subprocess.run([test["binary"], "publish", "--registry", registry,
                                 "--username", user, "--password-stdin", *selection], cwd=source, env=env,
                                input=value + "\n", capture_output=True, text=True, timeout=30)
        assert value not in result.stdout + result.stderr
        assert result.returncode == int(bool(failure)), result.stderr
        if failure in ("multiple active", "no active"):
            assert failure in result.stderr and "publish start" not in result.stderr, result.stderr
            return
        assert "publish start" in result.stderr
        if failure:
            assert failure in result.stderr and "publish failed" in result.stderr, result.stderr
        else:
            assert "publish verified" in result.stderr
        return result.stderr.split("manifest=")[-1].strip()

    manifests = {}
    publish(releases[0][2], password="invalid-test-password", failure="401")
    publish(releases[0][2], user="bob", failure="403")
    for (event, _, source), fault in zip(releases, ["before", "after"]):
        corrupt.add(fault)
        manifests[event["name"]] = publish(source)
        assert not corrupt
        publish(source, user="ci", failure="already published")
        assert not any("/uploads/" in path for path in paths)
    print("Zot denied invalid credentials, wrong vendor and duplicate. Manifest retries verified.")
    hits = cli("search", query, "--registry", registry)
    assert [" ".join(line.split()[:2]) for line in hits.splitlines()] == sorted([
        f"{common} 1.1.0", f"{core} 0.1.0"]), hits
    if "repository" in releases[0][0]:
        details = cli("info", core, "--registry", registry)
        assert "Repository: https://example.org/probe" in details, details
        assert "Homepage: https://example.org/" in details, details
    cli("update")
    lock = app / "depbolt.lock"
    original = lock.read_bytes()
    packages = tomllib.loads(original.decode())["packages"]
    assert set(packages) == {core, common}
    for event, data, _ in releases:
        pin = packages[event["name"]]
        assert pin["index"] == registry and pin["version"] == event["version"]
        assert pin["archive-digest"] == digest(data)
        assert pin["manifest-digest"] == manifests[event["name"]]
        assert all(digest(data) not in path for path in paths)
    print(cli("tree"))
    corrupt.add(digest(releases[0][1]))
    cli("fetch", failure="archive digest mismatch")
    assert not list(cache.rglob(digest(releases[0][1])[7:]))
    corrupt.clear()
    cli("fetch")
    for _, data, _ in releases:
        cached, = cache.rglob(digest(data)[7:])
        assert cached.read_bytes() == data
    cli("fetch", "--offline")
    assert not paths and lock.read_bytes() == original
    print("Both packages found, pinned and fetched offline. Corrupt transitive archive rejected.")

    # Even a matching lock digest cannot authorize an altered signature.
    cached, = cache.rglob(manifests[core][7:])
    document = json.loads(cached.read_bytes())
    document["annotations"]["dev.depbolt.signature"] = "00" * 64
    modified = json.dumps(document, sort_keys=True, separators=(",", ":")).encode()
    forged = digest(modified)
    cached.with_name(forged[7:]).write_bytes(modified)
    changed = original.replace(manifests[core].encode(), forged.encode())
    lock.write_bytes(changed)
    cli("fetch", "--offline", failure="invalid Ed25519 event signature")
    assert not paths and lock.read_bytes() == changed
    lock.write_bytes(original)

    flags = ["--locked", "--offline", "--allow-package-builds"]
    cli("build", "--offline", failure="--allow-package-builds")
    assert not paths
    cli("build", *flags)
    assert not paths
    assert (app / ".depbolt/build/debug/isolated/bin/app").is_file()
    # A parent namespace disables further user namespaces. A successful
    # consumer build here would mean depbolt silently retried on the host.
    blocked = subprocess.run([
        "/usr/bin/bwrap", "--unshare-all", "--unshare-user", "--disable-userns",
        "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin",
        "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
        "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
        "--ro-bind", test["binary"], "/depbolt",
        "--bind", root / "client", "/state",
        "--ro-bind", cache, cache, "--bind", app, app, "--chdir", app,
        "/depbolt", "build", *flags,
    ], env={"PATH": "/usr/bin", "HOME": "/tmp", "XDG_STATE_HOME": "/state", "XDG_CACHE_HOME": str(cache)},
        capture_output=True, text=True, timeout=30)
    assert blocked.returncode == 1 and "configure failed" in blocked.stderr, blocked.stderr
    assert "bwrap" in blocked.stderr and "Bubblewrap isolation" in blocked.stderr
    print("Blocked nested Bubblewrap failed closed.")
    marker = root / "outside"
    marker.write_text("test data")
    env["DEPBOLT_TEST_MARKER"] = "private"
    (app / "tests").mkdir()
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        port = listener.getsockname()[1]
        (app / "tests/check.cmake").write_text(f"""
if(DEFINED ENV{{DEPBOLT_TEST_MARKER}} OR EXISTS "{marker}" OR EXISTS "{lock}")
    message(FATAL_ERROR "host data visible")
endif()
execute_process(COMMAND /usr/bin/touch "{app}/src/main.cpp" RESULT_VARIABLE touched)
if(touched EQUAL 0)
    message(FATAL_ERROR "source writable")
endif()
execute_process(COMMAND /usr/bin/python3 -c
    "import socket, sys; sys.exit(int(socket.socket().connect_ex(('127.0.0.1', {port})) != 0))"
    RESULT_VARIABLE connected)
if(NOT connected STREQUAL "1")
    message(FATAL_ERROR "expected blocked connection, got ${{connected}}")
endif()
execute_process(COMMAND "${{DEPBOLT_EXECUTABLE}}" COMMAND_ERROR_IS_FATAL ANY)
""")
        result = cli("test", *flags)
        assert "100% tests passed" in result and "check.cmake" in result, result
        assert not paths and lock.read_bytes() == original
    print("Isolated offline consumer passed. Host marker, environment, writes and network blocked.")

    if consumer:
        consumer(root, registry, env, paths, packages)

    # Add a second authorized identity to the isolated agent.
    first, = cli("trust", "keys").splitlines()
    second = root / "second"
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", second], check=True)
    subprocess.run(["ssh-add", second], check=True)
    other, = set(cli("trust", "keys").splitlines()) - {first}
    policy = json.loads((root / "policy.json").read_bytes())
    policy["publishers"].append(dict(vendor="next-direction", key=other, status="active"))
    previous, = [entry for entry in policy["publishers"]
                 if entry["vendor"] == "next-direction" and entry["key"] == first]

    def approve(version):
        (root / "policy.json").write_text(json.dumps(policy))
        operator = test["binary"].with_name("depbolt-trust")
        subprocess.run([operator, "sign", "roots.json", "targets.key", "policy.json",
                        str(version), "approval.json"], cwd=root, check=True, timeout=30)
        subprocess.run([operator, "refresh", registry, ".", ".", "state"], cwd=root,
                       check=True, timeout=30)
        return cli("trust", "update", "--registry", registry)

    assert other in approve(2)
    for key, message in [(None, "multiple active"), ("00" * 32, "no active"),
                         (other, "already published")]:
        publish(releases[0][2], key=key, failure=message)
        assert not any("/uploads/" in path for path in paths)
    print("Ambiguous, unknown and explicitly selected signing keys checked before uploads")

    # Stage a patch release from the known fixture files without editing either checkout.
    patch = root / "patch"
    with tarfile.open(fileobj=io.BytesIO(releases[1][1]), mode="r:gz") as reader:
        for entry in reader:
            path = Path(entry.name)
            assert entry.isfile() and not path.is_absolute() and ".." not in path.parts
            target = patch / path
            target.parent.mkdir(parents=True, exist_ok=True)
            data = reader.extractfile(entry).read()
            if entry.name in ("depbolt.toml", "CMakeLists.txt"):
                data = data.replace(b"1.1.0", b"1.1.1")
            target.write_bytes(data)
    updated = publish(patch, user="ci", key=other)
    cli("fetch")
    assert lock.read_bytes() == original
    cli("build", *flags)
    assert not paths and lock.read_bytes() == original
    cli("update", common)
    upgraded = tomllib.loads(lock.read_text())["packages"]
    assert upgraded[common]["version"] == "1.1.1"
    assert upgraded[common]["manifest-digest"] == updated
    assert upgraded[core] == packages[core]
    cli("fetch")
    cli("build", *flags)
    assert not paths
    print("Locked consumer kept 1.1.0, targeted upgrade built 1.1.1 with the same core.")

    if consumer:
        consumer(root, registry, env, paths, upgraded)

    # Force a second digest between the manifest PUT and the publisher's final GET.
    for file in [patch / "depbolt.toml", patch / "CMakeLists.txt"]:
        if file.exists():
            file.write_bytes(file.read_bytes().replace(b"1.1.1", b"1.1.2"))
    subprocess.run([test["binary"], "package"], cwd=patch, check=True)
    data = (patch / ".depbolt/packages" / f"{common}-1.1.2.tar.gz").read_bytes()
    event = dict(releases[1][0], version="1.1.2")
    corrupt.add(lambda: test["upload"](origin, event, data))
    publish(patch, user="ci", key=other, failure="conflicting after upload")
    assert not corrupt
    assert "1.1.2 conflict" in cli("info", common, "--registry", registry)
    print("Publisher detected a competing manifest before reporting success.")

    previous.update(status="retired", history=list(manifests.values()))
    assert "Retired" in approve(3)
    publish(patch, key=first, failure="no active")
    assert not any("/uploads/" in path for path in paths)
    current = lock.read_bytes()
    for pinned in (original, current):
        lock.write_bytes(pinned)
        cli("build", *flags)
        assert not paths and lock.read_bytes() == pinned

    # Only the historical core is still allowed. The new common must use the new key.
    previous["history"] = [manifests[core]]
    approve(4)
    lock.write_bytes(original)
    cli("fetch", "--offline", failure="unauthorized or revoked publisher key")
    assert not paths and lock.read_bytes() == original
    lock.write_bytes(current)
    cli("fetch", "--offline")
    assert not paths and lock.read_bytes() == current

    previous.pop("history")
    previous["status"] = "revoked"
    assert "Revoked" in approve(5)
    for pinned in (original, current):
        lock.write_bytes(pinned)
        cli("build", *flags, failure="unauthorized or revoked publisher key")
        assert not paths and lock.read_bytes() == pinned
    print("Retirement honored exact history. Revoked core blocked both offline graphs.")


def package(root, name, version, build, files, dependencies, links=""):
    source = root / name
    for path, contents in files.items():
        target = source / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(contents)
    (source / "depbolt.toml").write_text(f"""
schema-version = 1
[package]
name = "{name}"
version = "{version}"
description = "Sandbox test library"
license = "MIT"
{links}
[distribution]
include = {list(files)}
[build]
cpp-standard = 20
{build}
[dependencies]
{dependencies}
""")
    subprocess.run([test["binary"], "package"], cwd=source, check=True)
    doc = tomllib.loads((source / "depbolt.toml").read_text())
    event = {"schema-version": 1, "kind": "release", **doc["package"],
             "dependencies": doc["dependencies"]}
    return event, (source / ".depbolt/packages" / f"{name}-{version}.tar.gz").read_bytes(), source


def exercise(root, origin, registry, paths, corrupt, _payload):
    marker = root / "outside"
    marker.write_text("test data")
    core = package(root, "next-direction/probe-core", "0.1.0", """
kind = "cmake-library"
cmake-package = "Probe"
target = "Probe::core"
""", {
        "CMakeLists.txt": f"""
cmake_minimum_required(VERSION 3.20)
project(Probe LANGUAGES CXX)
if(EXISTS "{marker}" OR DEFINED ENV{{XDG_CACHE_HOME}})
    message(FATAL_ERROR "host data visible during package configuration")
endif()
add_library(core STATIC core.cpp)
install(TARGETS core EXPORT ProbeTargets ARCHIVE DESTINATION lib)
install(EXPORT ProbeTargets FILE ProbeConfig.cmake NAMESPACE Probe:: DESTINATION lib/cmake/Probe)
""",
        "core.cpp": "int answer() {\n    return 42;\n}\n",
    }, "", links='repository = "https://example.org/probe"\nhomepage = "https://example.org/"')
    api = package(root, "next-direction/probe-api", "1.1.0", """
kind = "header-only"
include-dir = "include"
""", {"include/probe.hpp": "#pragma once\nint answer();\n"},
                  '"next-direction/probe-core" = { version = "^0.1.0" }')
    main = b'#include <probe.hpp>\n\nint main() {\n    return answer() == 42 ? 0 : 1;\n}\n'
    verify(root, origin, registry, paths, corrupt, [core, api], main, "probe-")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable assertions")
    test["zot"]["run"](directory_mount=True, acceptance=lambda origin, payload:
                       test["check"](origin, payload, exercise))
