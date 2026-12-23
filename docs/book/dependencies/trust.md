# Registry trust

Suppose your project needs version 1.2.0 of `acme/codec`. Anyone who can
read the registry can download an archive labelled 1.2.0. How does your
build know that Acme approved the person who published it?

If you **install packages**, start with [checking your registry](#application-maintainers-and-build-ci).
If you **publish packages**, see [signing with your SSH agent](#set-up-signing).
If you **host a registry**, follow the [operator setup](#registry-operators).

## How a release becomes trusted

1. **The registry operator gives you a starting point.** The public file
   `roots.json` identifies the keys allowed to sign registry records.
   The CLI includes the central root. For other registries, get the file
   through a channel you already trust. If you accepted an arbitrary
   root from the package server, whoever replaced the package could also
   tell you which keys to trust. Saving this starting point is called *pinning*.
2. **The administrator approves a publisher.** Acme confirms that Alice
   may release packages under the vendor name `acme`. The administrator
   signs a list that pairs Alice's public key with that name. This covers
   all of `acme/*`. It grants no authority over another vendor.
3. **Alice publishes a release.** Her Zot password lets her upload files.
   Her SSH agent signs a record identifying the registry, package and
   release contents. The record includes a digest, a fingerprint of the
   archive bytes. Replacing the archive changes the fingerprint.
4. **The worker keeps the registry records current.** It also records when
   it first saw this exact release. A project can use that time to enforce
   a [waiting period](#minimum-release-age). A new version from an already
   approved publisher needs no new administrator signature.
5. **Your client checks the evidence.** Starting at the pinned root,
   depbolt checks the signed list and its expiry, Alice's permission for
   `acme`, the release signature and the downloaded bytes. A valid signature
   identifies an authorized signer. You still need to review the code.

If someone obtains Alice's Zot password alone, they may be able to occupy
a version by uploading a bad release. Clients will reject its missing or
invalid signature. If Alice's signing key is also compromised, contact
the administrator to [revoke it](#rotate-or-revoke-a-key).

The signed registry records use [The Update Framework (TUF)](https://theupdateframework.io/docs/metadata/).
The names Root, Targets, Snapshot and Timestamp refer to different jobs.
The [operator table](#who-keeps-which-key) explains them. Online package
operations refresh the records. Offline builds use the latest verified
local copy, including for previously locked packages.

## Application maintainers and build CI

### Central registry

A trusted depbolt installation includes the public root for exactly
`https://registry.depbolt.dev/depbolt`. You can skip `trust init`.
If `depbolt --help` shows a different default, use [other registries](#other-registries) for that server or add `--registry https://registry.depbolt.dev/depbolt` to each command below to check the public service.
To check access before your first build, run these commands from any
directory. They require anonymous read access to the trust repository.

```sh
depbolt trust update
depbolt trust status
```

Look for `Verified https://registry.depbolt.dev/depbolt` and the same
snapshot number in both results. The first command downloads and checks
the current signed records. The second checks the saved copy offline.
The embedded root alone cannot tell you who may publish today. A fresh
machine needs one successful online update before offline use.

An existing explicit pin takes priority. If verification fails, check
the URL, system clock and local pin with the operator. Keep the saved
state so the client can detect older snapshots. HTTP 401 during setup
means the server is denying anonymous access. Importing another root
will not change server permissions.

### Other registries

Get the public `roots.json` through your IT department or another
authenticated channel independent of the project and Zot. Confirm the
registry URL including the repository prefix and the file checksum with
the operator before importing it. Keep the system clock synchronized.

```sh
registry=https://packages.example.org/team
sha256sum roots.json
depbolt trust init roots.json --registry "$registry"
depbolt trust update --registry "$registry"
depbolt trust status --registry "$registry"
```

Check the output before building. `init` prints `Pinned` with the registry
URL, root version and digest. `update` and `status` should report
`Verified` for the same URL, a future expiry and the expected vendor keys.
A count of zero packages is normal on a new registry. The count describes
packages the worker has observed.

Import once per registry. Repeating the import fails to protect the
existing anchor. Update fetches the signed bundle anonymously over HTTPS.
The registry must allow anonymous reads of the trust repository.
Status works without a network connection. Both show the verified snapshot
number, UTC expiry, package count and vendor keys. The printed root digest
identifies the pinned root inside the file. It differs from the file checksum.

### Protect the local state

Keep `$XDG_STATE_HOME/depbolt/trust` (default `~/.local/state/depbolt/trust`)
private, persistent and outside untrusted workspaces. CI should provision
any custom root from a protected source, preserve the latest state between runs
and run the update in a trusted job before going offline. A fresh runner
with only the root has no history of earlier versions. Never restore this
directory from an untrusted build or reset it to clear a rollback error.

Offline verification works for **at most seven days from issuance**.
Downloading the same snapshot again does not restart this period. Root or
Targets may expire sooner. An offline client cannot learn about a new
revocation until it updates.

| Symptom | Action |
|---|---|
| Missing root or state | Check the registry and user account. Import the verified root once, then update online. |
| HTTP 401 or 403 | Ask the operator to check read permissions for the trust repository. |
| Expired metadata | Check UTC, run an online update and contact the operator if it still fails. |
| Rollback, signature failure or unexpected key | Pause builds and report the registry, snapshot number and error. Preserve the last good state. |

## Minimum release age

In the root project's `.depbolt/config.toml`, enable a waiting period for
every Zot registry, including company forks.

```toml
[security]
minimum-release-age = "7d"
```

Omit the setting to disable it (the default). Use a positive number of
whole days followed by `d`. One day is 86,400 seconds. Review changes to
this file alongside dependency changes and give CI the same file.

The clock starts when the registry worker first observes that exact
manifest. A publisher cannot backdate it with a commit date. A new
release can take a scan cycle to appear in the signed observations.
If the observation is missing, the release must wait. With a seven-day
rule and a requirement of `^1.0.0`, a two-hour-old 1.3.0 is skipped and
a compatible twelve-day-old 1.2.0 can be selected. The same check applies
to indirect dependencies and existing locks. If a lock fails, depbolt
keeps it intact. Wait until the reported UTC time, or review an explicit
update. Search and info show registry availability independently of the
project's waiting period.

For an urgent fix, review the package, source and manifest digest with
your team. Add an exception below the setting. Replace the illustrative
digest with the exact **manifest** digest from `depbolt info` or the
diagnostic.

```toml
[[security.exceptions]]
registry = "https://packages.example.org/team"
package = "acme/codec"
digest = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
reason = "Reviewed security fix for the decoder"
```

Each exception bypasses only the age check, including a missing observation.
A different registry, name or digest needs a separate review. Remove the
exception when the waiting period ends. A waiting period gives maintainers
time to detect incidents. It cannot establish that a release is safe.

## Publishers, release CI and vendor owners

### Set up signing

You need two permissions. Ask the operator for a Zot account restricted to
your vendor. Give the vendor owner your public signing key for approval.
You can prepare the key while the registry is still being set up.
Before publishing, [verify the registry](#application-maintainers-and-build-ci).
Use the Linux OpenSSH client tools. Start a dedicated agent in a trusted
shell and create a passphrase-protected Ed25519 key once. Choose a new
path if the file already exists.

```sh
eval "$(ssh-agent -s)"
ssh-keygen -t ed25519 -a 100 -C "depbolt-publisher" -f ~/.ssh/depbolt
ssh-add -t 1h ~/.ssh/depbolt
depbolt trust keys
```

Enter a nonempty passphrase at the prompt. The file `~/.ssh/depbolt` is
your private key. The agent can use it for one hour after `ssh-add`.
Expiration removes the loaded identity. You can load the same file again.

The last command lists the public Ed25519 keys loaded in this agent as
64 lowercase hex characters each. Use the line for the new key. In a
fresh agent it is the only one. Never send the private file or passphrase.
On later sessions load the existing key with `ssh-add`. Protect the
agent socket and avoid forwarding it. A process with access can request
signatures. Stop the dedicated agent with `ssh-agent -k` when done.

Use separate publisher keys for people and release jobs. Give the vendor
owner only the public key and its intended use. Keep the Zot credential
separate. The owner checks the requester's identity and sends the approved
vendor and public key to the registry administrator. After an update,
compare the full key and vendor in `trust status` with the request.
Release CI needs no trust administration keys.

### Publish interactively or in CI

After approval, run `depbolt trust update --registry "$registry"`.
Check that the intended key is active for your vendor. Follow the
[publication steps](registries.md#publish-a-library). The CLI selects the
only active matching identity automatically. If several match, set
`--signing-key` to the exact public hex value. If none match, check
`SSH_AUTH_SOCK`, `depbolt trust keys`, the destination and vendor approval.
A successful Zot login alone cannot authorize a signature.

For release CI, use a protected job with reviewed sources and no
untrusted build steps. Provision its own approved key and Zot password
as separate protected secret files outside the checkout. The following
Bash example assumes an initialized trust state, a key usable without
interactive prompts, restricted file permissions and a dedicated runner.

```bash
set -eu
set +x
registry=https://packages.example.org/team
eval "$(ssh-agent -s)"
trap 'ssh-agent -k >/dev/null' EXIT
ssh-add -t 10m "$RELEASE_KEY_FILE"
depbolt trust keys
depbolt publish --username release-ci --registry "$registry" \
  --password-stdin < "$ZOT_PASSWORD_FILE"
```

The agent signs a message binding registry, package and manifest contents.
The manifest covers the metadata and source archive by digest. depbolt
checks the signature locally before uploading. Keep the verified manifest
digest from the job log and compare it with `depbolt info` for the latest
release. Never expose the signing environment to pull request builds.

### Rotate or revoke a key

For a planned change, the vendor owner and administrator first authorize
both keys. Check the full replacement key and its `Active` status with
`depbolt trust update --registry "$registry"`. For the next reviewed
release, select the replacement explicitly while both keys are loaded.

```sh
depbolt publish --registry "$registry" --username release-ci \
  --signing-key "$NEW_PUBLIC_HEX" --password-stdin < "$ZOT_PASSWORD_FILE"
```

Compare the verified manifest digest with the release log. Before
retiring the old key, review its historical event digests with the
administrator, including releases used only by indirect dependencies.
Keep a copy of the previous lockfile in version control. Test both
the previous and upgraded revisions after refreshing trust.

| Old key status | New signatures with this key | Existing locked releases |
|---|---|---|
| Active | Allowed | Accepted with a valid signature |
| Retired | Cannot publish | Only exact manifest digests listed in the approved history remain trusted |
| Revoked | Cannot publish | All releases signed by this key fail verification |

For example, upgrading a library to a release signed by a new key still
leaves the build dependent on the old key if a nested dependency uses it.
After revocation, locate the rejected package and digest in the error.
Review a replacement for that dependency and test the updated graph.
An age exception cannot override revocation.

For suspected compromise,
stop the release job, revoke Zot access, request `Revoked` immediately
and alert consumers. Ask them to update and inspect affected lockfiles.
A new list alone cannot remove code already installed.

A revoked release appears as `untrusted` if no other valid release exists
for that version. Affected locks fail even offline after the list updates.
Other verified versions remain eligible. A withdrawal with an untrusted
signature blocks new selection of its version. An untrusted reversal
cannot restore a release. Report rejected events to the operator and
review historical withdrawal digests during a planned rotation.

## Registry operators

A small team can have one person perform several roles. Keep the keys
separate even then. For instance, the machine that runs unattended every
night needs to renew metadata. It has no reason to grant a new person
permission to publish.

There are two similarly named commands. **`depbolt-trust init`** prepares
keys for operators. **`depbolt trust init`** imports a public file on a
client. People installing packages only need the latter.

### Who keeps which key

| Key | Who holds the private part | What the signature tells a client |
| --- | --- | --- |
| Root | Offline owner | Which keys may sign the registry records, including the next root |
| Targets | Registry administrator | Which publisher keys belong to each vendor and which observer to trust |
| Snapshot | Worker | Which exact publisher list and observations belong together |
| Timestamp | Worker | Which snapshot is current and when this statement expires |
| Observer | Worker | When the registry first saw each release or withdrawal |
| Publisher | Author or release job | Who signed this particular release or withdrawal |

The first four roles belong to TUF. The observer and publisher keys serve
depbolt-specific purposes. The worker's Zot account `trust-admin` only
uploads trust records. The administrator keeps `targets.key` separately.
A compromised worker could delay an update or falsify observations.
Approving a new publisher still requires the administrator's key.

### 1. Prepare keys on each machine

Build both binaries with `cargo build --locked --release` on Linux.
Use trusted directories outside any checkout and a restrictive umask
(`umask 077`). Key generation writes an unencrypted Ed25519 PKCS#8
`.key` file with mode 0600 and a public `.pub` file with 64 lowercase
hex digits. Use protected storage and separate backups.
Use `depbolt-trust init --help` for the role guide. Run each command
on the indicated machine with the binaries on PATH. Start in a trusted
parent directory outside your repositories. Choose a separate new directory
for each role. The example uses relative paths.

| Custodian | Generate locally | Share |
|---|---|---|
| Offline root owner | `depbolt-trust init root ./root` | Signed public root chain |
| Administrator | `depbolt-trust init admin ./admin` | `targets.pub` with root owner |
| Worker operator | `depbolt-trust init worker ./worker` | First two public keys with root owner, `observer.pub` with administrator |

Only a **new directory** creates keys. Repeating the same command on an
existing directory checks the key pairs without changing them. Check that
the intended storage is mounted first. A misspelled new path creates fresh
keys. Compare public keys with independent records before trusting them.
Use private Linux permissions (0700 for directories and 0600 for private
keys). Avoid symlinks. If a pair is incomplete or inconsistent, stop and
check your backup. A failed write can leave partial files.

Back up the keys securely. Keep private keys with their custodians.
`init` only prepares local keys. It does not contact Zot, sign metadata
or grant publisher access. The individual `keygen <stem>` command remains
available for a single new pair.

### 2. Establish the registry identity

**On the offline root machine**, enter the directory containing `root.key`
and `root.pub`. Ask the administrator for `targets.pub` and the worker
operator for `snapshot.pub` and `timestamp.pub`. Put those three public
files in the same directory. Check each checksum with its owner over a
separate trusted channel. For example, compare the output of the following
command with the values the owners read from their original files.

```sh
sha256sum targets.pub snapshot.pub timestamp.pub
```

Stop on any difference. Confirm the full registry URL with the operator.
Here `team` is the repository prefix. Changing it gives you a different
registry identity. For the first setup, choose a directory with no existing
`roots.json`. Running the command again with an existing file extends the
chain and is a renewal operation.

```sh
depbolt-trust root https://packages.example.org/team . roots.json
sha256sum roots.json
```

The first command signs the four public TUF keys together with the
registry identity. The dot means “read keys from the current directory”.
Give the administrator and clients the public `roots.json` and confirm
the checksum independently. Keep `root.key` offline. The root owner
can now leave the routine approval process.

### 3. Approve the first vendor

**On the administrator machine**, enter the directory containing
`targets.key`. Collect these three inputs before creating a policy.

| Input | Obtain from | Check |
| --- | --- | --- |
| `roots.json` | Root owner | Compare its file checksum with the confirmed value |
| `observer.pub` | Worker operator | Compare the checksum with the operator's original |
| `author.pub` | Approved publisher | Save the single 64-character line from [`depbolt trust keys`](#set-up-signing) after verifying the person's identity and vendor |

The OpenSSH file beginning with `ssh-ed25519` and the fingerprint printed
by `ssh-keygen` use other formats. Neither belongs in `author.pub`.

For the first approval, prepare a **draft** in a new file. This Bash
example refuses to overwrite an existing policy.

```bash
(
  set -euC
  observer=$(cat observer.pub)
  author=$(cat author.pub)
  [[ $observer =~ ^[0-9a-f]{64}$ && $author =~ ^[0-9a-f]{64}$ ]]
  cat >policy.json <<EOF_POLICY
{
  "registry": "https://packages.example.org/team",
  "observer": "$observer",
  "publishers": [
    {"vendor": "acme", "key": "$author", "status": "active"}
  ]
}
EOF_POLICY
  cat policy.json
)
```

**Pause before signing.** Read the printed file. Is this the exact registry
URL signed by the root owner? Is the observer the worker's public key?
Did Acme authorize this person for every package under `acme`? Check the
full publisher key and ensure there are no other entries. Stop on a
missing value, a failed command or an unexpected entry.

Leave `builders` out of this policy. Source publishing and binary signing
are separate permissions. The trust worker needs no build key. Binary
packages are currently limited to local development tests. Older clients,
workers and catalog readers reject policies containing `builders`.

Only after review, sign the first list. Use a fresh output path.

```sh
depbolt-trust sign roots.json targets.key policy.json 1 approval.json
sha256sum approval.json
```

Here `1` is the version of the **whole list**. The signed `approval.json`
contains the public root chain and the approved list. Keep the editable
`policy.json`, the signed result and the review record with the administrator.
Send only `approval.json` to the worker operator. Confirm its checksum.
Creating this file alone has no effect on existing clients.

For the next change, start from the complete previous policy. Keep every
vendor that should remain trusted. Increase the version even for a routine
renewal, review the changes and sign into a new file. A different list at
the same version can trigger a conflict. For a planned key change use
`retired` with a nonempty `history` of approved manifest digests. For an
immediate revocation use `revoked` without `history`. See the
[effects on locked builds](#rotate-or-revoke-a-key). Record the requester,
reviewer and version in your audit log.

### Run and monitor one worker

**On the worker host**, put the verified file in the approval directory.
For later updates, stage a complete new file in that same directory and
rename it to `approval.json` in one operation. This keeps the worker from
reading a partial file. Preserve the last good copy outside this directory.

Grant the Zot user `trust-admin` read access across the prefix and
create/update access only to `team/0-trust`. Deny publisher writes there.
Use an absolute directory for each of the following inputs.

| Directory | Contents |
|---|---|
| `/approval` | Public `approval.json` |
| `/run/secrets` | `snapshot.key`, `timestamp.key`, `observer.key`, and the account password in `zot_password` |
| `/state` | Private, writable persistent directory, initially empty |

```sh
depbolt-trust serve https://packages.example.org/team /approval /run/secrets /state
```

Expect `Signed snapshot 1` followed by `Published verified snapshot 1` on
the first publication. The second message means the worker read back the
uploaded data. A successful `health` check also requires a completed scan.
Once anonymous reads are enabled, run [the client checks](#application-maintainers-and-build-ci)
and confirm that the expected vendor and key are `Active`. A healthy worker
alone cannot tell you whether clients have permission to read the result.

The worker scans immediately and then every 15 minutes. It publishes on
changes and renews at least daily while healthy. Failures are logged and
retried after one minute. Check `depbolt-trust health /state` from the
same environment. It fails if no successful scan was recorded within
35 minutes. Monitor failures and expiry warnings externally. The worker
does not send notifications. For an urgent change restart the worker or
stop it and use `refresh` with the same arguments for a single forced run.
Verify the result from a client. Never run two writers for the same prefix.

### What needs renewing

| Record | Lifetime from signing | Who acts |
| --- | --- | --- |
| Timestamp and Snapshot | 7 days | Worker refreshes automatically. Investigate if daily renewal stops. |
| Targets | 90 days | Administrator reviews the full list and signs a higher version. |
| Root | 365 days | Root owner extends the chain and passes it to the administrator. |

The earliest expiry wins. For example, if Targets expires on Friday,
a fresh snapshot issued on Thursday cannot keep builds working past
Friday. These dates apply to signed records. Routine renewal can reuse
the same protected keys.

Worker warnings begin
14 days before the earlier deadline. To renew Root with the same keys,
repeat the root command with the existing chain. For a root key change,
place the new pair in the key directory and append the previous private
key path as the final argument. This adds a cross-signed root. Sign a
higher policy version with the updated chain. Preserve all earlier roots.

### Recovering from a failure

If state is lost, stop the worker and recover its latest verified state
from protected backup. Investigate conflicting versions before resuming.
If an online key leaks, revoke the Zot credential, isolate the worker
and rotate the affected keys. Snapshot or Timestamp key changes require
a new Root. Observer changes require a new policy. Investigate affected
observation times before relying on them. Escalate a compromised Root
to the offline owner and redistribute a verified anchor independently.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Version Requirements](version-requirements.md)
