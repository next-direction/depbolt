# Reporting a security issue

If you suspect a vulnerability in depbolt or a compromised package on
`registry.depbolt.dev`, [report it privately on GitHub](https://github.com/next-direction/depbolt/security/advisories/new).
You can also open the repository's **Security** tab and select **Report a vulnerability**.

Keep sensitive details out of public issues, discussions and pull requests.
If the form is unavailable, open an issue asking only for a private reporting
channel. Wait for a private channel before sharing any details.

## What to include

- The affected depbolt version or commit and operating system.
- What you expected, what happened and who could be affected.
- Minimal steps to reproduce the problem, if safe to share.
- For a suspicious package, the registry URL, package name, version and digest
  from the lockfile, if available. You do not need to run the package.

Remove credentials, private keys, personal information and confidential
project data from examples and logs before submitting them.

For incidents specific to a self-hosted registry, contact its operator
privately. If the underlying problem affects depbolt itself, please also
report it here using a sanitized example.
