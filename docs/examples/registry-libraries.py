"""Publish generated libraries to disposable Zot and test a library consumer offline."""
from pathlib import Path
import json
import runpy
import subprocess
import tomllib

sandbox = runpy.run_path(str(Path(__file__).with_name("registry-sandbox.py")))
test = sandbox["test"]


def check_library(root, registry, env, paths, packages):
    source = root / "native"
    for name in ["include", "src", "tests", ".depbolt"]:
        (source / name).mkdir(parents=True, exist_ok=True)
    (source / ".depbolt/config.toml").write_text(f'[registries.local]\nurl = "{registry}"\n')
    (source / "depbolt.toml").write_text("""schema-version = 1
[package]
name = "test/native"
version = "1.0.0"
[build]
kind = "library"
cpp-standard = 20
[dependencies]
"next-direction/probe-api" = {version = "^1.1.0", registry = "local"}
""")
    (source / "include/root.hpp").write_text("int compute();\n")
    (source / "src/root.cpp").write_text("""#include <probe.hpp>

int compute() {

    return answer();
}
""")
    (source / "tests/case.cpp").write_text("""#include <root.hpp>

int main() {

    return compute() != 42;
}
""")
    subprocess.run([test["binary"], "update"], cwd=source, env=env, check=True)
    lock = source / "depbolt.lock"
    original = lock.read_bytes()
    assert tomllib.loads(original.decode())["packages"] == packages
    paths.clear()
    command = [test["binary"], "test", "--allow-package-builds", "--offline", "--locked",
               "--export-compile-commands"]
    subprocess.run(command, cwd=source, env=env, check=True)
    editor = source / ".depbolt/build/debug/editor"
    entries = json.loads((editor / "compile_commands.json").read_text())
    assert {Path(row["file"]).name for row in entries} == {"root.cpp", "case.cpp"}
    assert all("libraries-work" not in row["command"] for row in entries)
    assert list(editor.glob("include-*/probe.hpp"))
    with (source / "tests/case.cpp").open("a") as stream:
        stream.write("\n")
    warm = subprocess.run(command, cwd=source, env=env, check=True, stderr=subprocess.PIPE, text=True)
    assert "Cache hit next-direction/probe-core" in warm.stderr, warm.stderr
    assert "Cache hit next-direction/probe-api" in warm.stderr, warm.stderr
    assert not paths and lock.read_bytes() == original

    # Keep a dependency warning out of the root's strict policy.
    manifest = source / "depbolt.toml"
    base = manifest.read_text()

    def checked_build(warnings, sanitizer, expected):
        manifest.write_text(base + f"""
[profile.checked]
inherits = "debug"
project-warnings = {json.dumps(warnings)}
cxxflags = ["-Wall", "-Wextra", "-Wpedantic", "-Wconversion", "-Wshadow",
            "-fsanitize={sanitizer}", "-fno-omit-frame-pointer", "-fno-sanitize-recover=all"]
ldflags = ["-fsanitize={sanitizer}"]
""")
        run = subprocess.run([*command, "--profile", "checked"], cwd=source, env=env,
                             check=True, stderr=subprocess.PIPE, text=True)
        # The second invocation upgrades only the API. Both core variants are warm.
        core = "hit" if packages["next-direction/probe-api"]["version"] == "1.1.1" else expected
        assert f"Cache {core} next-direction/probe-core" in run.stderr, run.stderr
        assert f"Cache {expected} next-direction/probe-api" in run.stderr, run.stderr
        database = source / ".depbolt/build/profiles/checked/editor/compile_commands.json"
        for row in json.loads(database.read_text()):
            assert ("-Werror" in row["command"]) == bool(warnings)
        assert not paths and lock.read_bytes() == original

    checked_build(["-Werror"], "undefined", "miss")
    with (source / "tests/case.cpp").open("a") as stream:
        stream.write("// test-only edit\n")
    checked_build(["-Werror"], "undefined", "hit")
    checked_build([], "undefined", "hit")
    checked_build([], "signed-integer-overflow", "miss")
    manifest.write_text(base)

    # A local library pulls an external release into a sibling's test graph.
    workspace = root / "group"
    helper = workspace / "helper"
    checked = workspace / "checked"
    (workspace / "helper/include").mkdir(parents=True, exist_ok=True)
    (workspace / "depbolt-workspace.toml").write_text(
        'members = ["checked", "helper"]\nprefer-local = true\n')
    (helper / "depbolt.toml").write_text("""schema-version = 1
[package]
name = "test/helper"
version = "1.0.0"
[build]
kind = "header-only"
include-dir = "include"
cpp-standard = 20
[dependencies]
"next-direction/probe-api" = { version = "^1.1.0", registry = "local" }
""")
    for folder in ["include", "tests", ".depbolt"]:
        (checked / folder).mkdir(parents=True, exist_ok=True)
    (checked / ".depbolt/config.toml").write_text(f'[registries.local]\nurl = "{registry}"\n')
    (checked / "depbolt.toml").write_text("""schema-version = 1
[package]
name = "test/checked"
version = "1.0.0"
[build]
kind = "header-only"
include-dir = "include"
cpp-standard = 20
[dev-dependencies]
"test/helper" = "^1.0.0"
""")
    (checked / "tests/test.cpp").write_text("""#include <probe.hpp>

int main() {

    return answer() != 42;
}
""")

    def run(*args):
        subprocess.run([test["binary"], *args], cwd=checked, env=env, check=True)

    run("update")
    run("fetch")
    pinned = (checked / "depbolt.lock").read_bytes()
    graph = tomllib.loads(pinned.decode())["packages"]
    assert graph.pop("test/helper")["path"] == "../helper" and graph == packages
    paths.clear()
    run("build", "--locked", "--offline")
    run("test", "--locked", "--offline", "--allow-package-builds")
    assert not paths and (checked / "depbolt.lock").read_bytes() == pinned

    # Add a new local edge while retaining already verified remote releases.
    extra = workspace / "extra"
    (extra / "include").mkdir(parents=True, exist_ok=True)
    (extra / "depbolt.toml").write_text((helper / "depbolt.toml").read_text()
        .split("[dependencies]")[0].replace("test/helper", "test/extra"))
    (workspace / "depbolt-workspace.toml").write_text(
        'members = ["checked", "helper", "extra"]\nprefer-local = true\n')
    existing = (checked / "depbolt.toml").read_text()
    run("add", "test/extra", "--version", "^1.0.0", "--offline")
    run("update", "--incremental", "--offline")
    run("fetch", "--offline")
    updated = tomllib.loads((checked / "depbolt.lock").read_text())["packages"]
    assert updated.pop("test/extra")["path"] == "../extra"
    assert updated == tomllib.loads(pinned.decode())["packages"] and not paths
    (checked / "depbolt.toml").write_text(existing)

    # Select a sibling, then use an explicit alias to switch to the signed release.
    sibling = workspace / "sibling"
    (sibling / "include").mkdir(parents=True, exist_ok=True)
    (sibling / "depbolt.toml").write_text("""schema-version = 1
[package]
name = "next-direction/probe-api"
version = "1.1.0"
[build]
kind = "header-only"
include-dir = "include"
cpp-standard = 20
""")
    group = workspace / "depbolt-workspace.toml"
    group.write_text('members = ["checked", "helper", "sibling"]\nprefer-local = true\n')
    manifest = checked / "depbolt.toml"
    previous = manifest.read_text()
    local = previous.split("[dev-dependencies]")[0] + '[dependencies]\n"next-direction/probe-api" = "^1.1.0"\n'
    manifest.write_text(local)
    run("update", "--offline")
    lock = checked / "depbolt.lock"
    assert tomllib.loads(lock.read_text())["packages"]["next-direction/probe-api"]["path"] == "../sibling"
    manifest.write_text(local.replace('"^1.1.0"', '{ version = "^1.1.0", registry = "local" }'))
    run("update")
    assert tomllib.loads(lock.read_text())["packages"] == packages
    run("fetch", "--offline")
    manifest.write_text(previous)


def exercise(root, origin, registry, paths, corrupt, _payload):
    package = sandbox["package"]
    core = package(root, "next-direction/probe-core", "0.1.0", 'kind = "library"', {
        "include/core.hpp": "int base();\n",
        "src/core.cpp": "int base() {\n    int unused = 0;\n    return 41;\n}\n",
    }, "", links='repository = "https://example.org/probe"\nhomepage = "https://example.org/"')
    api = package(root, "next-direction/probe-api", "1.1.0", 'kind = "library"', {
        "include/probe.hpp": "int answer();\n",
        "src/probe.cpp": "#include <core.hpp>\n\nint answer() {\n\n    return base() + 1;\n}\n",
    }, '"next-direction/probe-core" = { version = "^0.1.0" }')
    main = b"#include <probe.hpp>\n\nint main() {\n\n    return answer() != 42;\n}\n"
    sandbox["verify"](root, origin, registry, paths, corrupt, [core, api], main,
                      "probe-", check_library)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable assertions")
    test["zot"]["run"](directory_mount=True, acceptance=lambda origin, payload:
                       test["check"](origin, payload, exercise))
