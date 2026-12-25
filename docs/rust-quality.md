# Rust quality guardrails

Development checks only: no installed service, owner account, database, Telegram
or OpenCode changes. These checks do **not** prove single responsibility, the
whole of SOLID, or correctness of runtime behavior.

## Architecture

`arch-lint.toml` names the existing source-neutral model: Inbox, choices, text
requests, Producer/Consumer contracts and their child modules. It forbids edges
from that model to application services, SQLite and OpenCode/Telegram/VK adapters,
and direct HTTP/database/Tokio/OS I/O paths. Serialization and existing schema
derives remain permitted; this is not a request to rewrite DTOs or split crates.

`tests/architecture.rs` uses the pinned **dev-only** `arch-lint =0.13.1`
(MIT OR Apache-2.0, MSRV1.88; project MSRV1.94). It runs in normal workspace
tests, using explicit repository configuration, never a user's global preset.
No tracing/thiserror/style policy is enabled merely because the tool offers it.
Transitive tooling dependencies are not added to the service's runtime dependency
section. No globally installed `cargo arch-lint` executable is needed.

The initial resolver selected `textwrap0.16.4` (through miette), which pulled
new ICU versions into shared resolution. The lock instead uses compatible
`textwrap0.16.2`; the pre-existing ICU versions were restored through Cargo's
supported precise resolution. Adoption verifies the pre-R051 lock with
`scripts/rust-quality/check-lock.cjs`: existing package versions, checksums and
resolved dependency edges must stay unchanged, apart from the root's authorized
dev dependency. Version qualifiers added to disambiguate duplicate package names
are normalized, not treated as actual dependency changes.

This is syntax-based analysis (`syn`), not rustc's resolved semantic graph:
macro expansions, re-export chains, type aliases and some cross-file/glob aliases
can evade it. Only the named model boundary is enforced, not all service-module
relationships; arbitrary new modules are not automatically classified as domain.
The source-discovery assertion and deliberately invalid fixtures guard against a
configuration which silently scans no useful files. The library's Session runner
skips parse errors by default; the test uses its supported Analyzer builder with
`fail_on_parse_error(true)`, preserving configured preset/declarative rules and
failing rather than silently dropping a malformed source file. Compile/tests
remain required.

## File and function budgets

Run the complete saved verifier through the shared build/test lock:

```powershell
& 'D:/Projects/boy-scout/scripts/invoke-verify.ps1' `
  -SessionId ('ainbox-rust-quality-'+[guid]::NewGuid().ToString('N')) `
  -Command "Set-Location 'C:/Users/denis.aktuganov/Desktop/AInbox'; & ./scripts/verify-rust-quality.ps1"
```

This runs actual positive/negative Clippy fixtures, architecture tests, extended
Clippy with a no-growth baseline, fmt, the **unchanged strict** default Clippy,
workspace tests and build. It saves logs, receipt, candidate exe/PDB, then cleans
its own `choices-target` intermediates through the existing finally hook. It does
not install the candidate or restart working processes. Node.js is development
tooling only, not a new Rust-service runtime dependency.

`scripts/check-rust-quality.cjs` selects:

| Check | Budget |
|---|---:|
| Rust source file physical lines, including comments/tests | 500 |
| Clippy `too_many_lines`, function code lines | 100 |
| Clippy `excessive_nesting` | 5 |
| Clippy `too_many_arguments` | 7 |

Scope: `src`, `tests`, `integrations/telegram/src`, including untracked files.
Generated outputs, vendor trees, historical migrations and JS/Angular sources
are outside this Rust-only check. Clippy analyzes the workspace/all targets.
The private Clippy configuration is in `scripts/rust-quality/clippy.toml` and
selected only for the extended pass. Non-selected Clippy warnings/compile errors
still fail; only these three metrics are evaluated against the explicit baseline.
`cognitive_complexity`, blanket `pedantic` and `restriction` are deliberately not
enabled: more warnings do not by themselves imply better design.

