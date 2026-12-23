# Developing and testing depbolt

Run commands from the depbolt repository root on Linux x86_64. Start with [installation](book/getting-started/installation.md) and the [handbook](book/README.md). The [chapter list](book/SUMMARY.md) controls navigation. The [specifications](spec/) define the formats and behavior under test.

| Goal | What you need beyond the checkout |
|---|---|
| [Build and run default tests](#local-checks) | Rust 1.90+, Git with SHA-256 support, build tools and loopback access |
| [Test local registries](#disposable-zot) | Docker, pinned Zot image, Python and test tools. The scripts generate accounts and keys. |
| [Exercise the worker in Compose](#compose-worker) | Optional infrastructure checkout |
| [Build reviewed upstream packages](#curated-libraries) | Optional packages checkout and reviewed source archives |
| [Check the public catalog](#website-catalog) | Anonymous HTTPS access to the central registry |

The default tests and [Linux CI](../.github/workflows/ci.yml) work from a standalone checkout. Do not supply production credentials to test scripts.

## Source layout

| Module | Responsibility |
|---|---|
| [cli](../src/cli/mod.rs) | Commands and diagnostics |
| [project](../src/project/mod.rs) | Discovery, creation and updates |
| [manifest](../src/project/manifest/mod.rs) | Parse, validate and edit project requirements |
| [lockfile](../src/project/lockfile/mod.rs) | Read and validate graphs and write atomically |
| [resolver](../src/resolver/mod.rs) | Git and path graphs, requirements and PubGrub selection |
| [registry](../src/registry/mod.rs) | Local and Zot indexes, distribution and verification |
| [sources](../src/sources/mod.rs) | Select, acquire and prepare locked sources |
| [git_source](../src/git_source/mod.rs) | Git refs, bare cache and snapshots |
| [build](../src/build/mod.rs) | Toolchain detection, CMake and build orchestration |
| [process](../src/process.rs) | External processes |

During `depbolt update`, [project::update](../src/project/update.rs) reads the project and invokes the [graph resolver](../src/resolver/graph.rs). [Project configuration](../src/project/config.rs) maps registries for [PubGrub](../src/resolver/solve.rs). The resolver uses [source acquisition](../src/sources/acquire.rs) to obtain the selected sources. Only after successful resolution does the project write the lockfile.

## Third-party licenses

The [MIT license](../LICENSE) covers depbolt's own code. This checkout includes the Cargo dependency declarations and lockfile. Cargo fetches the Rust dependencies separately. The C++ libraries in the registry are separate downloads too.

To inspect the declared licenses for the Linux build, run the following from the repository root with Cargo and Python 3 installed.

```sh
cargo metadata --locked --format-version 1 --filter-platform x86_64-unknown-linux-gnu |
  python3 -c 'import json, sys
for p in json.load(sys.stdin)["packages"]:
    print(p["name"], p["version"], p["license"] or p["license_file"] or "REVIEW")'
```

This list includes depbolt and build dependencies. Before distributing an executable or container, check which components it actually ships, including native libraries and base image files. Use the release target and features. Include required license texts, copyright notices and attributions. For components distributed under MPL 2.0, tell recipients where to obtain the corresponding source, including any modifications. See the [Mozilla distribution FAQ](https://www.mozilla.org/en-US/MPL/2.0/FAQ/).

For registry packages, read the license in the exact source archive. The manifest's `license` field summarizes the package license. Check bundled files for additional notices even when the build uses an external dependency. For example, spdlog 1.15.3 includes the fmt license in `include/spdlog/fmt/bundled/format.h`. Preserve these notices when repackaging sources.

## Local checks

With Rust, rustfmt, Clippy and Git run

```sh
cargo fmt --all -- --check
cargo check --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked
```

Some tests open local sockets. Ignored tests exercise additional tools. To include native builds and controlled HTTPS tests, install both [compiler families](spec/toolchain.md), CMake, CTest, Ninja, Python 3 and OpenSSL. Use Git with HTTPS support. Put system tools first if other installations shadow them.

```sh
cargo test --locked
cargo test --locked --test build -- --include-ignored
cargo test --locked --test registry_config -- --include-ignored
cargo test --locked --lib toolchain::tests::installed_toolchain -- --ignored
bash tests/fixtures/https-git-cache.sh
```

The Git and TLS fixtures use local test sources. See the [Git checks](spec/git-sources.md#verification) for expected failures. For a separate online smoke test, review the [script](../tests/fixtures/real-packages.sh) before running it. It fetches pinned nlohmann/json and fmt commits and executes fmt's CMake build on the host. Expect `answer=42` and an unchanged lock in a temporary project with its own cache.

```sh
bash tests/fixtures/real-packages.sh
```

In GitHub Actions this network test requires a manual run with `online_smoke`. Pushes to main and pull requests run the controlled tests automatically.

## Registry tests

### Archives and development sources

```sh
cargo test --locked --test distribution
cargo test --locked --lib registry::distribution
```

These checks exercise SHA-256 Git replacements, live paths, changed requirements, archive limits, malformed entries, metadata mismatches and reproducibility across local configurations. With Bash, GNU tar, gzip and coreutils, `bash docs/examples/source-archive-check.sh` also checks that timestamps and permissions leave the fixture digest unchanged while adding a source byte changes it.

### Index data

```bash
python3 -m json.tool docs/examples/remote-index.json >/dev/null
```

Only the individual `config` objects in [remote-index.json](examples/remote-index.json) represent Zot data. The surrounding array, digests and licenses are synthetic. Three releases, two yanks and one unyank leave an active yank on `next-direction/demo-core` 0.1.0.

- `cargo test --locked --lib registry::event` validates the six configs and rejects duplicate keys, invalid licenses and invalid inactive target branches.
- `cargo test --locked --lib registry::index` checks all 120 orderings of the five demo-core events and a conflicting release. Only 0.1.1 remains available. A foreign package must invalidate the entire index.
- `cargo test --locked --lib registry::search` checks case-insensitive name matching and SemVer order including prereleases.

### Catalog and pagination

```bash
cargo test --locked --lib registry::zot
```

The [client](../src/registry/zot/mod.rs) uses HTTPS without automatic redirects, a 30-second request timeout and local limits of 10,000 pages and 64 MiB total JSON for lists. Loopback fixtures cover empty intermediate pages, changing page sizes, duplicate tags and continuation using the last unfiltered tag. Reject unexpected origins, cycles, wrong repository names, malformed reserved tags and HTTP failures without partial results.

### OCI manifests by tag

```bash
cargo test --locked --lib registry::zot::tests::manifests
```

The [manifest tests](../src/registry/zot/tests/manifests.rs) reject even one added newline despite a matching digest header. Reject incorrect media types, ambiguous headers, invalid descriptors and layer counts even with a correct hash. Manifests and configs each have a 4 MiB limit.

### Package indexes and search

```bash
cargo test --locked --lib registry::zot::tests::packages
```

The [package tests](../src/registry/zot/tests/packages.rs) recalculate OCI digests around synthetic configs. Expect 0.1.0 yanked and 0.1.1 available. Wrong sizes, inconsistent headers, same-length tampering, foreign names and mismatched layers must abort. Reject blank searches before fetching. Read each matching name once, omit packages without available releases and discard partial results on failure.

### Resolution and cache

```sh
cargo test --locked --lib project::config::tests
cargo test --locked --lib registry::zot::tests::packages
cargo test --locked --test registry_config
cargo test --locked --test project remove_only_deletes_the_requested_vendor
```

The [resolver tests](../src/project/config/tests.rs) cover origins, redirects, features, Linux targets, yanks and backtracking on source or linkage conflicts. Unknown external URLs must receive no requests. Fresh tag lists expose new yanks. Tampered cache bytes must fail even at the same size. Failed updates preserve the lock.

## Disposable Zot

Use Docker on Linux, Python 3.11+ with requests, htpasswd (apache2-utils), OpenSSL 3, OpenSSH client tools, GCC, CMake, Ninja, Git and loopback sockets. Pull the exact image selected by the [fixture](examples/registry-events.py) first.

```sh
image=$(/usr/bin/python3 -c 'import runpy; print(runpy.run_path("docs/examples/registry-events.py")["IMAGE"])')
docker pull "$image"
PATH=/usr/bin:$PATH python3 docs/examples/registry-events.py
```

The script creates temporary Zot instances with synthetic accounts and removes test containers and volumes afterwards.

### Concurrent writes

A tag cannot serve as an exclusive lock. Concurrent initial PUTs to the same tag could both succeed with Zot 2.1.24 and read/create permissions. Conditional headers did not prevent replacement when updates were allowed. The [protocol](spec/registry.md#concurrent-publication-and-recovery) therefore gives each distinct manifest its own tag.

The fixture uploads 60 synthetic manifests concurrently in pairs under different tags and checks every byte. Inserting a tag before a pagination cursor can hide it until the next complete scan. That scan must return 61 tags.

### Vendor permissions

Authenticated readers may list and fetch. Alice and CI can create under `next-direction`, Bob under `acme`. Overwrite, deletion and unassigned vendor writes must return 403. Explicit `depbolt/acme/**` takes precedence over the personal username rule. An account named `acme` gains no organizational write access by name alone.

The fixture also exercises personal creation restricted to a publisher group, live addition of the `project` organization and independent removal of personal access. For atomic file replacement, mount a dedicated directory read-only at `/etc/zot`. A direct file mount can keep the old inode after rename. Configuration and password files reload independently. Verify new requests after changes. Expect 202 for allowed upload starts, 403 without permission and 401 after account removal. Existing uploads and API keys are outside this check.

### Anonymous access

The public test profile enables anonymous reads and personal writes for registered users outside reserved namespaces. For `alice/sample` and `next-direction/sample`, verify catalog, tags, identical manifests by tag and digest and descriptor sizes and digests for configs, archives and empty layers. Anonymous upload, manifest PUT and deletion must return 401.

### Resolution and locked downloads

```sh
cargo build --locked
PATH=/usr/bin:$PATH cargo test --locked --test registry_config -- --include-ignored
bash docs/examples/source-archive-check.sh
PATH=/usr/bin:$PATH python3 docs/examples/registry-acceptance.py
```

The [acceptance test](examples/registry-acceptance.py) runs Zot behind a local HTTPS proxy with a CA scoped to test clients. Search finds two packages. Info reports digests, yanks and conflicts without downloading archives. Check schema 7 with a redirect and explicit transitive origin. Altered mappings or edges fail before archive retrieval.

Verify that only `trust-admin` can create and replace `depbolt/0-trust:current`. Both states must be anonymously readable. Anonymous writes return 401, publisher writes there and administrator uploads to the test vendor return 403.

Overwriting a release tag returns 403. A yank prevents new selection. An empty-cache fetch for two packages uses six digest GETs and two trust GETs. Offline reads make no requests. Reject tampered downloads without caching them and reject modified cache entries. A second release digest removes the conflicted version from search while preserving the original lock. Extraction must reject synthetic archives missing valid manifests.

### Linux keyring

After `cargo build --locked`, run `bash docs/examples/registry-keyring.sh` with libsecret-tools, gnome-keyring and dbus-daemon. The [fixture](examples/registry-keyring.sh) creates an isolated home and D-Bus session. It checks saving, replacement, separation by username and prefix, publisher lookup and logout. A missing test anchor stops execution after lookup and before HTTP access.

### Bubblewrap and CI

Use `/usr/bin/bwrap` with `--disable-userns` support and permission to create user namespaces. The [Ubuntu 24.04 workflow](../.github/workflows/ci.yml) probes namespace creation first. If Ubuntu's restriction blocks it, the disposable runner loads a profile allowing user namespaces for that executable and probes again. Failure stops CI. depbolt never changes host policy.

```sh
cargo build --locked
PATH=/usr/bin:$PATH python3 docs/examples/registry-sandbox.py
PATH=/usr/bin:$PATH python3 docs/examples/registry-libraries.py
```

The [library test](examples/registry-libraries.py) publishes two generated libraries in disposable Zot. An application and a third library consume them offline before and after a targeted upgrade. A workspace test resolves an external dependency through a local test helper and switches from a sibling checkout to a signed release.

The [sandbox test](examples/registry-sandbox.py) packages a header library and a transitive static library. It checks host data exclusion during CMake configuration. See [isolation limits](spec/build.md#linux-isolation-for-zot).

## Trust worker

Use the [disposable Zot setup](#disposable-zot). Review the [trust contract](spec/trust.md) and [role guide](book/dependencies/trust.md).

```sh
cargo build --locked
cargo test --locked --lib registry::zot::trust
PATH=/usr/bin:$PATH python3 docs/examples/registry-trust.py
```

Rust tests check seven-day expiry, renewal from authentic history, future issuance and wrong anchors. The [worker fixture](examples/registry-trust.py) uses temporary keys, isolated XDG state and a local HTTPS proxy. Verify pin import, stable first observations, rejection of policy approval by a Snapshot key, recovery after HTTP 503 before manifest PUT, root changes, retirement, revocation and rejection of tampering and rollback. Offline requests must never reach the proxy.

### Compose worker

This optional test needs Docker Compose v2 and a checkout of [depbolt-infrastructure](https://github.com/next-direction/depbolt-infrastructure) at `depbolt-infrastructure/` inside the root. Skip it if you lack repository access. Normal CI uses the preceding standalone test.

```sh
docker build --network=none -f Dockerfile.trust -t depbolt-trust:check target/debug
DEPBOLT_TRUST_IMAGE=depbolt-trust:check PATH=/usr/bin:$PATH python3 docs/examples/registry-trust.py
```

The fixture copies Compose files into a temporary project. Only the test uses the local CA, host networking for the loopback proxy and the test user's UID and GID. The read-only worker must repair a replayed publication and pass its health check.

### Prepare a worker image

Use the Compose setup on Linux with the target architecture and compatible glibc. The Dockerfile copies only the binary. This Bash sequence generates disposable keys as UID 65532, verifies the image against temporary Zot and exports it without overwriting an existing archive.

```bash
(
  set -euo pipefail
  cargo build --locked --release --bin depbolt-trust
  tag=depbolt-trust:local-$(sha256sum target/release/depbolt-trust | cut -c1-16)
  docker build --network=none -f Dockerfile.trust -t "$tag" target/release
  docker image inspect --format '{{.Id}} {{.Os}}/{{.Architecture}} {{.Config.User}}' "$tag"
  docker run --rm --network none --read-only --cap-drop ALL --security-opt no-new-privileges \
    --tmpfs /bootstrap:rw,nosuid,nodev,noexec,uid=65532,gid=65532,mode=0700 \
    "$tag" init worker /bootstrap/secrets
  DEPBOLT_TRUST_IMAGE="$tag" PATH=/usr/bin:$PATH python3 docs/examples/registry-trust.py
  file=target/${tag/:/-}.tar.gz
  set -C
  docker image save "$tag" | gzip -n > "$file"
  gzip -t "$file"
  sha256sum "$file"
)
```

Transfer just the archive through a trusted channel. Compare SHA-256 before `docker image load -i`. Verify image ID and architecture before starting. Operators can follow `registry/trust.md` in the infrastructure repository.

## Package signatures and minimum age

Use the [Zot](#disposable-zot) and [Bubblewrap](#bubblewrap-and-ci) setup. The fixtures start a private SSH agent with temporary keys, TUF chain and isolated client state.

```sh
cargo build --locked
cargo test --locked --lib registry::zot
cargo test --locked --lib age_filter
PATH=/usr/bin:$PATH python3 docs/examples/registry-acceptance.py
PATH=/usr/bin:$PATH python3 docs/examples/registry-sandbox.py
PATH=/usr/bin:$PATH python3 docs/examples/registry-libraries.py
```

Rust tests cover exact age boundaries, older candidates, exceptions, unsigned or altered events and incorrect prefixes. [Offline tests](../src/registry/zot/trust/worker/tests/locked.rs) use separate processes to verify size, digest, graph and origin. The HTTPS fixture signs independently using OpenSSH. Missing or recent observations block even existing locks. An exception for a parent cannot authorize a child. Revocation overrides age exceptions in a populated offline cache after trust refresh.

| Scenario | Expected result |
|---|---|
| Wrong password, wrong vendor, duplicate version | 401, 403 or rejection before blob upload respectively |
| Proxy returns 503 before or after storing a manifest | Retry identical bytes for a missing tag or verify the stored tag |
| Second manifest between PUT and verification | Report conflict |
| Modified signature and matching modified lock digest | Offline verification still fails |
| Two active matching keys | Require explicit selection for 1.1.1. Reject unrelated keys. |
| Fetch after publication | Lock stays byte-identical at 1.1.0 |
| Targeted update | Select 1.1.1, preserve transitive 0.1.0 and build offline |
| Retired key | Full reviewed history permits both locks. Approving only the transitive dependency permits only the new lock. |
| Revoked key | After refresh both offline builds fail because the transitive release still uses that key |
| Re-signed changed or missing first observation | A returning client detects the discrepancy. A new client lacks comparison history. |

## Public operations checklist

- Independently distribute the production trust anchor. Assign role owners and rehearse rotation, revocation and restoration of the latest trusted worker state using the [operator guide](book/dependencies/trust.md#registry-operators).
- Run a verified worker image with persistent state. Monitor outages, expiry and growth of the 4 MiB trust bundle.
- Test anonymous catalog, package and trust reads. Verify vendor writes separately from exclusive trust repository updates. Protect audit logs and establish incident reporting.
- Review [isolation](spec/build.md#linux-isolation-for-zot). There are no resource quotas. Started and installed applications run on the host. Test success cannot establish the safety of arbitrary code.

## Curated libraries

The remaining library examples need [depbolt-packages](https://github.com/next-direction/depbolt-packages) at `depbolt-packages/` inside the root. Use Python 3.12, GCC including the C driver for zlib, [disposable Zot](#disposable-zot) and [Bubblewrap](#bubblewrap-and-ci). Initialization downloads missing sources. Review archives before executing native builds on the host.

```sh
cargo build --locked
depbolt-packages/scripts/packages.py init --depbolt target/debug/depbolt
PATH=/usr/bin:$PATH depbolt-packages/scripts/test-fmt.sh
PATH=/usr/bin:$PATH python3 depbolt-packages/scripts/test-native.py
python3 depbolt-packages/scripts/test-release.py
PATH=/usr/bin:$PATH python3 docs/examples/curated-packages.py
```

The consumer in `depbolt-packages/tests/consumer/` requests json 3.12.0, spdlog 1.15.3, catch2 3.8.1 and zlib 1.4.0. Only spdlog requests fmt 11.2.0. The native test installs into an empty prefix and runs four Catch2 cases. Release tests intercept uploads locally and exercise failure paths.

The [integration test](examples/curated-packages.py) publishes all five packages with temporary keys to disposable Zot. A fresh client checks origin, versions, manifest and archive digests and downloaded bytes. It runs the same tests under Bubblewrap and repeats a clean offline build with identical lock and compatibility IDs. Single-language builds may warn about the unused driver or an unused `BUILD_TESTING` option.

For a read-only comparison with published archives run `PATH=/usr/bin:$PATH python3 docs/examples/curated-packages.py --live`. The packages checkout contains `MAINTAINING.md` for maintainers. The [author checklist](book/reference/manifest.md#package-author-checklist) also applies to self-hosted registries.

## Binary compatibility

The first command requires the reviewed local fmt archive from [curated libraries](#curated-libraries). It verifies SHA-256 before a native unsandboxed build. Use Linux x86_64 with GCC 13, dual-ABI libstdc++, glibc, GNU ld, CMake, Ninja and CTest. The two Cargo checks work independently with both GCC and Clang 18.

```bash
PATH=/usr/bin:$PATH bash docs/examples/fmt-abi.sh
PATH=/usr/bin:$PATH cargo test --locked --test build compiler_selection -- --ignored
PATH=/usr/bin:$PATH cargo test --locked --lib identity::compatibility::tests::installed_profiles -- --ignored
```

Matching values of `_GLIBCXX_USE_CXX11_ABI` must pass CTest. An application using 1 against fmt using 0 must fail to link specifically at `vformat[abi:cxx11]`. The compiler test switches application and library together. Profile detection distinguishes compilers, Debug, Release and both ABI values and omits the ID for `-march=native`. [Remote binary selection](spec/binary-compatibility.md) remains a draft.

### Signed static library test

Run the Rust tests independently. The final script additionally requires the reviewed fmt archive, Bash, GNU tar and Bubblewrap with user namespaces.

```bash
cargo test --locked --lib distribution::binary
cargo test --locked --lib builder_
bash docs/examples/fmt-relocation.sh
```

Test layout, selection, links, metadata and signatures including replacement of both archive and checksum. Builder tests create a local TUF root and check role separation, revocation and rollback rejection. The offline `fmt_binary_round_trip` fixture uses pinned digests and checks archive bytes. It neither verifies the publisher signature nor persists trust state.

The producer installs under `/producer/install`. Exclude `fmt.pc` because it embeds absolute paths. Package headers, static library and CMake exports. Rust generates an ephemeral builder key after compilation, signs [binary.json](spec/binary-compatibility.md#signed-test-package-v2) and verifies vendor approval. Debug must miss and Release match. The isolated consumer sees only the read-only installation under `/relocated`, compiles `main.cpp`, links `lib64/libfmt.a` or `lib/libfmt.a` and passes CTest. This tests relocation on one system.

## Portable Linux application

Use the reviewed `depbolt-packages/.work/packages/fmt-11.2.0.tar.gz`, Linux x86_64, GCC 13, CMake, Ninja, GNU tar, readelf and Docker. Pull the pinned runtime online. The startup test runs without networking.

```bash
cargo build --locked
docker pull "$(awk 'NR == 1 {print $2}' Dockerfile.trust)"
bash docs/examples/portable-app.sh
PATH=/usr/bin:$PATH cargo test --locked --test build shared_libraries_keep_transitive_sonames_after_relocation -- --ignored
```

The [script](examples/portable-app.sh) verifies the archive and enables shared linkage in a temporary local path copy. The published package stays static. The build runs with local user permissions. Mount only the re-extracted installation read-only at `/opt/relocated`. Expect `$ORIGIN/../lib`, `answer=42` and a loader error naming `libfmt.so.11` when removed. The Rust test covers transitive SONAMEs. See [runtime requirements](spec/linkage.md#portable-linux-application).

## Integration evidence

| Capability | Check |
|---|---|
| Publish and retrieve from another project | [Disposable Zot](#resolution-and-locked-downloads) and [fresh consumer](#curated-libraries) |
| Permissions, signatures and isolation | [Rotation scenarios](#package-signatures-and-minimum-age) and [Linux CI](../.github/workflows/ci.yml) |
| Five libraries | [Native, temporary Zot, central and offline builds](#curated-libraries) |
| Matching and incompatible variants | [Compiler changes, ABI and signed fixtures](#binary-compatibility) |
| Application without build tree | [Ubuntu 24.04 to Debian 13 with bundled fmt](#portable-linux-application) |

The CLI consumes source packages using installed compilers. Automated builders and public binary delivery remain outside this workflow. [Operational recovery checks](#public-operations-checklist) are separate.

## Website catalog

With HTTPS access to the central registry run the [export](spec/registry.md#public-website-catalog) anonymously with fresh temporary state. No Docker or companion checkout is required.

```bash
(
  set -e
  cargo build --locked --bin depbolt-trust
  dir=$(mktemp -d)
  export XDG_STATE_HOME="$dir/state"
  target/debug/depbolt-trust catalog-once "$dir"
  target/debug/depbolt-trust catalog-health "$dir"
  python3 -m json.tool "$dir/public/index.json"
)
```

Expect health status 0 after a current scan and only available verified versions. Reusing the directory exercises the cache. The catalog runs independently of the signing worker. In the infrastructure checkout, `registry/catalog.md` covers Compose and `scripts/check-packages.cjs` tests the website with synthetic data.
