# Your First Project

In a writable directory with no existing `hello` folder, run

```sh
depbolt new hello
cd hello
depbolt build
depbolt run
depbolt test
```

Look for `Hello, C++!` in the output. The template contains `depbolt.toml` and `src/main.cpp`. Each build collects C++ sources under `src/` and uses `include/` for project headers. Build products live under `.depbolt/build/`.

By default, CTest runs `app_starts`, which expects your program to exit successfully without arguments. If you add scripts directly under `tests/*.cmake`, each script becomes a test and replaces the default smoke test.

To initialize an existing source directory, run `depbolt init` there. It uses the directory name unless you pass a name. An existing manifest prevents initialization.

Keep the `hello` directory for the next chapter.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Adding Dependencies](adding-dependencies.md)
