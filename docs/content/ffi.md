Anything that is already C can stay C. A project names its C file in the manifest, and each PureScript foreign maps to a C symbol and an arity.

## Declare the foreign

```yaml
# spago.yaml
package:
  name: my-app
  dependencies: [prelude, effect, console]
  ffi:
    - lib: ffi/native.c
      linkFlags: []
      foreigns:
        Native.cAdd: { symbol: ps_c_add, arity: 2 }
```

- **`lib`** is the C file, compiled and linked with the program.
- **`linkFlags`** are passed to the linker, for a library the C needs.
- **`foreigns`** maps a PureScript foreign to a C symbol and the number of arguments it takes.

## Write the C

```c
// ffi/native.c
#include <pursc.h>

uint64_t ps_c_add(uint64_t a, uint64_t b) {
  return pursc_int(pursc_to_int(a) + pursc_to_int(b));
}
```

The example uses `pursc_int` and `pursc_to_int` from `pursc.h` to convert between PureScript `Int` values and C integers. The header also carries the constructors for the other value shapes, so a foreign can build and take apart PureScript values without knowing how they are laid out.
