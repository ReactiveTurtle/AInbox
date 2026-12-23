param([switch]$FormatOwned,[switch]$AllowLockUpdate,[switch]$TargetedOnly)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/telegram-consumer-verify/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_TEST_EXE')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$owned=@('integrations/telegram/src/lib.rs','integrations/telegram/src/http.rs','integrations/telegram/src/journal.rs','integrations/telegram/src/setup.rs','integrations/telegram/src/secrets.rs','integrations/telegram/src/main.rs','integrations/telegram/src/runner.rs','tests/telegram_consumer.rs','tests/support/telegram_continuous.rs')
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;phases=@();realTelegramCalls=0;nativeCalls=0;modelCalls=0;installed=$false;workingCredentialStoreWrites=0;isolatedCredentialProbe=$false;targetedOnly=[bool]$TargetedOnly}
$adapterLeaves=@('ainbox-telegram.exe','ainbox_telegram.pdb','ainbox-telegram.d','ainbox-telegram.pdb','libainbox_telegram.rlib','libainbox_telegram.d')
$adapterOutputsOwned=$false
function Invoke-Phase([string]$Name,[scriptblock]$Command){
    & $Command *> (Join-Path $output ($Name+'.log'))
    $code=$LASTEXITCODE
    $result.phases+=@{name=$Name;exit=$code}
    Write-Host "$Name exit=$code"
    return $code
}
Push-Location $root
try {
    $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target'
    $env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
    $env:AINBOX_TEST_DATABASE_URL=$null
    $env:AINBOX_ALLOW_COMPLETION_MODEL_CALLS=$null
    foreach($leaf in $adapterLeaves){if(Test-Path -LiteralPath (Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf))){throw "Pre-existing adapter build artifact requires inspection before overwrite: $leaf"}}
    $adapterOutputsOwned=$true
    if($FormatOwned){rustfmt --edition 2024 --config skip_children=true @owned;if($LASTEXITCODE -ne 0){throw 'Owned fmt failed'}}
    if($AllowLockUpdate){
        $before=[IO.File]::ReadAllText((Join-Path $root 'Cargo.lock'))
        $before|Set-Content (Join-Path $output 'before-Cargo.lock')
        if((Invoke-Phase lockAdmission {cargo check --offline -p ainbox-telegram}) -ne 0){throw 'Workspace package lock admission failed'}
        $registry='(?ms)^\[\[package\]\]\r?\n(?:(?!^\[\[package\]\]).)*?^source = "registry\+[^\r\n]+(?:(?!^\[\[package\]\]).)*'
        $previous=@([regex]::Matches($before,$registry)|ForEach-Object {$_.Value.Trim() -replace "`r",''})
        $current=@([regex]::Matches([IO.File]::ReadAllText((Join-Path $root 'Cargo.lock')),$registry)|ForEach-Object {$_.Value.Trim() -replace "`r",''})
        if(Compare-Object $previous $current){throw 'Registry lock entries changed; inspect, do not continue'}
        $result.registryDependenciesUnchanged=$true
    }
    $tokens=$null;$parseErrors=$null
    [void][Management.Automation.Language.Parser]::ParseFile((Join-Path $root 'scripts/telegram-consumer.ps1'),[ref]$tokens,[ref]$parseErrors)
    if($parseErrors.Count){throw 'Secure input helper parse failed'}
    $result.inputHashes=@(($owned+@('Cargo.toml','Cargo.lock','integrations/telegram/Cargo.toml','scripts/telegram-consumer.ps1','scripts/verify-telegram-consumer.ps1'))|ForEach-Object {@{path=$_;sha256=(Get-FileHash $_).Hash}})
    if((Invoke-Phase ownedFmt {rustfmt --edition 2024 --check --config skip_children=true @owned}) -ne 0){throw 'Owned fmt failed'}
    if((Invoke-Phase adapterBuild {cargo build --offline --locked -p ainbox-telegram --bin ainbox-telegram}) -ne 0){throw 'Standalone adapter build failed'}
    $env:AINBOX_TELEGRAM_TEST_EXE=Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox-telegram.exe'
    if((Invoke-Phase targeted {cargo test --offline --locked --no-default-features --test telegram_consumer}) -ne 0){throw 'External Consumer HTTP/SQLite checks failed'}
    if((Invoke-Phase standaloneCli {cargo test --offline --locked --no-default-features --test telegram_consumer standalone_cli_help_init_registration_and_status -- --ignored --nocapture}) -ne 0){throw 'Standalone CLI / isolated Windows Credential Manager check failed'}
    $result.isolatedCredentialProbe=$true
    if((Invoke-Phase adapterUnit {cargo test --offline --locked -p ainbox-telegram}) -ne 0){throw 'Adapter unit tests failed'}
    if(-not $TargetedOnly){
        $fmtExit=Invoke-Phase fullFmt {cargo fmt --all -- --check}
        if($fmtExit -ne 0){
            $known=@('src/postgres.rs','src/postgres/completion.rs','src/postgres/delivery.rs','src/postgres/screenshot_completion.rs','src/service/telegram.rs','src/service/telegram/anchored_screenshots.rs','src/service/telegram/screenshots.rs')
            $actual=@(Get-Content (Join-Path $output 'fullFmt.log')|Select-String '^Diff in (.+):\d+:$'|ForEach-Object {
                $full=$_.Matches[0].Groups[1].Value
                if($full.StartsWith('\\?\')){$full=$full.Substring(4)}
                [IO.Path]::GetRelativePath($root,$full).Replace('\','/')
            }|Sort-Object -Unique)
            if($actual.Count -eq 0 -or @($actual|Where-Object {$_ -notin $known}).Count){throw 'Full fmt failure is not the verified legacy baseline'}
            $result.formatBaselineFiles=$actual
        }
        if((Invoke-Phase clippy {cargo clippy --offline --workspace --all-targets --locked --no-default-features -- -D warnings}) -ne 0){throw 'Clippy failed'}
        if((Invoke-Phase workspace {cargo test --offline --workspace --locked --no-default-features}) -ne 0){throw 'Workspace tests failed'}
        if((Invoke-Phase build {cargo build --offline --locked --no-default-features -p ainbox}) -ne 0){throw 'Core build failed'}
    }
    foreach($input in $result.inputHashes){if((Get-FileHash $input.path).Hash -ne $input.sha256){throw 'Verified adapter inputs changed during checks'}}
    $result.inputHashesStable=$true
    $result.status=if(@($result.phases|Where-Object {$_.name -eq 'fullFmt' -and $_.exit -ne 0}).Count){'checks-passed-with-format-baseline'}else{'passed'}
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    try { if($adapterOutputsOwned){
        # Stage only our exact newly generated adapter artifacts, outside the managed cache.
        # The common cleanup allowlist remains unchanged.
        $staged=Join-Path $output 'candidate'
        [void][IO.Directory]::CreateDirectory($staged)
        $preserved=@()
        foreach($leaf in $adapterLeaves){
            $source=Join-Path (Join-Path $root 'artifacts/choices-target/debug') $leaf
            if(Test-Path -LiteralPath $source){
                $hash=(Get-FileHash -LiteralPath $source).Hash
                $destination=Join-Path $staged $leaf
                Copy-Item -LiteralPath $source -Destination $destination
                if((Get-FileHash -LiteralPath $destination).Hash -ne $hash -or (Get-FileHash -LiteralPath $source).Hash -ne $hash){throw 'Adapter artifact changed during preservation; not deleted'}
                $preserved+=@{leaf=$leaf;sha256=$hash}
                [IO.File]::Delete($source)
            }
        }
        $result.stagedCandidate=$staged
        $result.preservedAdapterArtifacts=$preserved
    }} catch {$result.status='failed';$result.preservationError=$_.Exception.Message;Write-Warning ('Adapter preservation failed; unknown cache files will be retained: '+$_.Exception.Message)}
    foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
    Pop-Location
    Invoke-AInboxPostCheckCleanup -Name choices-target
    $result.finished=[datetimeoffset]::UtcNow.ToString('o')
    $result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json')
    Write-Host "Evidence: $output"
}
if($result.status -eq 'failed'){exit 1}
