# Registries

## Who does what in Zot?

The CLI includes the central registry root. [Check access and import
custom roots](trust.md#application-maintainers-and-build-ci) before using Zot. Publisher signatures are required. A project can also
[set a minimum release age](trust.md#minimum-release-age).

| Role | Responsibility | How to check |
|---|---|---|
| Application maintainer | [Choose the registry](#remote-registries) and review direct and transitive changes before committing the lockfile. | Compare `depbolt tree` and the lockfile diff with the expected versions, origins and digests. |
| Build CI maintainer | [Fetch the reviewed lockfile](#fetch-locked-sources) without publishing credentials. | [Build and test offline](#build-from-zot) with Bubblewrap. Stop on integrity or isolation errors. |
| Package author | Follow the [package author checklist](../reference/manifest.md#package-author-checklist) to prepare and test a new version under the agreed vendor. | Check the file list before upload and the verified manifest digest afterwards. |
| Release CI maintainer | Give the release job a dedicated account scoped to its vendor. Supply the password via stdin only in the trusted release job. | Check the publish result and retain the release digest. Keep secrets out of logs. |
| Vendor owner | Confirm who may publish, including automated accounts. Request access changes from the registry operator. | Review the vendor group when a team member leaves or a job is retired. |
| Registry operator | Configure Zot vendor permissions, protect access logs and revoke compromised accounts. | Test allowed and denied writes in a disposable registry before deploying permission changes. |

If a release looks suspicious, pause updates and builds that use it. Give the
vendor owner and operator the registry URL, package, version and manifest
digest. Never send credentials. The operator can revoke access and inspect
the upload history. Application maintainers should check existing lockfiles
because withdrawing a release still allows a previously locked build.

## Local registries

A local registry is a directory containing a TOML index file for each package. Suppose your team provides `../package-index/image-codec.toml` with a compatible release and its Git commit.

In the application's `.depbolt/config.toml`, give that index a local name.

```toml
[registries.local]
path = "../package-index"
```

Paths here start at the project root. Add the requirement directly to the application's `depbolt.toml`.

```toml
[dependencies]
image-codec = { version = "^0.1.0", registry = "local" }
```

Run `depbolt update` to select compatible releases and cache their sources. Check `depbolt tree` before building. New index entries become candidates on the next update. A locked build keeps the existing selection.

By default, transitive registry requirements stay within their originating index. A missing package fails resolution. There is no automatic fallback to another registry.

## Inspect a registry

Run these commands from any directory against a trusted Zot instance with anonymous reads.

```sh
depbolt search codec --registry https://packages.example.org/team
depbolt info acme/codec --registry https://packages.example.org/team
```

Search matches part of the full name, ignoring ASCII case. It lists the highest
available version, including prereleases. Use `info` to see withdrawn and
conflicting versions, untrusted releases and the two SHA-256 digests of the latest available release.
When present, `info` also shows the source repository and homepage for that release.
Neither command downloads sources or changes the lockfile. Omit `--registry`
for the [compiled default](../getting-started/installation.md#choose-a-default-registry). For other registries pass the full URL including
the repository prefix. Project aliases and overrides do not apply.

## Publish a library

First [set up your signing key](trust.md#set-up-signing) and get vendor approval.
You need a Zot account with read and create permissions for your vendor.
From the [library project](../reference/manifest.md#package-a-library), check
the file list and destination before uploading. The example uses Bash.

```bash
url=https://packages.example.org/team
depbolt package --dry-run
read -rs -p 'Zot password: ' password
printf '%s' "$password" | depbolt login --username alice --password-stdin --registry "$url"
unset password
depbolt publish --username alice --registry "$url"
depbolt logout --username alice --registry "$url"
```

Keep shell tracing disabled. Login stores the credential locally using
`/usr/bin/secret-tool` (Ubuntu package `libsecret-tools`) and an unlocked
Linux Secret Service. Each account and full registry URL has a separate
entry. Zot checks credentials and permissions during publication. Logout
clears matching unlocked entries. Revoke compromised credentials in Zot.
Search, info and dependency downloads remain anonymous.

For CI or WSL without a keyring, pipe one password line from a secret
provider directly to `depbolt publish --username alice --password-stdin --registry "$url"`.
This bypasses the keyring for that invocation. Never pass the password as
an argument. Omitting `--registry` targets the compiled default shown by `depbolt --help`.

Publish packages the current files again and uploads the verified bytes.
Only the final manifest makes a release discoverable. An existing version,
including a withdrawn one, fails the preflight check. Concurrent uploads
can still conflict. If the result is uncertain, check `depbolt info` and
the reported manifest digest. Use a new version to resolve a conflict.

### Browse public packages

Open [Packages](https://depbolt.dev/packages/) to search by name, description
or license. Choose an available release and copy its exact requirement into
`[dependencies]` in your project. Run `depbolt update` and review the lockfile.
The page also shows direct dependencies, digests and the time of the last
signature check. The CLI verifies your selection independently.

The central catalog refreshes automatically. A new release can appear before
the worker records its first observation. While it says **Pending**, projects
with a minimum release age must wait. A withdrawn or revoked release can
disappear from the directory on the next scan. Check `depbolt info` for
current status and unavailable versions.

### What appears in Zot

Before publishing with this version, update the CLI on developer machines
and CI runners. Older clients reject the new signatures and may fail to
read a package index containing the new link fields. Updated clients
can still verify existing releases. Published versions are immutable.

For `acme/image-codec` in the central registry, the OCI repository path is
`depbolt/acme/image-codec`. The first segment is the registry prefix.
Use `acme/image-codec` in your manifest. The long `v1-…` tag identifies
the signed manifest. The title includes the package version.

The CLI signs the title, vendor, version, description, license, optional
[project links](../reference/manifest.md#package-a-library) and creation time
as OCI annotations. Zot may display only some fields. The creation time
comes from the publisher's clock. Only the registry worker's signed first
observation counts towards the minimum release age.

On a self-hosted registry with the Zot UI enabled, Zot may show “Not signed” because it does not recognize depbolt signatures.
Check `depbolt info acme/image-codec` for `signature verified`. This checks
the publisher's authorization and the signed release, with no vulnerability
scan. A source archive has no single binary OS or architecture.

## Remote registries

Use a trusted Zot registry that allows anonymous reads. You can lock,
fetch and build packages from this registry.
Use [development overrides](../reference/configuration.md#development-overrides) to work with local library sources.
Use quoted `vendor/package` keys in `depbolt.toml`. A version string selects
the compiled default registry, normally `https://registry.depbolt.dev/depbolt`.

```toml
[dependencies]
"acme/image-codec" = "^1.2.0"
"team/graphics" = { version = "^2.0.0", registry = "company" }
```

Define the alternative registry in `.depbolt/config.toml` using its canonical
HTTPS URL, including the repository prefix.

```toml
[registries.company]
url = "https://packages.example.org/cpp"
```

To use a company fork of the default package, add this rule to the root
`depbolt.toml`. Both direct and transitive requests keep their version and
feature requirements. The fork must use the same full package name.

```toml
[[overrides]]
name = "acme/image-codec"
registry = "company"
```

Set `from` to an alias to replace a package from another registry.
A release's dependencies inherit its registry unless they explicitly name
the compiled default or another configured URL. Each fresh resolution checks
for new tags and skips withdrawn versions. Verified metadata is cached.
Use `depbolt remove team/graphics` to remove that direct entry without
contacting a registry.

## Fetch locked sources

Run these commands in the application directory.

```sh
depbolt update
depbolt tree
depbolt fetch
depbolt fetch --offline
```

For remote packages, `update` selects releases and records the registry,
version, OCI manifest digest and archive digest in `depbolt.lock`. Review
this file before committing it. A digest verifies content against that
selection. The signature links the selected manifest to an authorized vendor key.

`fetch` checks the existing lockfile and downloads missing sources without
building anything. For Zot it retrieves the exact manifest by digest,
checks the release metadata and verifies the compressed archive before
caching it. A withdrawn release remains usable with its original lockfile
while the content remains available and meets signature, trust and age requirements. If a team member has already committed
the lockfile, start with `depbolt fetch` to keep that selection.

`fetch --offline` rechecks cached data and fails if anything is missing or
corrupt. A changed registry mapping also fails validation. Review the mapping
and run an explicit update if the change was intentional.

### Upgrade a single dependency

Publishing a new version leaves existing consumers on their pinned
release. To request a compatible update, run the following in a clean
application checkout with a committed lockfile.

```sh
depbolt update acme/codec
git diff -- depbolt.lock
depbolt tree
```

Review the changed versions, origins and digests, including indirect
dependencies. Other pins can move if required by the new graph.
After review, run `depbolt fetch` and the offline tests below. If a
[key rotation](trust.md#rotate-or-revoke-a-key) is in progress, refresh
trust and check the previous revision in a separate checkout as well.

## Build from Zot

After fetching a reviewed lockfile, build and test from the source cache.

```sh
depbolt build --locked --offline --allow-package-builds
depbolt test --locked --offline --allow-package-builds
```

Omit `--allow-package-builds` for header-only dependencies. Any Zot package,
including a transitive or header-only package, requires Bubblewrap at
`/usr/bin/bwrap`. On Debian or Ubuntu, install it with
`sudo apt install bubblewrap`. Use a system toolchain under `/usr`.
The kernel must allow unprivileged user namespaces and Bubblewrap must
support `--disable-userns`. If isolation fails, the build stops.

depbolt checks each archive against its pinned release and extracts it
into a temporary directory. Library builds, application builds and tests
run with a clean environment and no external network. They can read system
tools, declared sources and required dependencies. Keep secrets out of
source trees. Only temporary files and each step's working outputs are
writable. Each build uses a fresh tree and can [reuse local library installations](../advanced-usage/caching.md). The printed executable path ends in
`isolated/bin/<target>`.

**Running an application** with `depbolt run` executes it on the host with
your permissions. Installed programs also run outside the build sandbox.
Review the code before executing it. Builds without Zot dependencies
continue to run directly on the host.

## Use a fork for a hotfix

Suppose your team provides a patched release of `image-codec` in another
local index. Add the second index to `.depbolt/config.toml`.

```toml
[registries.hotfix]
path = "../hotfix-index"
```

Add this rule to the root project's `depbolt.toml`.

```toml
[[overrides]]
name = "image-codec"
from = "local"
registry = "hotfix"
```

Run `depbolt update` and review the index paths and Git commit in
`depbolt.lock`. The rule redirects both direct and transitive requests
from the original index. A fork with the same version can supply a different
commit. Its own dependencies come from the hotfix index by default.

All version and feature requirements still apply. If the hotfix index has
no compatible release, the update fails and leaves the lockfile unchanged.
Rules in dependency manifests cannot redirect the root project's requests.
Each package may have only one effective source in a build.

Remove the rule and run `depbolt update` to return to the original index.
A locked build refuses changed rules or registry paths until you update.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Registry Trust](trust.md)
