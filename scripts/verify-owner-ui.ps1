param([switch]$FormatOwned)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/owner-auth/'+[Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$rust=@('src/service/admin.rs','src/service/owner_auth.rs','src/main.rs','src/service.rs','tests/owner_auth_sqlite.rs')
$ui=@('web/src/app/app.ts','web/src/app/app.html','web/src/app/app.config.ts','web/src/app/consumer-access.ts','web/src/app/owner-session-policy.ts','web/src/app/owner-session.ts','web/src/app/owner-auth.interceptor.ts','web/src/app/owner-login.ts','web/src/app/owner-login.html')
$result=[ordered]@{status='failed';stage='DirectRegistration';session=$env:BOY_SCOUT_VERIFY_SESSION;cwd=$root;started=[datetimeoffset]::UtcNow.ToString('o');phases=@();cleanupStatus='not-started';workingInstallTouched=$false;browserLaunched=$false;realGrantCreated=$false}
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
    if($FormatOwned){
        Invoke-Phase rustFormat {rustfmt --edition 2024 --config skip_children=true @rust}
        Invoke-Phase uiFormat {node web/node_modules/prettier/bin/prettier.cjs --write @ui}
    }
    Invoke-Phase rustFmt {rustfmt --edition 2024 --check --config skip_children=true @rust}
    Invoke-Phase uiFmt {node web/node_modules/prettier/bin/prettier.cjs --check @ui}
    Invoke-Phase nodeSyntax {node --check scripts/check-owner-auth-policy.cjs}
    Invoke-Phase policy {node scripts/check-owner-auth-policy.cjs}
    $nativeInputs=@(Get-ChildItem (Join-Path $root 'src'),(Join-Path $root 'migrations/sqlite') -Recurse -File | ForEach-Object {@{path=[IO.Path]::GetRelativePath($root,$_.FullName).Replace('\','/');sha256=(Get-FileHash $_.FullName -Algorithm SHA256).Hash}})
    foreach($path in @('Cargo.toml','Cargo.lock')){$nativeInputs+=@{path=$path;sha256=(Get-FileHash (Join-Path $root $path) -Algorithm SHA256).Hash}}
    $nativeInputs|ConvertTo-Json|Set-Content (Join-Path $output 'native-source-manifest.json') -Encoding utf8
    Invoke-Phase ownerHttp {cargo test --offline --locked --test owner_auth_sqlite}
    Invoke-Phase adminModes {cargo test --offline --locked --lib service::admin::tests::}
    Invoke-Phase loginRate {cargo test --offline --locked --lib service::owner_auth::tests::}
    Invoke-Phase nativeBuild {cargo build --offline --locked --bin ainbox}
    Invoke-Phase clippy {cargo clippy --offline --locked --lib --bin ainbox --test owner_auth_sqlite -- -D warnings}
    foreach($entry in $nativeInputs){if((Get-FileHash (Join-Path $root $entry.path) -Algorithm SHA256).Hash -ne $entry.sha256){throw 'Native source changed during scoped verification'}}
    # Formatting owned inputs may update their bytes; snapshot actual build inputs now.
    $uiInputs=@(Get-ChildItem (Join-Path $root 'web/src') -Recurse -File | ForEach-Object {@{path=[IO.Path]::GetRelativePath($root,$_.FullName).Replace('\','/');sha256=(Get-FileHash $_.FullName -Algorithm SHA256).Hash}})
    $uiInputs|ConvertTo-Json|Set-Content (Join-Path $output 'ui-source-manifest.json') -Encoding utf8
    Invoke-Phase angular {node scripts/build-workspace-ui.cjs dist/owner-direct-registration-verify}
    foreach($entry in $uiInputs){if((Get-FileHash (Join-Path $root $entry.path) -Algorithm SHA256).Hash -ne $entry.sha256){throw 'UI source changed during staged build'}}
    $result.candidate=Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox.exe'
    $result.candidateSha256=(Get-FileHash $result.candidate -Algorithm SHA256).Hash
    $result.uiDirectory='web/dist/owner-direct-registration-verify/browser'
    $result.status='passed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    try {
        $result.cleanupStatus='running'
        try {
            Invoke-AInboxPostCheckCleanup -Name choices-target *>&1|ForEach-Object {
                $_|Out-String|Add-Content (Join-Path $output 'cleanup.log')
                if($_ -is [System.Management.Automation.WarningRecord]){$result.cleanupStatus='deferred'}
                Write-Host $_
            }
            if($result.cleanupStatus -eq 'running'){$result.cleanupStatus='completed'}
        }catch{$result.cleanupStatus='failed';$result.cleanupError=$_.Exception.Message;$result.status='failed'}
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
