# Bounded service diagnostics

Set `AINBOX_LOG_DIRECTORY` explicitly when starting `serve-core`; the old PostgreSQL
launcher was removed. Only `serve-core` initializes the file writer. Direct CLI
commands and JSON stdout are never captured. Existing service warning/startup
diagnostics are copied to files; raw native session events/messages are not.

Policy: UTF-8 `service` plus timestamp-suffixed archives, at most10files including
active, each at most50MiB, archives no older than14days. File-rotate0.9 (MIT) owns
renaming/discovery/count/age; a small adapter combines its two suffix policies
and rolls before splitting a UTF-8 character. No compression or unbounded file
fallback. SQL queries, request payloads, database connections and secrets are not
added as log events.

Startup applies retention; size rotation occurs while writing. The serve-core lifetime
performs hourly maintenance and rotates quiet active files after24hours; a long
stopped active file older than14days is removed rather than re-dated as new.
No cleanup runs while the service is stopped. Count/size can shorten history;
this is not a guaranteed14-day history or a hard realtime age quota.

Only owned log names are considered. Paths refuse links/junctions; an exclusive
service-log.lock prevents two writers. Databases/WAL, attachment files, receipts,
settings and build directories are never cleanup targets. Runtime has no dependency
on TodoGraph. A stopped service's restart performs its own retention.

An invalid log directory prevents serve startup with a clear stderr message.
Rotation/write failure disables file output, reports the problem on stderr, and
keeps serving; fix directory permissions/free space/another writer then restart.
It does not invent a second disk file or silently raise retention limits.

## Verification

Run the following through the existing shared build wrapper (unique SessionId):

```powershell
# Historical example; verify-log-retention.ps1 is local-only and not in Git.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-log-retention.ps1'''
```

The verification used a separate target directory.
No running executable is overwritten by the build. Tests use disposable filesystem
fixtures and CLI subprocesses without a database connection, Telegram or OpenCode
requests. They exercise strict bytes/count, UTF-8, age below count, idle rolling,
restart, ancient active files, second writer/Windows handle errors, startup error
capture and isolation from the consumer-key CLI.

After verification, `scripts/install-service-log-update.ps1 -Candidate <built-exe>
-ExpectedSha256 <verified-hash> -ExpectedProcessId <owned-pid>` performs this explicit
maintenance update: validates the exact installed exe/serve address/parent runner,
backs up the previous executable, stops only that process, waits for exit, copies
the verified candidate, starts the same runner, confirms health and new log marker.
The service currently has no external graceful-stop API, so this is a brief owned
process stop, not graceful drain. Never start overlapping Telegram pollers. On a
failure, report the exact stopped/started state and retain the previous executable;
no automatic code/data rollback is claimed.
