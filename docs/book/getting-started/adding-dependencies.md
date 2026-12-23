# Adding Dependencies

Give `hello` a small header-only dependency. From inside `hello`, create a sibling directory named `greeting` with these two new files.

**`../greeting/depbolt.toml`**

```toml
schema-version = 1

[package]
name = "greeting"
version = "0.1.0"

[build]
kind = "header-only"
cpp-standard = 20
include-dir = "include"
```

**`../greeting/include/greeting.hpp`**

```cpp
#pragma once

inline constexpr auto greeting = "Hello from a library!";
```

Register the dependency, resolve it and inspect the result.

```sh
depbolt add greeting --path ../greeting
depbolt update
depbolt tree
```

Replace the generated `src/main.cpp` in `hello` with

```cpp
#include <greeting.hpp>
#include <iostream>

int main() {
    std::cout << greeting << '\n';
}
```

Run `depbolt run`. The output should include `Hello from a library!`. The package supplies the include directory, so your source code needs only the header name.

To undo this example, restore the original main program, run `depbolt remove greeting` and then `depbolt update`.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Using depbolt in Your Organization](organization.md)
