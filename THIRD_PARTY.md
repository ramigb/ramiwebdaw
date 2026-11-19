# Third-party licenses

RamiWebDAW is licensed AGPL-3.0-only (see `LICENSE`).

This file lists every third-party crate, package, and model the project uses,
with its version, license, and which part of the project uses it. Keep it up to
date when adding dependencies or pinned model downloads.

| Name | Version | License | Used by |
|------|---------|---------|---------|
| loro | 1.18 | MIT | crates/core (project document CRDT) |
| serde | 1.0 | MIT OR Apache-2.0 | crates/core (typed model) |
| serde_json | 1.0 | MIT OR Apache-2.0 | crates/core (commit message envelopes) |
| tempfile | 3.27 | MIT OR Apache-2.0 | crates/core (dev-only: save/open tests) |
