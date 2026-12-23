"""Test reviewed archives with a disposable Zot or read-only from the central registry."""
import argparse
import os
import re
import sys
from pathlib import Path
import runpy
import shutil
import subprocess
import tarfile
import tempfile
import tomllib

test = runpy.run_path(str(Path(__file__).with_name("registry-acceptance.py")))
binary = test["binary"]
zot = test["zot"]
packages = Path("depbolt-packages").resolve()
consumer = packages / "tests/consumer"
central = "https://registry.depbolt.dev/depbolt"
versions = {"fmt": "11.2.0", "json": "3.12.0", "spdlog": "1.15.3",
            "catch2": "3.8.1", "zlib": "1.4.0"}


def exercise(work, live):
    subprocess.run([packages / "scripts/packages.py", "init", "--offline", "--depbolt", binary],
                   check=True)
    archives = {name: packages / ".work/packages" / f"{name}-{version}.tar.gz"
                for name, version in versions.items()}
    digests = {name: test["digest"](path.read_bytes()) for name, path in archives.items()}
    app = work / "online"
    cache = work / "cache"
    env = dict(os.environ, HOME=str(work), XDG_STATE_HOME=str(work / "state"),
               XDG_CACHE_HOME=str(cache))
    env.pop("SSH_AUTH_SOCK", None)

    def cli(directory, *args):
        return subprocess.check_output([binary, *args], cwd=directory, env=env,
                                       timeout=600, text=True)

    variants = {}

    def build(directory, *flags):
        run = subprocess.run([binary, "test", "--locked", "--allow-package-builds", *flags],
                             cwd=directory, env=env, capture_output=True, timeout=600, text=True)
        print(run.stderr, file=sys.stderr, flush=True)
        run.check_returncode()
        result = run.stdout
        ids = dict(re.findall(r"^Compatibility ID (depbolt/\w+): ([0-9a-f]{64})$",
                              run.stderr, re.MULTILINE))
        assert set(ids) == {f"depbolt/{name}" for name in versions}, ids
        if variants:
            assert variants == ids, (variants, ids)
        variants.update(ids)
        assert "100% tests passed" in result and "curated.cmake" in result, result

    def verify(registry, manifests=None, paths=None):
        assert not cache.exists() and not (work / "state").exists()
        for folder in ("src", "tests"):
            shutil.copytree(consumer / folder, app / folder)
        text = (consumer / "depbolt.toml").read_text()
        assert "depbolt/fmt" not in tomllib.loads(text)["dependencies"]
        if not live:
            (app / ".depbolt").mkdir()
            (app / ".depbolt/config.toml").write_text(f'[registries.local]\nurl = "{registry}"\n')
            for name, version in versions.items():
                text = text.replace(f'"depbolt/{name}" = "{version}"',
                                    f'"depbolt/{name}" = {{ version = "{version}", registry = "local" }}')
            cli(app, "trust", "init", work / "roots.json", "--registry", registry)
        (app / "depbolt.toml").write_text(text)
        cli(app, "update")
        lock = app / "depbolt.lock"
        pinned = lock.read_bytes()
        pins = tomllib.loads(pinned.decode())["packages"]
        assert set(pins) == {f"depbolt/{name}" for name in versions}, pins
        for name, version in versions.items():
            pin = pins[f"depbolt/{name}"]
            assert pin["version"] == version and pin["index"] == registry, pin
            assert pin["archive-digest"] == digests[name], pin
            if manifests is not None:
                assert pin["manifest-digest"] == manifests[name], pin
        if paths is not None:
            paths.clear()
        cli(app, "fetch")
        for name, digest in digests.items():
            if paths is not None:
                assert any(path.endswith("/blobs/" + digest) for path in paths), paths
            cached, = cache.rglob(digest[7:])
            assert cached.read_bytes() == archives[name].read_bytes()
            print("Verified", name, digest, flush=True)
        build(app)
        assert lock.read_bytes() == pinned
        print("Fresh client passed CTest", flush=True)

    def online(root, origin, registry, paths, corrupt, payload):
        manifests = {}
        for name, archive in archives.items():
            source = root / name
            with tarfile.open(archive, "r:gz") as reader:
                reader.extractall(source, filter="data")
            published = subprocess.run(
                [binary, "publish", "--registry", registry, "--username", "alice", "--password-stdin"],
                cwd=source, input=zot["USERS"]["alice"] + "\n", text=True, capture_output=True,
                env=dict(os.environ, XDG_CACHE_HOME=str(root / "publisher-cache")), timeout=60)
            assert published.returncode == 0 and "publish verified" in published.stderr, published.stderr
            manifests[name] = published.stderr.split("manifest=")[-1].strip()
        subprocess.run([binary.with_name("depbolt-trust"), "refresh", registry, ".", ".", "state"],
                       cwd=root, check=True, timeout=30)
        for file in ("ca.pem", "roots.json"):
            shutil.copyfile(root / file, work / file)
        env.update(SSL_CERT_FILE=str(work / "ca.pem"), NO_PROXY="127.0.0.1")
        verify(registry, manifests, paths)

    if live:
        verify(central)
    else:
        zot["VENDORS"]["depbolt"] = ["alice"]
        zot["run"](directory_mount=True, acceptance=lambda origin, payload:
                   test["check"](origin, payload, online, vendors=("depbolt",)))

    offline = work / "offline"
    offline.mkdir()
    for name in ("depbolt.toml", "depbolt.lock"):
        shutil.copyfile(app / name, offline / name)
    for name in ("src", "tests"):
        shutil.copytree(app / name, offline / name)
    if not live:
        (offline / ".depbolt").mkdir()
        shutil.copyfile(app / ".depbolt/config.toml", offline / ".depbolt/config.toml")
    build(offline, "--offline")
    assert (offline / "depbolt.lock").read_bytes() == (app / "depbolt.lock").read_bytes()
    print("Clean offline build and CTest passed, lock unchanged")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", action="store_true", help="read central releases without publishing")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        exercise(Path(directory), args.live)
