# OpenCode integration — isolated development package

Каноническое руководство: [установка и ограничения плагинов AInbox](../../docs/plugin-installation.md).

R053 (реализован и проверен, не установлен): новые вопросы получают optional
`projectContext{title,iconText?}` из точного native Project ID/canonical. Имя —
настроенное либо basename canonical; пригодный текстовый emoji — настроенный
либо общий📁. Project API читается через тот же проверенный SDK2.2.7 host/auth,
без загрузки URL/картинок, ensure/reload, новых action routes или модели.
Снимок фиксируется один раз; rename/reopen не переписывают старые вопросы.
Отсутствие display metadata не подавляет вопросы. Этот source-каталог сам не
переключает активную установку; рабочее применение требует отдельного согласия.

The experimental completion-only entrypoint is `src/index.mjs`. This source directory
does not activate itself. With explicit owner approval, the frozen
`r008-installed-global-20261216` package is now configured globally for the current
OpenCode 2.2.7 user. Native completion → Rust/SQLite → personal Inbox was checked,
followed by a local-to-global migration and real second-project sidebar/default-OFF
check. See the canonical guide above for exact evidence and limits. This is a local
development installation, not an NSIS release or complete Telegram integration.

The first slice is an OS-protected secret-store adapter. `publisher-token` and
`callback-key` have separate entries per connection profile. The profile is a
non-secret stable reference that must belong to one AInbox connection/location.
Missing credentials return `null`; inaccessible stores fail closed. No plaintext
fallback and no automatic registration on errors. Linux explicitly requires Secret
Service, not a memory-only keyutils fallback. Windows/macOS use native stores.

From the project root:

```powershell
npm.cmd --prefix integrations/opencode ci --ignore-scripts --no-fund --no-audit
npm.cmd --prefix integrations/opencode test
npm.cmd --prefix integrations/opencode run verify:keyring
```

`verify:keyring` creates one random fixture entry, reads it from another process,
removes it in `finally`, then checks absence from a third process. It never uses
real tokens, calls OpenCode, or sends messages. It does write its own temporary OS
credential; do not run it as a purely read-only diagnostic. A hard machine/process
termination can prevent cleanup; do not enumerate/delete other credentials.

Node verification alone does not establish native-addon compatibility inside
OpenCode. The separate Windows loader check below now covers loading, OS-store use
and process restart, not Linux/macOS, reboot persistence, native completion events
or callback actions. Runtime dependencies are not added to the Angular
UI or Rust executable; Node is a development check here, not AInbox service runtime.

The second slice is transport-only `startProviderHttp`: it binds strictly to
`127.0.0.1`, requires its own 256-bit bearer key and exact Host including port,
rejects browser Origin/Fetch Metadata and duplicate Authorization, limits JSON
input to 2 MiB, and redacts handler failures. It does not define public routes,
execute native actions, register in AInbox, or activate automatically.

`createRegistration` is a separately testable setup client for the existing
POST/GET integration API. It persists a non-secret marker before the first POST,
keeps the token only in the injected protected store, reuses it on reload and
never enrolls again automatically after revoke/missing token/unknown outcome.
A crash after token save can recover metadata through authenticated GET. Requests
use a direct literal-loopback socket without global agents/proxies or redirects.
Storage keys and OS-store profiles must be bound to the same explicit connection;
the completion setup binds them to the same core/profile/location/fixed port. A
foreign-occupied provider port fails before enrollment instead of being taken over;
managed completion-only leases in one host share the same configured transport.

