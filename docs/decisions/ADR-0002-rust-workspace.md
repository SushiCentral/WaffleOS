# ADR-0002: Small stable Rust workspace

Status: Accepted and implemented.

Use the requested seven crates because each has real code in this slice. Keep
package value/wire types in the API crate so clients do not link native provider
implementation. Use serde/JSON, TOML, Tokio and tracing; Linux identity uses safe
nix wrappers and Tokio peer credentials. Forbid unsafe code in workspace crates.
Require stable Rust >=1.94, matching the inspected toolchain family, rather than
claiming an untested older compiler baseline. Commit Cargo.lock.

Consequences: portable mocks/protocol tests run on Windows. Linux cfg paths need
separate compile and runtime verification. Tests belong to crates, not a separate
root harness. Licensing is handled separately in ADR-0004. There are no empty
feature crates, speculative event bus or UI framework dependencies.