`scripts/rust-quality/baseline.json` records pre-existing oversized files and
diagnostic sites, not an exemption for whole directories. New files get500;
existing oversized files cannot exceed their recorded size. New lint sites and
increases of measured function length/argument count fail. Site identity uses
the primary source-span hash rather than a line number; nesting sites are exact
source-span exceptions, so editing one can require removing the violation.
Repeated cargo lib/test diagnostics are deduplicated. Source moves/renames do
not silently create budget in another file. Repository review is still needed
to prevent explicit allow attributes or deliberate baseline changes.

The one-time adoption flag `-InitializeBaseline` refuses to overwrite an existing
baseline. Normal runs never regenerate, enlarge or silently shrink it. When code
is improved, remove/reduce its baseline entry in the same reviewed change so the
old budget cannot return later; unused entries are not proof of remaining debt.
`-ResolveDependencies` is only for an explicitly authorized dependency change;
ordinary repeats use the already locked/offline dependencies.

### Продолжение после нехватки места

`-CompactDebug` отключает incremental и задаёт `debug=1` для dev/test: меньше
отладочной информации, но те же тесты, оптимизация и debug assertions. Профили
фиксируются в receipt; рабочая установка не меняется. Это не пропуск проверок.

`-ContinueVerifiedRun '<artifacts/rust-quality/...>'` продолжает оставшиеся
workspace tests/build только при наличии успешных fixtures/architecture/quality/
fmt/Clippy и совпадении исходных хешей проверенного среза. Успехи прошлого прогона
не выдаются за новые: receipt содержит `continuedFrom` и `reusedPhases`. Изменение
dev-runner для продолжения допускается отдельно от проверенных Rust/rules;
форматирование, изменение lock и повторное создание baseline в этом режиме
запрещены. До/после оставшихся проверок фиксируются также все Rust-исходники.

В R051 на C: закончилось место после всех узких проверок и строгого Clippy.
По отдельному согласию очищен только managed choices-target с временным
сохранением exe/PDB на D:; [границы и receipt](build-cache-cleanup.md).

## Verification status

Focused environment-restoration regression, through the same shared lock:

```powershell
& 'D:/Projects/boy-scout/scripts/invoke-verify.ps1' -SessionId ('ainbox-quality-environment-'+[guid]::NewGuid().ToString('N')) -Command "Set-Location 'C:/Users/denis.aktuganov/Desktop/AInbox'; & ./scripts/test-rust-quality-environment.ps1"
```

It creates a fresh `artifacts/quality-environment/<GUID>` by default. It executes
the actual verifier's parsed capture/setup/catch/nested-finally blocks, with phase
work and cleanup I/O faked: no Cargo, build, actual cache cleanup I/O or working
service lifecycle. On PowerShell 7.7.1/.NET 11.0.1, 12 cases × 8 names covered
absence, empty and exact Unicode across success and synthetic failures; an outer
audit separately checked presence and exact restoration. This is not a full patched
gate replay or a live cleanup-I/O failure test; other versions are unverified.
See [R057-12E evidence](../artifacts/architecture/R057-12/environment-fix-20261225-6e91b4/REPORT.md).

Actual Clippy positive/negative fixtures, all five architecture tests, extended
quality baseline, fmt and default strict Clippy passed in
`artifacts/rust-quality/d8678ff72ee74b918a6e7ee2d4ca6914`. It inspected138Rust files,
with29pre-existing oversized files and91existing diagnostic sites; old262package
versions/checksums/resolved edges were preserved. After disk recovery, continuation
`artifacts/rust-quality/3593a4d0a4904cc197baa8bc07fc4bd2` passed workspace tests
(343passed,15opt-in ignored), build and whitespace. It reuses the named successful
earlier phases after source-hash validation instead of claiming they ran twice.
Compact debug settings are recorded; no tests/debug assertions were disabled.
All captured Rust inputs remained unchanged. Exe/PDB were saved, finally cleanup
removed2.9GiB of intermediates; approximately6.4GiB remained free on C: afterward.
Service behavior is intentionally unchanged; no working installation/restart or
live Bot/native/owner-flow test is implied. MSRV1.94 and non-Windows platforms
were not run separately; actual toolchain was Rust/Clippy1.99.1 on Windows.
