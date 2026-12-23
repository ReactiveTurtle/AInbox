param([switch]$ResolveDependencyGraph, [switch]$FormatOwned, [ValidateSet('Storage','Http')][string]$Stage='Storage')
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/owner-auth/'+[Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$owned=@('src/service/owner_accounts.rs','src/sqlite/owner_accounts.rs','src/service.rs','src/sqlite.rs','src/sqlite/migrations.rs','src/sqlite/tests.rs')
if($Stage -eq 'Http'){$owned=@('src/service/admin.rs','src/service/owner_auth.rs','src/service/core.rs','src/service.rs','src/main.rs','tests/owner_auth_sqlite.rs')}
$result=[ordered]@{status='failed';stage=$Stage;session=$env:BOY_SCOUT_VERIFY_SESSION;cwd=$root;started=[datetimeoffset]::UtcNow.ToString('o');phases=@();cleanupStatus='not-started';workingInstallTouched=$false;modelCalls=0}
function Invoke-Phase([string]$Name,[scriptblock]$Command){
    & $Command *> (Join-Path $output ($Name+'.log'))
    $code=$LASTEXITCODE
    $result.phases+=@{name=$Name;command=$Command.ToString().Trim();cwd=(Get-Location).Path;exit=$code}
    Write-Host "$Name exit=$code"
    if($code -ne 0){throw "$Name failed ($code); see $output/$Name.log"}
}
Push-Location $root
try {
    $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target'
    $env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
    $env:AINBOX_TEST_DATABASE_URL=$null
    $env:AINBOX_ALLOW_COMPLETION_MODEL_CALLS=$null
    if($Stage -eq 'Http' -and $ResolveDependencyGraph){throw 'HTTP phase does not resolve dependencies'}
    if($Stage -eq 'Storage'){
    if($ResolveDependencyGraph){
        # Cargo's normal incremental resolver retains locked packages; assert that
        # all pre-existing package records except the root dependency list survive.
        Invoke-Phase resolve {cargo tree -p argon2 --prefix none --format '{p}'}
        $before=[IO.File]::ReadAllText((Join-Path $root 'artifacts/owner-auth/ITR087-phaseA/baseline/Cargo.lock'))
        $after=[IO.File]::ReadAllText((Join-Path $root 'Cargo.lock'))
        foreach($block in ($before -split '\[\[package\]\]' | Select-Object -Skip 1)){
            if($block -match '(?m)^name = "ainbox"$'){continue}
            if(-not $after.Contains($block.Trim())){throw 'An unrelated locked package record changed; stop for review'}
        }
        $result.oldLockedPackagesPreserved=$true
    }
    Invoke-Phase argonGraph {cargo tree --offline --locked -p argon2 --prefix none --format '{p}'}
    $packages=@(Get-Content (Join-Path $output 'argonGraph.log') | ForEach-Object {
        if($_ -match '^(\S+) v([^\s]+)'){@{package=@{name=$Matches[1];ecosystem='crates.io'};version=$Matches[2]}}
    } | Sort-Object { $_.package.name } -Unique)
    try {
        $audit=Invoke-RestMethod -Uri 'https://api.osv.dev/v1/querybatch' -Method Post -ContentType 'application/json' -Body (@{queries=$packages}|ConvertTo-Json -Depth 6)
        @{queriedAt=[datetimeoffset]::UtcNow.ToString('o');queries=$packages;response=$audit}|ConvertTo-Json -Depth 12|Set-Content (Join-Path $output 'osv-audit.json')
        $result.advisoryLookup='OSV crates.io exact Argon2 graph (includes RustSec index)'
        if(@($audit.results|Where-Object {$_.vulns}).Count){throw 'Advisories returned; inspect osv-audit.json before proceeding'}
        $result.knownAdvisories=0
    } catch {
        $result.advisoryError=$_.Exception.Message
        if($result.advisoryError -like 'Advisories returned*'){throw}
        Write-Warning "Advisory lookup unavailable: $($result.advisoryError)"
    }
    }
    if($Stage -eq 'Http'){
        $lockedHash=(Get-Content (Join-Path $root 'artifacts/owner-auth/ITR088-http/baseline-cargo-lock-sha256.txt') -Raw).Trim()
        if((Get-FileHash (Join-Path $root 'Cargo.lock') -Algorithm SHA256).Hash -ne $lockedHash){throw 'HTTP phase Cargo.lock differs from baseline'}
    }
    if($FormatOwned){Invoke-Phase formatOwned {rustfmt --edition 2024 --config skip_children=true @owned}}
    Invoke-Phase ownedFmt {rustfmt --edition 2024 --check --config skip_children=true @owned}
    if($Stage -eq 'Http'){
        Invoke-Phase ownerHttp {cargo test --offline --locked --test owner_auth_sqlite}
        Invoke-Phase adminModes {cargo test --offline --locked --lib service::admin::tests::}
        Invoke-Phase loginRate {cargo test --offline --locked --lib service::owner_auth::tests::}
        Invoke-Phase clippy {cargo clippy --offline --locked --lib --test owner_auth_sqlite -- -D warnings}
    }else{
    Invoke-Phase passwordsAndStorage {cargo test --offline --locked --lib owner_ -- --nocapture}
    Invoke-Phase migrationSuite {cargo test --offline --locked --lib sqlite::migrations::tests::}
    Invoke-Phase storageReopen {cargo test --offline --locked --lib sqlite::tests::local_file_migration_and_connection_settings_survive_reopen -- --exact}
    Invoke-Phase clippy {cargo clippy --offline --locked --lib -- -D warnings}
    }
    $result.status='passed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    try {
        $result.cleanupStatus='running'
        try {
            Invoke-AInboxPostCheckCleanup -Name choices-target *>&1 | ForEach-Object {
                $_ | Out-String | Add-Content (Join-Path $output 'cleanup.log')
                if($_ -is [System.Management.Automation.WarningRecord]){$result.cleanupStatus='deferred'}
                Write-Host $_
            }
            if($result.cleanupStatus -eq 'running'){$result.cleanupStatus='completed'}
        }catch{
            $result.cleanupStatus='failed';$result.cleanupError=$_.Exception.Message;$result.status='failed'
        }
    } finally {
        try {
            foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
            Pop-Location
        } finally {
            $result.finished=[datetimeoffset]::UtcNow.ToString('o')
            $result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $output 'receipt.json')
            Write-Host "Evidence: $output"
        }
    }
}
if($result.status -eq 'failed'){exit 1}
exit 0
