# Troubleshooting

| Symptom | What to check |
|---|---|
| Compiler, CMake or Ninja missing or too old | Check [minimum versions](getting-started/installation.md) and the executable selected through `PATH`. |
| Missing or stale lockfile | Review manifest changes and run `depbolt update`. |
| Git source unavailable offline | Run an update with access to the source and review lockfile changes. Clearing the artifact cache will not fetch sources. |
| Package lacks build metadata | Add a [package adapter](advanced-usage/package-adapters.md) for the exported target. |
| Package build denied | Review all package scripts before granting `--allow-package-builds`. |
| Bubblewrap unavailable or denied | Check the [Zot build requirements](dependencies/registries.md#build-from-zot) and system tool paths. On Ubuntu 24.04, a loopback error such as `Failed RTM_NEWADDR` can indicate that AppArmor restricts user namespaces. Ask your administrator to check the profile for `/usr/bin/bwrap`. Package build permission cannot bypass isolation. |
| CMake package fails | Inspect the failing stage and the package log path printed by depbolt. |
| Version or source conflict | Compare the reported dependency paths. Align their source and version requirements. Check pre-release eligibility for every consumer. |
| Feature or linkage conflict | Align boolean CMake options and choose one supported linkage across consumers. |
| Missing profile | Check workspace membership and [profile definitions](building-projects/profiles.md). |
| Shared library missing at startup | Keep the installed `bin/` and `lib/` directories together. |
| Installation destination occupied | Inspect existing files or choose a fresh prefix. |
| Unexpected recompilation | Check the first changed input group or [cache bypass conditions](advanced-usage/caching.md). |

For automation, see [exit codes](reference/cli.md#exit-codes).

---

[Handbook](README.md) · [Contents](SUMMARY.md)
