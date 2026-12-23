# Disposable backup/owner-preservation checks only; never installs or reads working data.
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$output=Join-Path $root ('artifacts/telegram-update-tools/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
Push-Location $root
try{
    foreach($file in @('scripts/install-telegram-update.ps1','scripts/prepare-telegram-control.ps1')){
        $tokens=$null;$errors=$null
        [void][Management.Automation.Language.Parser]::ParseFile((Join-Path $root $file),[ref]$tokens,[ref]$errors)
        if($errors.Count){throw "PowerShell parse failed: $file"}
    }
    foreach($file in @('scripts/backup-sqlite-deploy.cjs','scripts/check-preserved-owner.cjs','scripts/check-telegram-installed.cjs')){
        & node --check $file
        if($LASTEXITCODE -ne 0){throw "JavaScript parse failed: $file"}
    }
    $probe=Join-Path $output 'wal-fixture'
    & node scripts/backup-sqlite-deploy.cjs --self-test $probe *> (Join-Path $output 'backup-self-test.log')
    if($LASTEXITCODE -ne 0){throw 'Disposable WAL-aware backup self-test failed'}
    @'
const { DatabaseSync } = require('node:sqlite');
const { spawnSync } = require('node:child_process');
const path = require('node:path');
const assert = require('node:assert/strict');
const folder = process.argv[2];
const source = path.join(folder, 'source.sqlite3');
const copy = path.join(folder, 'owner-backup.sqlite3');
const edit = sql => { const db = new DatabaseSync(source); try { db.exec(sql); } finally { db.close(); } };
function run(file, args, expected) {
  const result = spawnSync(process.execPath, [file, ...args], { encoding: 'utf8' });
  assert.equal(result.error, undefined);
  assert.equal(result.status, expected, 'Unexpected maintenance helper result');
}
edit("CREATE TABLE owner_account(id INTEGER PRIMARY KEY, login TEXT, password_phc TEXT, created_at_millis INTEGER); INSERT INTO owner_account VALUES(1,'fixture-owner','not-a-real-password-phc',123)");
run('scripts/backup-sqlite-deploy.cjs', ['--backup', source, copy], 0);
run('scripts/check-preserved-owner.cjs', [source, copy + '.manifest.json'], 0);
edit("UPDATE owner_account SET password_phc='changed-fixture-phc'");
run('scripts/check-preserved-owner.cjs', [source, copy + '.manifest.json'], 1);
edit("UPDATE owner_account SET password_phc='not-a-real-password-phc'; UPDATE _sqlx_migrations SET success=0");
run('scripts/check-preserved-owner.cjs', [source, copy + '.manifest.json'], 1);
console.log(JSON.stringify({ status: 'passed', unchangedOwnerAccepted: true, changedPasswordRejected: true, changedMigrationHistoryRejected: true, workingDataTouched: false }));
'@ | Set-Content -LiteralPath (Join-Path $output 'owner-self-test.cjs')
    & node (Join-Path $output 'owner-self-test.cjs') $probe *> (Join-Path $output 'owner-self-test.log')
    if($LASTEXITCODE -ne 0){throw 'Disposable owner/password/history preservation checks failed'}
    @{status='passed';workingInstallationTouched=$false;walBackup=$true;ownerPreservation=$true;syntax=$true}|ConvertTo-Json|Set-Content (Join-Path $output 'receipt.json')
    Write-Host "Update tools PASS: $output"
}finally{Pop-Location}
