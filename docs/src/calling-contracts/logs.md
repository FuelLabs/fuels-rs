# Logs

Whenever you log a value within a contract method, the resulting log entry is added to the log receipt and the variable type is recorded in the contract's ABI. The SDK lets you parse those values into Rust types.

Consider the following contract method:

```rust,ignore
{{#include ../../../e2e/sway/logs/contract_logs/src/main.sw:produce_logs}}
```

You can access the logged values in Rust by calling `decode_logs_with_type::<T>` from a `CallResponse`, where `T` is the type of the logged variables you want to retrieve. The result will be a `Vec<T>`:

```rust,ignore
{{#include ../../../e2e/tests/logs.rs:produce_logs}}
```

You can use the `decode_logs()` function to retrieve a `LogResult` struct containing a `results` field that is a vector of `Result<String>` values representing the success or failure of decoding each log.

```rust, ignore
{{#include ../../../e2e/tests/logs.rs:decode_logs}}
```

Due to possible performance hits, it is not recommended to use `decode_logs()` outside of a debugging scenario.

> **Note:** String slices cannot be logged directly. Use the `__to_str_array()` function to convert it to a `str[N]` first.

## Decoding logs when a call fails

When a contract call fails, for example because of `require` or `revert_with_log`, there is no `CallResponse` to decode logs from. The receipts are still available in the returned error, and you can decode them with the call's log decoder.

Consider the following contract method, which logs a few values and then reverts:

```rust,ignore
{{#include ../../../e2e/sway/logs/contract_revert_logs/src/main.sw:require_with_additional_logs}}
```

Match on `Error::Transaction(Reason::Failure { receipts, .. })` to get the receipts. Save the decoder from the call before executing it, because executing the call consumes it:

```rust,ignore
{{#include ../../../examples/contracts/src/lib.rs:decode_logs_on_revert}}
{{#include ../../../examples/contracts/src/lib.rs:decode_logs_on_revert_end}}
```

The decoded logs include both the values logged explicitly and the value passed to `require` or `revert_with_log`. The same error and decoder can be used when a [simulated call](./simulation.md) fails.

If the contract calls [other contracts](./other-contracts.md), pass those contracts to `with_contracts()` before saving the decoder so that their logs can be decoded as well. Logs that cannot be decoded are available through `logs.filter_failed()`.
