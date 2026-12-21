# imgkit Agent Guide

## Mission

Maintain a fast, safe Rust image optimizer and web asset kit generator with a clean library API and optional `cli` binary.

## Hard Boundaries

- Forbid `unsafe` code across the crate.
- Deny `unwrap`, `expect`, `dbg!`, `todo!`, `unimplemented!`, and wildcard imports in production code.
- Reject path traversal (`..`) and unbounded inputs on file I/O.
- Keep `clap` and `squelch` behind the optional `cli` feature.

## Core Rules

- Keep opaque images in native 3-channel RGB during resize and encode.
- Preserve deterministic output formats and machine-readable CLI errors via `squelch`.

## Verification

Run `cargo test --all-features --offline` and `cargo clippy --all-targets --all-features --offline -- -D warnings` with zero warnings before handoff.
