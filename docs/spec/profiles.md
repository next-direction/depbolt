# Build profiles

Schema 1 manifests and workspaces accept an optional `profile` table. Each subtable names a profile using the `package.name` grammar. The built-ins `debug` and `release` are reserved.

```toml
[profile.sanitize]
inherits = "debug"
cxxflags = ["-fsanitize=address", "-fno-omit-frame-pointer"]
ldflags = ["-fsanitize=address"]
```

| Field | Type | Meaning |
|---|---|---|
| `inherits` | string | Required, either `debug` or `release` |
| `cxxflags` | string array | Extra C++ compiler arguments, default `[]` |
| `project-warnings` | string array | Root compilation only, default `[]` |
| `ldflags` | string array | Extra compiler arguments at link time, default `[]` |

Reject unknown fields. Each entry is one argument. Empty strings, control characters, semicolons (CMake list separators) and `$<` (generator expressions) are invalid. Use trusted profiles only. Flags can load programs and read or write files.

## Selection

- `build`, `run`, `test` and `install` accept one `--profile <name>`. The default is `debug`. `--release` selects `release`. Repeated selections and missing or malformed names return 2. Unknown profiles and configuration errors return 1 before building.
- Lookup stops at the nearest enclosing `depbolt-workspace.toml`. Only explicitly listed members inherit profiles. A local name collision fails unless the local profile sets `override-workspace = true`. This replaces the entire shared definition, including all flag lists. The switch is only valid in project manifests. A single project can build without its siblings.
- Group commands check availability and conflicts for every member before starting. Members may define the same local name differently. Standalone projects have built-in and local profiles.
- The root selection applies throughout compilation. Dependency profiles undergo validation but have no effect. Neither flags nor selection change the lockfile.

## Execution

The base selects CMake Debug or Release. Additional flags follow base flags in order. CMake receives compile and link options separately. Static archiving has no link step. Flags must suit the selected compiler. Custom profiles use `profiles/<name>/` below the compiler directory. Reconfiguration refreshes options even under the same name.

Append `project-warnings` to compilation of each selected root and its tests only. Accept exactly `-Wall`, `-Wextra`, `-Wpedantic`, `-Werror`, `-Wconversion` and `-Wshadow`. Dependencies, including workspace siblings, receive only the shared flags. The application ID includes root warnings in order. Dependency IDs include the shared compile and link arguments in order. Unsupported inputs still bypass reuse. A cache diagnostic reports the field or environment variable and zero-based position without printing the argument value.

## Verification

With GCC 13+, CMake and Ninja, run `cargo test --locked --test build custom_profile -- --ignored` and `cargo test --locked --test workspaces -- --include-ignored`. Check flag separation, edits, library inheritance, conflicts and standalone use after copying a member.
