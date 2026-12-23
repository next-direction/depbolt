"""Probe vendor permissions and append-only discovery with synthetic OCI manifests on a disposable Zot."""
import concurrent.futures
import hashlib
import io
import json
from pathlib import Path
import secrets
import subprocess
import tarfile
import tempfile
import threading
import time
from urllib.parse import urljoin

import requests

IMAGE = "ghcr.io/project-zot/zot:v2.1.24-nonroot@sha256:972acf1fab87f0dbd9ea5096553bfa79823bf4959b6c48badd884dd1278938ad"
MEDIA = "application/vnd.oci.image.manifest.v1+json"
BASE = "/v2/depbolt/next-direction/demo-core/"
VENDORS = {"next-direction": ["alice", "ci"], "acme": ["bob"]}
USERS = {name: secrets.token_hex(18) for name in ("alice", "ci", "bob", "reader", "acme", "trust-admin")}


def docker(*args):
    return subprocess.check_output(["docker", *args], text=True).strip()


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def manifest(event):
    # A small empty config stands in for package data in this concurrency test.
    return json.dumps({
        "schemaVersion": 2, "mediaType": MEDIA,
        "config": {"mediaType": "application/vnd.oci.empty.v1+json",
                   "size": 2, "digest": digest(b"{}")},
        "layers": [], "annotations": {"dev.depbolt.event": event},
    }, sort_keys=True).encode()


def tag(data):
    return "v1-" + digest(data).split(":")[1]


def probe(origin):
    def request(method, path, user="alice", base=BASE, **kwargs):
        url = urljoin(origin + base, path)
        if not url.startswith(origin + base):
            raise ValueError("Unexpected registry URL")
        return requests.request(method, url, auth=(user, USERS[user]), timeout=10,
                                allow_redirects=False, **kwargs)

    for _ in range(50):
        try:
            response = request("POST", "blobs/uploads/")
            response.raise_for_status()
            break
        except requests.ConnectionError:
            time.sleep(0.1)
    else:
        raise RuntimeError("Zot did not start")
    request("PUT", response.headers["Location"], params={"digest": digest(b"{}")},
            headers={"Content-Type": "application/octet-stream"}, data=b"{}").raise_for_status()

    def check(user, base, method, path, expected, **kwargs):
        response = request(method, path, user=user, base=base, **kwargs)
        assert response.status_code == expected, (user, base, method, path, response.status_code)
        return response

    for vendor, publishers in VENDORS.items():
        base = f"/v2/depbolt/{vendor}/json/"
        owner = publishers[0]
        upload = check(owner, base, "POST", "blobs/uploads/", 202)
        check(owner, base, "PUT", upload.headers["Location"], 201,
              params={"digest": digest(b"{}")}, data=b"{}",
              headers={"Content-Type": "application/octet-stream"})
        headers = {"Content-Type": MEDIA}
        for user in USERS:
            allowed = user in publishers
            data = manifest(f"{vendor}/json:{user}")
            check(user, base, "PUT", "manifests/" + user, 201 if allowed else 403,
                  headers=headers, data=data)
            if not allowed:
                check(user, base, "POST", "blobs/uploads/", 403)
            else:
                check(user, base, "PUT", "manifests/" + user, 403,
                      headers=headers, data=manifest("replacement"))
                check(user, base, "DELETE", "manifests/" + digest(data), 403)
        for user in USERS:
            listed = check(user, base, "GET", "tags/list", 200).json()["tags"]
            assert set(listed) == set(publishers)
            for publisher in publishers:
                fetched = check(user, base, "GET", "manifests/" + publisher, 200,
                                headers={"Accept": MEDIA})
                assert fetched.content == manifest(f"{vendor}/json:{publisher}")
        print(f"{vendor}/json: writers {publishers}, all test accounts can read")
    check("alice", "/v2/depbolt/unassigned/json/", "POST", "blobs/uploads/", 403)

    def publish(data, user="alice"):
        response = request("PUT", "manifests/" + tag(data), data=data, user=user,
                           headers={"Content-Type": MEDIA})
        response.raise_for_status()
        assert response.headers["Docker-Content-Digest"] == digest(data)

    def discover():
        path = "tags/list?n=7"
        tags = set()
        while path:
            page = request("GET", path)
            page.raise_for_status()
            batch = page.json()["tags"]
            assert not tags.intersection(batch)
            tags.update(batch)
            path = page.links.get("next", {}).get("url")
        return tags

    expected = {}
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        for i in range(30):
            pair = [manifest(f"demo-core:0.1.{i}:{variant}") for variant in ("A", "B")]
            barrier = threading.Barrier(2)

            def worker(data, user):
                barrier.wait(timeout=10)
                publish(data, user)

            list(pool.map(worker, pair, VENDORS["next-direction"]))
            expected.update({tag(data): data for data in pair})

    assert len(expected) == 60
    assert discover() == set(expected)
    for data in expected.values():
        response = request("GET", "manifests/" + digest(data), headers={"Accept": MEDIA})
        response.raise_for_status()
        assert response.content == data
    print("30 concurrent pairs, 60 distinct tags, 60 manifests verified by digest")

    # A listing can miss an insertion before the cursor.
    first = request("GET", "tags/list?n=7")
    cursor = first.json()["tags"][-1]
    late = next(data for i in range(10000)
                if tag(data := manifest(f"late-{i}")) < cursor)
    publish(late)
    seen = set(first.json()["tags"])
    page = first
    while "next" in page.links:
        page = request("GET", page.links["next"]["url"])
        page.raise_for_status()
        seen.update(page.json()["tags"])
    print("Late insertion visible in current traversal:", tag(late) in seen)
    assert discover() == set(expected) | {tag(late)}
    print("Next complete traversal found all 61 tags")


