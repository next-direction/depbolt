# Using depbolt in your organization

This guide follows one internal library, `acme/image-codec`, from an empty Zot
registry to a build on a second machine. Start with a pilot on your private
network. Read [experimental status and safe usage](experimental.md) before
depending on the service.

**Joining an existing team?** Ask IT for the approved CLI, the registry URL
and the public `roots.json` file. Start at [Connect a workstation](#connect-a-workstation).
You can install packages without a Zot account or signing key.

## Agree on the address and access

Use one permanent address throughout setup. In this example
`https://packages.example.org/team` identifies the registry. Replace the
hostname and prefix consistently. Changing even the prefix changes which
signatures, credentials and lockfile entries apply.

| Name | Meaning |
|---|---|
| `packages.example.org` | Internal DNS name with a trusted HTTPS certificate |
| `team` | Repository prefix shared by this registry |
| `acme` | Vendor whose owner approves publishers |
| `team/acme/image-codec` | Zot repository for the package named `acme/image-codec` in projects |
| `team/0-trust` | Zot repository for signed registry records |

**Anyone who can reach the read endpoints can download the packages.**
The client reads anonymously. For internal code, restrict access to the
company network or VPN, including CI and the trust worker. Check from
outside that boundary before uploading anything. A server requiring a
Zot login for downloads is incompatible with the current client.

## Start Zot

The operator needs a Linux host with Docker Compose, `htpasswd`, a free
loopback port 15000 and an HTTPS reverse proxy on the same host. Start in
a new private directory outside source control. The following example
uses one vendor and two separate accounts. Run the password prompts once,
choosing distinct passwords. The first command with `-c` creates the file
and would overwrite an existing one.

```sh
umask 077
htpasswd -cB htpasswd alice
htpasswd -B htpasswd trust-admin
```

Save this as `zot.json`. Alice can add packages under `acme`. Only the worker
can replace the current trust record. For another vendor, add a separate
repository rule with that vendor's own publishers.

```json
{
  "storage": { "rootDirectory": "/var/lib/registry" },
  "http": {
    "address": "127.0.0.1",
    "port": "15000",
    "auth": { "htpasswd": { "path": "/etc/zot/htpasswd" } },
    "accessControl": {
      "repositories": {
        "team/acme/*": {
          "anonymousPolicy": ["read"],
          "policies": [
            { "users": ["alice"], "actions": ["read", "create"] },
            { "users": ["trust-admin"], "actions": ["read"] }
          ]
        },
        "team/0-trust": {
          "anonymousPolicy": ["read"],
          "policies": [
            { "users": ["alice"], "actions": ["read"] },
            { "users": ["trust-admin"], "actions": ["read", "create", "update"] }
          ]
        }
      }
    }
  }
}
```

Save this as `compose.yaml`. The named volume holds the registry. Keep the
Compose project name stable across upgrades and back up the volume.

```yaml
services:
  zot:
    image: ghcr.io/project-zot/zot:v2.1.24-nonroot@sha256:972acf1fab87f0dbd9ea5096553bfa79823bf4959b6c48badd884dd1278938ad
    network_mode: host
    restart: unless-stopped
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    volumes:
      - ./zot.json:/etc/zot/config.json:ro
      - ./htpasswd:/etc/zot/htpasswd:ro
      - registry:/var/lib/registry
volumes:
  registry:
```

Give the container user (UID 65532 for this image) read access to both
files. For example, on Linux with standard Docker UID mapping and ACL
support, run the following as the file owner.

```sh
setfacl -m u:65532:r zot.json htpasswd
docker compose config --quiet
docker compose up -d
docker compose ps
ss -ltn | grep ':15000 '
```

Check for a running container and a listener only on `127.0.0.1:15000`.
If the container restarts, inspect `docker compose logs zot` and check file
access. Recreate the container after replacing a bind-mounted file.

Configure the proxy to forward the entire `/v2/` path unchanged to
`http://127.0.0.1:15000`, preserving the external host and HTTPS scheme.
Allow OCI uploads, including PATCH and PUT, and size the request limit for
your archives. Keep the prefix inside the repository path. From an allowed
workstation, check the catalog without credentials.

```sh
curl -fsS https://packages.example.org/v2/_catalog
```

Expect a JSON object with a `repositories` field. An empty list is fine.
A 401 means anonymous access is missing. For a certificate error, check
the hostname and the company CA installation on clients and the worker.

## Build and distribute the tools

On a trusted [Linux build machine](installation.md), check out a reviewed
depbolt revision. Build both programs from the repository root.

```sh
git rev-parse HEAD
DEPBOLT_DEFAULT_REGISTRY=https://packages.example.org/team cargo build --locked --release
target/release/depbolt --help
sha256sum target/release/depbolt target/release/depbolt-trust
```

Check for `Default registry: https://packages.example.org/team`. The
[compiled default](installation.md#choose-a-default-registry) saves typing.
Explicit URLs can still select other registries. If company policy forbids
external downloads, enforce that policy on the network as well.

Record the revision, supported Linux environment and checksums. Deliver
`depbolt` through your trusted software channel to developers, publishers
and CI. Give `depbolt-trust` to the key custodians and worker operator.
Install each required executable on `PATH`. Verify its checksum against
the approved record before running it. Test on a representative workstation
before rolling out to the team. Keep the previous CLI and matching handbook
for rollback.

## Establish trust and start the worker

The Zot password controls uploads. A separate signature lets clients check
who approved the contents. Use the same URL and vendor in every step below.
Follow each linked procedure in order.

1. **Operator, administrator and offline owner** each [prepare their own keys](../dependencies/trust.md#1-prepare-keys-on-each-machine).
   Keep private keys with their custodians and make protected backups.
2. **Offline owner** [signs the registry identity](../dependencies/trust.md#2-establish-the-registry-identity).
   Give IT the public `roots.json` and confirm its checksum independently.
   Compiling the URL into the CLI does not establish trust in this file.
3. **Alice** [sets up a publisher key](../dependencies/trust.md#set-up-signing).
   The Acme owner verifies Alice's identity and sends her public hex key
   to the administrator. The administrator [approves the vendor](../dependencies/trust.md#3-approve-the-first-vendor)
   and hands the signed `approval.json` to the operator.
4. **Operator** [starts one worker](../dependencies/trust.md#run-and-monitor-one-worker)
   under a supervised service account. Give it its three private keys,
   the `trust-admin` password, the approval and persistent state. Pass the
   registry URL explicitly to `depbolt-trust serve`. Check for
   `Published verified snapshot 1` and a successful health check.

The operator can now check the service as a normal user. Do this before
inviting the team to publish.

## Connect a workstation

Use the approved CLI as your regular user. Check the URL with
`depbolt --help`. Compare the following file checksum with the value
confirmed by the offline owner through a separate trusted channel.
Stop if either value differs.

```sh
sha256sum roots.json
```

From the directory containing the verified file, import it once for this
user and registry. Skip the first line if the root is already pinned.

```sh
depbolt trust init roots.json
depbolt trust update
depbolt trust status
```

Both checks should print `Verified https://packages.example.org/team`,
a future expiry and the expected active key for `acme`. Zero observed
packages is normal at first. If verification fails, [check the saved
state](../dependencies/trust.md#protect-the-local-state) before retrying.
Never import a replacement root supplied by a project to silence an error.

## Publish and consume the first package

**Alice** follows the workstation steps and prepares the [header-only
library example](../reference/manifest.md#package-a-library) with its real
headers and license. Review `depbolt package --dry-run` and follow
[Publish a library](../dependencies/registries.md#publish-a-library)
using the account `alice`. Record the manifest digest for version `1.2.0`.
Use a staging registry for throwaway trials. A published version cannot
be overwritten.

**A second developer** checks the release without publisher credentials.

```sh
depbolt info acme/image-codec
depbolt new pilot
cd pilot
```

Check for a verified signature and compare the manifest digest with
Alice's record. Add this entry under `[dependencies]` in `depbolt.toml`,
creating the table only if absent.

```toml
[dependencies]
"acme/image-codec" = "1.2.0"
```

With [Bubblewrap and the system toolchain](../dependencies/registries.md#build-from-zot)
installed, run

```sh
depbolt update
depbolt tree
depbolt fetch
depbolt test --locked --offline
```

Check that `depbolt.lock` records the team URL, version and expected
digest. The template's smoke test should pass. It checks the build path.
Add a test using the library's API to check the library itself. Commit the
reviewed manifest and lockfile. A [minimum release age](../dependencies/trust.md#minimum-release-age)
can delay the pilot until the worker has observed the release and the
waiting period has passed.

## Hand over to CI and operations

- **Build CI** uses the approved CLI and a protected, persistent trust
  directory. Import the verified root once. Run `depbolt trust update`
  and `depbolt fetch` with the committed lockfile, then
  `depbolt test --locked --offline`. Review compiled dependency scripts
  before adding `--allow-package-builds`. Keep publisher secrets out of
  build jobs.
- **Release CI** gets a separate approved signing key and vendor-scoped
  Zot account. Follow the [protected release job](../dependencies/trust.md#publish-interactively-or-in-ci).
- **Operations** monitors worker health and [renewal deadlines](../dependencies/trust.md#what-needs-renewing).
  Test [recovery](../dependencies/trust.md#recovering-from-a-failure) in isolation
  with the registry volume, configuration, approved policy and latest
  worker state. Assign a deputy for each key custodian.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Git Dependencies](../dependencies/git.md)
