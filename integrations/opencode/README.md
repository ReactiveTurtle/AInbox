# OpenCode integration — isolated development package

Каноническое руководство: [установка и ограничения плагинов AInbox](../../docs/plugin-installation.md).

An experimental completion-only plugin entrypoint now exists at `src/index.mjs`.
It is **not installed or active**. This directory is deliberately outside
`.opencode/plugins`; no working OpenCode configuration is changed. The actual
OpenCode 2.2.7 loader/native-addon combination passed an isolated Windows check on
2026-12-14. This is not a production installation or Rust core/end-to-end check.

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
the completion setup binds them to the same core/profile/location/fixed port. A busy
provider port fails before enrollment instead of taking over another listener.

Current checks: 59 tests pass against disposable local HTTP/public-context fixtures,
including a different-process resend after a lost HTTP receipt, plus a real Windows
OS-store smoke. Entry syntax is checked separately, without substituting a fake SDK
module. A separate real OpenCode loader check now passes; the unbuilt Rust core
remains unverified.

## Completion event path

`createCompletionBridge` filters exact selected session IDs, location and workspace
before any native read. It correlates execution success with the observed
`session.step.ended` assistant message ID, then calls only public addressed
`session.message.get`. It does not scan sessions/history, guess the latest session,
read OpenCode's DB/logs or invoke models. Missing context fails closed.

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

## Experimental setup options

No current config is edited and no enabled production example is supplied before
the isolated runtime gate. Options are read from public `ctx.options`:

| Option | Meaning |
|---|---|
| `enabled` | Only literal `true` enables setup; disabled by default |
| `coreBaseUrl` | Explicit `http://127.0.0.1:<port>/` core connection, without URL secrets |
| `profileId` | Stable, non-secret connection profile reference (1–128 ASCII letters/digits/underscore/hyphen) |
| `providerPort` | Explicit fixed free local port; never automatically replaced on bind failure |
| `sessions` | Nonempty explicit unique session ID list; no wildcard/all-session mode |
| `retryIntervalMs` | Optional explicit interval, 1000…2147483647; absent means startup/events only, no hidden retry timer |

Only OpenCode 2.2.7 is currently allowed because that public contract was inspected.
Read and send workers are independent, so a slow native read does not delay an
already-known obsolete publication. Unload aborts the subscription/native reads
and closes only the listener owned by this setup. A 401 on publication stops the
source; it does not enroll again. Unknown enrollment outcome requires explicit
recovery; reloading is not a new registration attempt.

Changing core/profile/port/location defines a different connection and can create
a separate registration. An unchanged reload reuses identity. Changing session
selection for existing queued state fails closed pending explicit reconciliation;
do not bypass this by deleting stored state.

### Still not implemented or verified

- Callback enrollment, questions, permissions, follow-up actions and Telegram/UI delivery.
- The reserved callback listener has no action routes; its temporary unknown bearer
  key is not enrolled in AInbox. This is completion-only, not a working reverse API.
- Replay, complete missed-history recovery, automatic event-stream reconnection,
  queue capacity/retention policy and a chosen retry policy for the working profile.
  Confirmed events remain queued until acknowledgement; no silent TTL discard.
- A dropped native stream stops this source with a static diagnostic. There is no
  automatic fallback to AInbox's old polling. Events before subscription/missed
  final-step context cannot be claimed recovered.
- Native completion-event/addressed-read end-to-end inside actual OpenCode;
  Rust/SQLx/SQLite HTTP scenario; production activation. The Windows loader/keyring
  setup/reload/process-restart gate passed independently with an HTTP fixture.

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

The optional second command uses the same private loader fixture as above, but
loads the staged entry and uses the staged keyring adapter in the observer. It
requires an existing, writable `%LOCALAPPDATA%\Temp\opencode` directory. On a
clean profile, create this directory first if missing: the verifier calls
`mkdtemp` to create its own child but does not create the parent. The check
briefly enables the plugin **only in the disposable fixture** to check registration,
reload and process restart, and cleans up its own temporary OS credential. Staging
itself does not run setup, modify a host configuration, or activate anything.
This is not a release, installer or completion-event end-to-end check.
