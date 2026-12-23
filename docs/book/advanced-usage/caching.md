# Caching

| Layer | What a repeat build can reuse |
|---|---|
| Git source cache | Downloaded commits, including for offline builds |
| Artifact cache | Installed CMake libraries across projects on this machine |
| Ninja | Unchanged build outputs within one build directory |

[Zot builds](../dependencies/registries.md#build-from-zot) reuse verified source archives and bypass the artifact cache and incremental Ninja builds for the entire graph.

For a trusted local project with a compiled CMake library, run `depbolt build --allow-package-builds` twice in the same shell. With a cold cache, an eligible library should show `Cache miss` followed by `Cache hit`. A second application can reuse the same library while compiling its own sources. An unchanged application may also report `ninja: no work to do.`

Each package has a build ID. Changes to source files, compiler, flags, environment, features or linkage can change that ID. A changed dependency affects the IDs of its consumers. On a miss, depbolt reports the first changed input group when a previous comparison is available.

`Cache bypass` means reuse was skipped. Examples include extra header search paths through `CPATH`, unreadable dpkg status, CMake interface packages and their dependent libraries. Package build permission is still required on cache hits.

Use `depbolt cache stats` to see the number and size of stored installations. Use `depbolt clean` for project builds or `depbolt cache clean` to clear shared artifacts across projects. Both preserve Git sources.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · CLI Commands](../reference/cli.md)