def settings():
    repositories = {
        "depbolt/**": {"defaultPolicy": ["read"]},
        "depbolt/${username}/**": {"defaultPolicy": ["read", "create"]},
    }
    for vendor in VENDORS:
        repositories[f"depbolt/{vendor}/**"] = {
            "defaultPolicy": ["read"],
            "policies": [{"groups": [vendor], "actions": ["read", "create"]}],
        }
    return {
        "storage": {"rootDirectory": "/var/lib/registry"},
        "http": {
            "address": "0.0.0.0", "port": "15000",
            "auth": {"htpasswd": {"path": "/etc/zot/htpasswd"}},
            "accessControl": {
                "groups": {name: {"users": list(users)} for name, users in VENDORS.items()},
                "repositories": repositories,
            },
        },
    }


def credential(user, password):
    return subprocess.check_output(
        ["htpasswd", "-niB", user], input=(password + "\n").encode()
    ).strip() + b"\n"


def replace(path, data):
    temporary = path.with_suffix(".new")
    temporary.write_bytes(data)
    temporary.chmod(0o644)
    temporary.replace(path)


def probe_reload(origin, config, passwords, directory_mount):
    users = dict(USERS, newuser=secrets.token_hex(18))

    def status(user, vendor):
        return requests.post(f"{origin}/v2/depbolt/{vendor}/demo/blobs/uploads/",
                             auth=(user, users[user]), allow_redirects=False, timeout=10).status_code

    def expect(user, vendor, code):
        deadline = time.monotonic() + 8
        while True:
            try:
                result = status(user, vendor)
                if result == code:
                    return
            except requests.ConnectionError:
                result = "connection failed"
            if time.monotonic() >= deadline:
                raise AssertionError((user, vendor, result, code))
            time.sleep(0.25)

    expect("alice", "alice", 202)
    assert status("bob", "alice") == 403
    assert status("reader", "reader") == 202
    assert status("acme", "acme") == 403
    assert status("bob", "acme") == 202
    assert status("alice", "acme") == 403
    print("Personal namespaces and reserved organization verified")

    cfg = settings()
    members = cfg["http"]["accessControl"]["groups"]["acme"]["users"]
    original = passwords.read_bytes()
    extended = original + credential("newuser", users["newuser"])
    expect("newuser", "newuser", 401)
    if not directory_mount:
        members.append("alice")
        config.write_text(json.dumps(cfg))
        expect("alice", "acme", 202)
        members.remove("alice")
        config.write_text(json.dumps(cfg))
        expect("alice", "acme", 403)
        passwords.write_bytes(extended)
        expect("newuser", "newuser", 202)
        passwords.write_bytes(original)
        expect("newuser", "newuser", 401)
        print("Single files: in-place group and account changes verified")

    members.append("alice")
    replace(config, json.dumps(cfg).encode())
    replace(passwords, extended)
    if directory_mount:
        expect("alice", "acme", 202)
        expect("newuser", "newuser", 202)
        members.remove("alice")
        replace(config, json.dumps(cfg).encode())
        replace(passwords, original)
        expect("alice", "acme", 403)
        expect("newuser", "newuser", 401)
        expect("bob", "acme", 202)
        print("Directory: atomic grant and revocation verified for group and account")

        access = cfg["http"]["accessControl"]
        access["groups"]["publishers"] = {"users": ["alice", "bob"]}
        access["repositories"]["depbolt/${username}/**"] = {
            "defaultPolicy": ["read"],
            "policies": [{"groups": ["publishers"], "actions": ["read", "create"]}],
        }
        access["groups"]["project"] = {"users": ["ci"]}
        access["repositories"]["depbolt/project/**"] = {
            "defaultPolicy": ["read"],
            "policies": [{"groups": ["project"], "actions": ["read", "create"]}],
        }
        assert status("ci", "project") == 403
        replace(config, json.dumps(cfg).encode())
        expect("reader", "reader", 403)
        expect("alice", "alice", 202)
        expect("bob", "alice", 403)
        expect("ci", "ci", 403)
        expect("ci", "project", 202)
        expect("alice", "project", 403)
        expect("ci", "next-direction", 202)
        expect("acme", "acme", 403)
        access["groups"]["publishers"]["users"].remove("alice")
        replace(config, json.dumps(cfg).encode())
        expect("alice", "alice", 403)
        expect("alice", "next-direction", 202)
        print("Opt-in publishing, new organization and independent revocation verified")
    else:
        time.sleep(3)
        print("Single files after atomic replacement, group and account HTTP status:",
              status("alice", "acme"), status("newuser", "newuser"))


