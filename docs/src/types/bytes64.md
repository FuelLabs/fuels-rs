# `Bytes64`

`Bytes64` comes from the `fuel_types` crate and is re-exported by the SDK as `fuels::types::Bytes64`. It is a wrapper around a 64-byte array: `pub struct Bytes64([u8; 64]);`. It has the same constructors and traits as `Bytes32`, but holds twice as many bytes.

These are the main ways of creating a `Bytes64`:

```rust,ignore
{{#include ../../../examples/types/src/lib.rs:bytes64}}
```

Like `Bytes32`, `Bytes64` implements the `fmt` module's `Debug`, `Display`, `LowerHex` and `UpperHex` traits. For example, you can get the display and hex representations with:

```rust,ignore
{{#include ../../../examples/types/src/lib.rs:bytes64_format}}
```

For a full list of implemented methods and traits, see the [fuel-types documentation](https://docs.rs/fuel-types/latest/fuel_types/struct.Bytes64.html).
