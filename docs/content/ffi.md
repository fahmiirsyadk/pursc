# C FFI

## Declare the foreign

The `spago.yaml` names the C file and maps each PureScript foreign to a C symbol and an arity.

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

## Write the C

```c
// ffi/native.c
#include <pursc.h>

uint64_t ps_c_add(uint64_t a, uint64_t b) {
  return pursc_int(pursc_to_int(a) + pursc_to_int(b));
}
```

The example uses `pursc_int` and `pursc_to_int` from `pursc.h` to convert between PureScript `Int` values and C integers.