def descriptor(media_type, blob):
    return {"mediaType": media_type, "digest": digest(blob), "size": len(blob)}


def package_events(vendor, payload):
    fixture = json.loads(Path(__file__).with_name("remote-index.json").read_bytes())
    for item in fixture:
        event = item["config"]
        if event["name"] != "next-direction/demo-core" or event["version"] != "0.1.0":
            continue
        event["name"] = f"{vendor}/sample"
        config = json.dumps(event, sort_keys=True).encode()
        if event["kind"] == "release":
            layer = payload
            media = "application/vnd.depbolt.source.v1.tar+gzip"
        else:
            layer = b"{}"
            media = "application/vnd.oci.empty.v1+json"
        data = json.dumps({
            "schemaVersion": 2, "mediaType": MEDIA,
            "artifactType": "application/vnd.depbolt.event.v1",
            "config": descriptor("application/vnd.depbolt.event.config.v1+json", config),
            "layers": [descriptor(media, layer)],
        }, sort_keys=True).encode()
        yield data, config, layer


def probe_anonymous(origin, config):
    # Synthetic archive, no release schema or package extraction required.
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
        content = b"depbolt test"
        entry = tarfile.TarInfo("sample.txt")
        entry.size = len(content)
        archive.addfile(entry, io.BytesIO(content))
    payload = buffer.getvalue()
    headers = {"Content-Type": MEDIA}
    cfg = settings()
    cfg["http"]["accessControl"]["repositories"]["depbolt/0-trust"] = {
        "defaultPolicy": ["read"],
        "policies": [{"users": ["trust-admin"], "actions": ["read", "create", "update"]}],
    }
    for policy in cfg["http"]["accessControl"]["repositories"].values():
        policy["anonymousPolicy"] = ["read"]

    with requests.Session() as client:
        client.trust_env = False
        def call(method, path, **kwargs):
            return client.request(method, origin + "/v2/" + path, timeout=10,
                                  allow_redirects=False, **kwargs)

        assert call("GET", "_catalog").status_code == 401
        replace(config, json.dumps(cfg).encode())
        for _ in range(40):
            if call("GET", "_catalog").status_code == 200:
                break
            time.sleep(0.2)
        else:
            raise AssertionError("Anonymous catalog unavailable")

        base = "depbolt/0-trust/"
        admin = ("trust-admin", USERS["trust-admin"])
        publisher = ("alice", USERS["alice"])
        assert call("POST", base + "blobs/uploads/").status_code == 401
        assert call("POST", base + "blobs/uploads/", auth=publisher).status_code == 403
        upload = call("POST", base + "blobs/uploads/", auth=admin)
        assert upload.status_code == 202, upload.status_code
        url = urljoin(origin, upload.headers["Location"])
        assert url.startswith(origin + "/v2/" + base)
        result = client.put(url, auth=admin, data=b"{}", params={"digest": digest(b"{}")},
                            headers={"Content-Type": "application/octet-stream"},
                            timeout=10, allow_redirects=False)
        assert result.status_code == 201
        path = base + "manifests/timestamp"
        for revision in ("first", "second"):
            data = manifest(revision)
            assert call("PUT", path, data=data, headers=headers, auth=publisher).status_code == 403
            assert call("PUT", path, data=data, headers=headers, auth=admin).status_code == 201
            assert call("GET", path).content == data
        assert call("POST", "depbolt/next-direction/sample/blobs/uploads/", auth=admin).status_code == 403
        print("Trust repository updates restricted to its administrator, anonymous reads verified")

        for vendor in ("alice", "next-direction"):
            repo = f"depbolt/{vendor}/sample"
            base = repo + "/"
            auth = ("alice", USERS["alice"])
            entries = list(package_events(vendor, payload))
            assert len(entries) == 4
            blobs = {blob for _, metadata, layer in entries for blob in (metadata, layer)}
            for blob in blobs:
                upload = call("POST", base + "blobs/uploads/", auth=auth)
                assert upload.status_code == 202
                url = urljoin(origin, upload.headers["Location"])
                assert url.startswith(origin + "/v2/" + base)
                result = client.put(url, auth=auth, data=blob, params={"digest": digest(blob)},
                                    headers={"Content-Type": "application/octet-stream"},
                                    timeout=10, allow_redirects=False)
                assert result.status_code == 201
            expected = {}
            for data, metadata, layer in entries:
                put = call("PUT", base + "manifests/" + tag(data), data=data,
                           headers=headers, auth=auth)
                assert put.status_code == 201, (put.status_code, put.text)
                assert put.headers["Docker-Content-Digest"] == digest(data)
                expected[tag(data)] = (data, metadata, layer)
            assert repo in call("GET", "_catalog").json()["repositories"]
            listing = call("GET", base + "tags/list").json()
            assert listing["name"] == repo and sorted(listing["tags"]) == sorted(expected)
            for name in listing["tags"]:
                data, metadata, layer = expected[name]
                for ref in (name, "sha256:" + name[3:]):
                    response = call("GET", base + "manifests/" + ref, headers={"Accept": MEDIA})
                    assert response.status_code == 200 and response.content == data
                    assert response.headers["Content-Type"].split(";")[0] == MEDIA
                    assert tag(response.content) == name
                doc = response.json()
                for desc, blob in [(doc["config"], metadata), (doc["layers"][0], layer)]:
                    result = call("GET", base + "blobs/" + desc["digest"])
                    assert result.status_code == 200 and result.content == blob
                    assert len(result.content) == desc["size"]
                    assert digest(result.content) == desc["digest"]
            assert call("POST", base + "blobs/uploads/").status_code == 401
            assert call("PUT", base + "manifests/extra", data=data, headers=headers).status_code == 401
            assert call("DELETE", base + "manifests/" + digest(data)).status_code == 401
            print(repo, "anonymous catalog, v1 release, yank, unyank and blobs verified, writes denied")

    return payload


def run(directory_mount, acceptance=None):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory) / "zot"
        root.mkdir(mode=0o755)
        root.chmod(0o755)
        config = root / "config.json"
        passwords = root / "htpasswd"
        replace(config, json.dumps(settings()).encode())
        replace(passwords, b"".join(credential(*pair) for pair in USERS.items()))
        mounts = (["-v", f"{root}:/etc/zot:ro"] if directory_mount else
                  ["-v", f"{config}:/etc/zot/config.json:ro",
                   "-v", f"{passwords}:/etc/zot/htpasswd:ro"])
        container = docker("run", "-d", "--pull=never", "--cap-drop=ALL",
                           "--security-opt=no-new-privileges", "-v", "/var/lib/registry",
                           "-p", "127.0.0.1::15000", *mounts, IMAGE)
        try:
            origin = "http://" + docker("port", container, "15000/tcp")
            if not directory_mount:
                probe(origin)
            probe_reload(origin, config, passwords, directory_mount)
            if directory_mount:
                payload = probe_anonymous(origin, config)
                if acceptance:
                    acceptance(origin, payload)
        finally:
            docker("rm", "-fv", container)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable assertions")
    run(directory_mount=False)
    run(directory_mount=True)
