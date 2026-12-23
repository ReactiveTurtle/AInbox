# SQLx core 0.9.1 — AInbox dependency-feature patch

This directory is the published `sqlx-core` 0.9.1 crate, not a reimplementation.
Both upstream licenses are retained: `LICENSE-MIT` and `LICENSE-APACHE`.

- Registry: https://crates.io/crates/sqlx-core/0.9.1
- Upstream: https://github.com/launchbadge/sqlx
- Published source commit: `30f4eae0793ecaafbf6808623c84ff57e8001222`
- Crate archive SHA-256 (checked against the existing application Cargo.lock):
  `c08f9787cc5aff062567dea2205f8ae37a617b04342633ab4f74944858ea6072`

## The only upstream changes

`Cargo.toml` and its `Cargo.toml.orig` counterpart disable default features on
`futures-intrusive` and restore its `std` feature specifically for the three
non-Tokio runtime features. No Rust implementation files, SQL, migration/checksum
algorithms or cryptographic/locking primitives are changed.

With `_rt-tokio`, upstream `src/sync.rs` already uses `tokio::sync::Semaphore` and
`SemaphorePermit`; all futures-intrusive references are cfg-gated to other runtimes.
The upstream unconditional default `std` dependency nevertheless builds
`parking_lot`/`parking_lot_core`. This patch removes that unused dependency branch
from AInbox's legacy PostgreSQL/Tokio build, not an antivirus exclusion or renamed
executable. Other runtime feature definitions retain their previous std semantics;
they are not runtime-tested by AInbox's Tokio-only verification.

## Maintenance

The root manifest pins SQLx to exactly 0.9.1 and applies this local core through
`[patch.crates-io]`. `scripts/check-sqlx-core-patch.ps1` compares this copy against
the original cached registry archive with the SHA-256 above and verifies unchanged implementation,
the narrow manifest diff and actual selected dependency graph before compilation.
Update this copy deliberately with a new verified upstream archive, or remove it
when a compatible upstream release makes the unwanted dependency conditional.
Do not silently edit Rust sources here, fabricate crate versions or alter the
shared Cargo registry cache. Verify features/tests/migrations when upgrading.

This removes one confirmed blocked build-script from the selected graph. It does
not establish that an antivirus detection is false or guarantee no other detections.