Historical child-policy slice: the development Node run passed 90 tests against disposable
local HTTP/public-context fixtures. The independent log also reports 90 passed,
zero failed, but its child numeric exit was not captured; the outer runner exited
1 due to a runner defect, so this is not an independent command-exit-0 claim.
Entry syntax is checked separately. The earlier real Windows OS-store and OpenCode
2.2.7 loader checks remain separate evidence; they were not repeated for this slice.
Current exact-session watch verification: **108/108 Node tests**, the shared-contract
check and an independent production-JS source/controller scenario each completed
with child/wrapper exit **0/0**. The scenario uses a **stub native 2.2.7 context**,
memory secrets and local HTTP, not the actual host RPC/TUI. It verifies A/B initially
OFF, enabling only A, lost SET response followed by GET-only reconciliation, OFF and
re-enable without old-history publication, fresh post-cutoff completion and cleanup.
An isolated native pipeline now passes with real Rust/SQLite, Angular and production
plugin JS, but **stub** public 2.2.7 native context and memory secrets, not an installed
plugin/native event stream. See [core verification and limits](../../docs/core-api.md#выполненные-проверки-и-ограничения).

## Completion event path

Separate, inactive question work: `src/question-normalizer.mjs` maps the supported
explicit native2.2.7 forms to the agreed AInbox question projection. It preserves
field values/order and session/request attribution, rejects unverified defaults
and unsupported constraints, and never derives execution/message IDs from metadata.
It is **not imported by the entrypoint/source** and does not subscribe, publish,
execute actions or establish pending-state liveness. Guarded verification passed
12 targeted and130 full Node tests; no native/model calls or working activation.
See [question contract, evidence and rerun command](../../docs/question-publication-proposal.md#изолированный-native-mapper-itr-071).

`createCompletionBridge` filters exact tracked session IDs and explicit location/workspace
before native reads. Native 2.2.7 events may omit location: only an already watched
session (or one with a still-live owned completion) is then checked through addressed
public `session.get`, including exact directory/workspace/project. Missing or foreign
metadata rejects the event without advancing its checkpoint; no project is guessed.
It ignores untracked events before structural validation;
malformed tracked events fail closed with a redacted diagnostic. It correlates
execution success with the observed
`session.step.ended` assistant message ID, then reads public `session.context` for
that already-selected session and selects ONLY the exact known message ID. The
2.2.7 plugin context does not expose `session.message.get`. Current context can
omit messages after compaction: a missing/duplicate ID keeps the read unconfirmed,
never substitutes the latest assistant reply. Other context messages are not saved.
It does not scan sessions, fetch archived history, guess the latest session,
read OpenCode's DB/logs or invoke models. Public addressed `session.get` metadata
also validates scope and classifies roots/children. Missing context fails closed.

Only final assistant `text` parts are saved/sent, without reasoning/tools/raw events.
Blank finals do not fall back to older replies. Oversized finals report an error
and remain unconfirmed; they are not truncated. `sourceRef.executionId` is not
invented from a native event ID.

A single durable JSON snapshot contains native checkpoints, known pending reads and
unsent events. Network reads/sends do not hold its update lock. A new execution
queues terminal `obsolete` even while an earlier final read/send is pending;
obsolete drains before late active to prevent resurrection. An ambiguous HTTP
outcome retains the same event/ID. Acknowledgement-state write failure does not
discard the event. The file adapter in tests is **only a fixture**; plugin setup
uses public `ctx.storage`.

## Child-session notification policy

The owner controls the per-connection checkbox at `/?view=consumers`; new and
existing connections default OFF. No new plugin setup option is required.
Authenticated `GET /v1/integrations/current` supplies `includeChildSessions` and
`enabledSinceMillis`: OFF is `false`/`null`, ON requires a positive safe epoch-ms
cutoff. The source checks addressed public session metadata, not session names or
message wording, to classify tracked sessions. Exact-session watch and
location/workspace boundaries still apply; child watch ON never overrides this
independent default-OFF child policy. Neither switch discovers all children.

An active child completion is eligible only when its native `time.completed` is
**strictly greater than the latest enable cutoff**. Repeating ON preserves that
cutoff; OFF→ON starts a new one. There is no old-history catch-up. Independent
selected root sessions are unaffected by the child checkbox; unavailable or invalid
metadata fails closed rather than guessing root. Missing/invalid/unavailable child
policy blocks child publication, with no cached-permission fallback. Policy is
checked for child reads and again for queued sends/retries; an awaited recovery
read rechecks it before using the recovered timestamp. Confirmed `obsolete`
events are not gated by child permission or native availability.

Unknown publication outcomes retain the immutable event and the same idempotent
external ID, not a new registration/ID. A retry is still subject to current
metadata/policy/cutoff checks; suppressed old active events are not released by a
later enable. Full final text is retained without reasoning or silent truncation.
This assumes same-host, bounded clock skew; arbitrary clock jumps are not solved.

## Experimental setup options

Options are read from public `ctx.options`. Working activation is explicit and
separate from staging/isolated verification:

| Option | Meaning |
|---|---|
| `enabled` | Only literal `true` enables setup; disabled by default |
| `coreBaseUrl` | Explicit `http://127.0.0.1:<port>/` core connection, without URL secrets |
| `profileId` | Stable, non-secret connection profile reference (1–128 ASCII letters/digits/underscore/hyphen) |
| `providerPort` | Explicit fixed free local port; never automatically replaced on bind failure |
| `sessions` | Optional/empty; explicit unique IDs seed ON only a brand-new journal, not a continuing selection or forced re-enable; no wildcard/all-session mode |
| `retryIntervalMs` | Optional explicit interval, 1000…2147483647; absent means startup/events only, no hidden retry timer |

For global configuration, locations in the **same OpenCode host** now lease one
completion-only listener at the configured `providerPort`. The host-global,
versioned registry is necessary: OpenCode 2.2.7 loads separate module instances
per location. Journals, publisher credentials, native clients and watch handlers
remain location-owned; registration URLs and connection keys are unchanged.
Releasing one lease does not close another location's listener; the last release
closes it. Duplicate ownership of the same connection fails closed. Foreign port
owners (including another OpenCode process) are never adopted; no random-port
fallback is introduced. This reserved listener still has **no callback actions**.
Native config/location reload can reload multiple locations and temporarily remove
the listener; recovery is not a promise of uninterrupted callbacks or event replay.

The shared-listener slice passed 116 Node tests and a private real OpenCode 2.2.7
resource check. A separate actual production-plugin/SDK-RPC check loaded two
locations on one port with distinct protected credentials: new sessions were OFF,
only A was enabled, B remained OFF, and watch/identity survived reload without
reenrollment. Its two sessions and credentials were removed. These checks do not
prove TUI rendering, a native completion/model run, Telegram delivery or global
working activation.

Subsequent private native TUI verification rendered OFF, selected the palette
command, and rendered server-confirmed ON for A while B stayed OFF. A separate
copied Rust/SQLite check admitted one full final only for A, retained one item on
duplicate, blocked the next final after OFF, and preserved history after restart;
its native events/metadata were stubs, not a model run. That activation was held
because a later native-message-read change was outside the tested freeze; its
authorship was not established. The subsequently approved global freeze preserves
the exact-context reader and sidebar. It passed 118 tests and a private real-host
local-to-global identity/watch migration check, including private process restart.

### Plugin-owned default and separate popups (R039, installed locally)

Current source keeps the completion default in OpenCode's public plugin storage,
shared across projects of that OpenCode store. It does not change AInbox's policy
or other Producers. Two separate controls open native selects: session
`inherit / on / off` and plugin default `on / off`, with the current value shown.
Session overrides, CAS, no automatic SET retry, question bypass and future-only
cutoff remain. The first read migrates the newest last-observed old default from
plugin journals without resetting journals or identities; a fresh store starts ON.
The misplaced AInbox global UI and its policy endpoints were removed from source
with the owner's explicit approval; historical SQL migrations/table/data remain.
The owner approved deployment: r027 and the new core/UI are installed, all 80 loaded
source locations report r027, and one existing visible client shows both controls.
Core was restarted; OpenCode/adapter were not. Hidden tabs and remaining clients
are not proven updated; no client reload was performed. See
[completion policy](../../docs/completion-policy.md) for scope and transition limits.

### Earlier completion default and inheritance (R036)

The locally installed r023 package adds one instance-wide AInbox completion default (initial ON,
explicit owner decision) and session modes `inherit / on / off`. All new/default
session settings inherit; previous explicit toggles survive the v2→v3 journal
migration. Click cycles inherit→on→off; the palette also has a read-only refresh.
The dated default-OFF verification records below describe earlier packages,
not the new package. r023 was applied via config watcher on 2026-12-23 without
restarting the shared OpenCode server. Addressed AInbox/boy-scout server metadata
and an additional current-session TUI were checked; all pre-existing windows and
hidden tabs are not proven updated. A legacy completion-only transport must be
quiesced through plugin configuration before the callback-capable listener starts.
See [completion policy](../../docs/completion-policy.md) for wire and limits.

### Earlier persistent exact-session watch verification

Normal new sessions start OFF. Watch is server-owned per exact session and persists
across executions/reloads until explicitly OFF; no parent/fork inheritance or
last-active-session fallback. `sessions` is legacy initial seed only: after v2 state
exists, changing that list does not create sessions, re-enable an OFF watch or
change connection identity. Completion ends an execution, not the session.

A normal OFF→ON sets a fresh cutoff; native `message.time.completed` must be
**strictly greater** than it. No-op ON keeps the cutoff. Valid migrated legacy
sessions and a brand-new journal's explicit seed use cutoff 0 to retain legacy
queued eligibility. OFF suppresses not-yet-started active delivery without deleting
history or inventing `obsolete`; genuine continuation cleanup still works while
OFF. An already-begun POST may finish after OFF; cancellation/rollback is not promised.

The separate opt-in `./tui` entrypoint implements a sidebar control and palette
action for the exact displayed session, with no extra hotkey. It shows acknowledged
server state only, pending/error/unknown states and navigation guards; unknown SET
outcomes/conflicts reconcile with GET, never automatic mutating retry. This is
shown in the working terminal below the session title, including an unchecked
new session in a second real Git project (canonical guide above).
In native 2.2.7 the TUI receives empty `context.options` even when the server part
is enabled. Therefore loading the TUI part opts into displaying the control; only
an exact addressed RPC response makes it actionable. The server still requires
literal `enabled: true`. A disabled/unavailable source shows unknown/error and can
only be reread, not toggled; the TUI cannot enable integration setup or enrollment.
Private native production TUI rendering/keymap and addressed SDK RPC were checked
as described above. Mouse interaction and reconnect remain unverified. Global
working activation is scoped to the current managed 2.2.7 host. Loading the server package does not
authorize automatic TUI activation or working configuration changes.

Installed hover-only UI update (2026-12-17): the actionable completion row
uses the semantic raised background and underline while hovered; loading/pending
or unknown-address controls do not show the active hover state. Controller/RPC and
the acknowledged checkbox value are unchanged. In a private native2.2.7 TUI, human
mouse movement produced the highlighted frame (4140 changed label-region pixels)
and5 enter/4 leave events with zero `setWatch` calls. Five controller tests pass.
The observer run itself failed afterward on its diagnostic-copy filename collision;
the helper is corrected, but no whole-run PASS or post-leave pixel-restoration claim
is made. The full118-test Node run separately has117 passing and one HTTP
`ECONNRESET` failure (BSR-8e9625259ca9f11362870d9757232a7b). After explicit approval,
the global package reference was switched to `r019-hover-20261217-fb68a7f7`.
Exactly `src/tui.tsx` differs from the previous global snapshot;23 other files,
including server code and dependencies, are identical. The config watcher activated
the package without a server restart. Three addressed watch ACKs, revisions and
cutoffs were preserved. Working-terminal hover was not replayed after deployment.
Evidence: `artifacts/hover-deployment/766dbb5d4b034a1d9c7ab4e1cd5680bf/installation.json`.

Only OpenCode 2.2.7 is currently allowed because that public contract was inspected.
Read and send workers are independent, so a slow native read does not delay an
already-known obsolete publication. Unload aborts the subscription/native reads
and closes only the listener owned by this setup. A 401 on publication stops the
source; it does not enroll again. Unknown enrollment outcome requires explicit
recovery; reloading is not a new registration attempt.

Changing core/profile/port/location defines a different connection and can create
a separate registration. An unchanged reload reuses identity. Journal v2 keeps the
same storage key/connection identity, binds connection+directory+workspace+project
rather than watch selection, and migrates valid v1 trackers, sequence/current,
pending reads and outbox/unknown outcomes without changing their original event
namespace/external IDs. Foreign/corrupt/future journals are rejected without overwrite.
The old v1 plugin **cannot read v2**: rollback needs an agreed host-supported backup
and ordering plan before installation, not a live-DB file copy, state reset/deletion
or automatic re-enrollment.

### Still not implemented or verified

- Callback enrollment, questions, permissions, follow-up actions and Telegram delivery.
- The reserved callback listener has no action routes; its temporary unknown bearer
  key is not enrolled in AInbox. This is completion-only, not a working reverse API.
- Replay, complete missed-history recovery, automatic event-stream reconnection,
  queue capacity/retention policy and a chosen retry policy for the working profile.
  Confirmed events remain queued until acknowledgement; no silent TTL discard.
- A dropped native stream stops this source with a static diagnostic. There is no
  automatic fallback to AInbox's old polling. Events before subscription/missed
  final-step context cannot be claimed recovered.
- Broad OS/version/other-server coverage, actual child completion traffic,
  reconnect and reverse actions. The earlier isolated Rust/SQLite/Angular policy
  pipeline used stub native events; separate later native completion/UI and global
  activation evidence is described in the canonical guide. A standalone TSX
  typecheck is not implied by successful runtime rendering.

Protected combined verification (including a temporary OS credential):

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-opencode-plugin.ps1'' -Keyring'
```

## Real isolated OpenCode loader check

`scripts/verify-loader.mjs` starts only its own foreground OpenCode 2.2.7 with
unique HOME/XDG/DB/config paths and a random in-memory server password. It uses
the actual package/SDK loader, native keyring, public storage and a disposable
loopback AInbox HTTP fixture. It creates no sessions, calls no model and does not
connect to the shared service, real AInbox or Telegram. Provider use is denied
in its isolated configuration. Raw server output (which may contain its password)
is discarded. Only its own temporary credential is removed in finally.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-opencode-plugin.ps1'' -Loader'
```

2026-12-14: 59 Node tests and 8 real-loader checks PASS, including disabled/enabled
setup, protected credential use, identity reuse after reload and a fresh OpenCode
process, anonymous callback rejection, listener release and credential removal.
No native completion event, form/permission reply, Rust core, delivery channel,
OS reboot or production activation is proven by this check.

## Stage a local Windows x64 package (OpenCode 2.2.7)

Choose a **new** name (1–64 ASCII letters, digits, `_` or `-`; start with a letter
or digit; no Windows device names). Staging writes only to
`artifacts/opencode-staging/<name>` and temporary work under the same staging root.
It requires Windows x64 Node.js 24+, `npm.cmd` and access to the public npm registry
for the locked keyring packages; it does not read user/global npm configuration.

Run these examples from PowerShell. Replace both example paths, use a unique
`SessionId` for each invocation, and use the same new staging name in both
commands. Keep the quotes around the `-File` path and the doubled single quotes
around each script path inside `-Command`.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/stage-opencode-plugin.ps1'' -Name my-win-x64-stage'
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-opencode-plugin.ps1'' -StagedName my-win-x64-stage'
```

The first command copies the manifest, lock and an explicit runtime-source list;
`npm ci` includes only locked production dependencies for Windows x64 (including
the optional native keyring addon) with lifecycle scripts disabled. The addon and
wrapper retain their bundled license notices. An existing output is not overwritten.
There are no tests, verifier scripts, config or credentials in the package. The
OpenCode host still provides `@opencode/plugin`; it is not vendored.

Current watch/TUI package preparation was independently checked on 2026-12-16:
actual staging completed with child/wrapper exit **0/0** (its guarded isolated
`npm ci` succeeded), then the independent package checker exited **0/0**. All
11 runtime files plus manifest/lock were byte-identical to source; both exports
and all 10 literal relative import edges had existing in-package targets. The
24-file allowlist retained keyring 2.1.2/Windows-addon licenses, with no reparse
links, extra dependencies/config/secrets; its own work directory was cleaned.
All 19 inputs and 24 prepared-file hashes stayed stable. This ignored local output
is neither published nor installed. File/import-path checks do not load the SDK,
native addon or TUI; the earlier real-loader result does **not** validate this new package.

The optional second command uses the same private loader fixture as above, but
loads the staged entry and uses the staged keyring adapter in the observer. It
requires an existing, writable `%LOCALAPPDATA%\Temp\opencode` directory. On a
clean profile, create this directory first if missing: the verifier calls
`mkdtemp` to create its own child but does not create the parent. The check
briefly enables the plugin **only in the disposable fixture** to check registration,
reload and process restart, and cleans up its own temporary OS credential. Staging
itself does not run setup, modify a host configuration, or activate anything.
This is not a release, installer or completion-event end-to-end check.
