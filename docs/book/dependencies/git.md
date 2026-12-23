# Git Dependencies

Use a Git repository when you know the upstream source and reference. From the application directory, add a release tag and resolve it.

```sh
depbolt add fmt --git https://github.com/fmtlib/fmt.git --tag 11.2.0
depbolt update
```

Choose exactly one reference with `--tag`, `--branch` or `--commit`. Use a full commit ID for a fixed revision. You can also use a local Git repository. A branch or tag may move. The lockfile records the commit selected during resolution and depbolt stores its source in the Git cache.

The fmt repository needs a [package adapter](../advanced-usage/package-adapters.md). Add the fmt table from that chapter before building. Review the selected sources before granting permission to run CMake.

To remove fmt, remove its adapter and any references to it from other adapters, run `depbolt remove fmt` and update the lockfile.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Local Dependencies](local.md)
