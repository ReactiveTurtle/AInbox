param([switch]$FormatOwned,[switch]$AllowLockUpdate,[switch]$Cli,[switch]$Browser,[string]$PlaywrightModule,[switch]$Background)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/telegram-control-verify/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_TEST_EXE','AINBOX_CORE_TEST_EXE','AINBOX_TELEGRAM_BROWSER_TEST_EXE')){
    $saved[$name]=@{present=Test-Path "Env:$name";value=[Environment]::GetEnvironmentVariable($name)}
}
$owned=@('integrations/telegram/src/lib.rs','integrations/telegram/src/setup.rs','integrations/telegram/src/control.rs','integrations/telegram/src/control/management.rs','integrations/telegram/src/manager.rs','integrations/telegram/src/journal.rs','integrations/telegram/src/journal/test_delivery.rs','tests/telegram_control_status.rs','tests/telegram_consumer.rs','tests/support/telegram_management.rs','tests/support/telegram_control_management.rs','tests/support/telegram_test_delivery.rs','tests/support/telegram_continuous.rs')
$owned+=@('src/service.rs','src/service/core.rs','src/service/telegram_control.rs','src/service/telegram_control/wire.rs','src/service/telegram_control/tests.rs','tests/support/telegram_control_bridge.rs')
$owned+=@('src/main.rs','src/service/cli.rs','src/service/telegram_control/link.rs','src/service/telegram_control/link/tests.rs','integrations/telegram/src/main.rs','integrations/telegram/src/setup/control_link.rs','tests/support/telegram_control_provisioning.rs')
$owned+=@('tests/support/telegram_browser.rs')
$owned+=@('tests/support/telegram_background.rs')
$ownedUi=@('web/src/app/app.ts','web/src/app/app.html','web/src/app/telegram-channel.ts','web/src/app/telegram-channel.html','web/src/app/telegram-channel.scss')
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;phases=@();realTelegramCalls=0;nativeCalls=0;modelCalls=0;installed=$false;workingCredentialStoreWrites=0;isolatedCredentialProbe=$false}
$adapterLeaves=@('ainbox-telegram.exe','ainbox_telegram.pdb','ainbox-telegram.d','ainbox-telegram.pdb','libainbox_telegram.rlib','libainbox_telegram.d')
$adapterOutputsOwned=$false
function Invoke-Phase([string]$Name,[scriptblock]$Command){
    & $Command *> (Join-Path $output ($Name+'.log'))
    $code=$LASTEXITCODE
    $result.phases+=@{name=$Name;exit=$code}
    @{state='in-progress';result=$result}|ConvertTo-Json -Depth 8|Set-Content (Join-Path $output 'progress.json')
    Write-Host "$Name exit=$code"
    return $code
}
Push-Location $root
try {
    $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target'
    $env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
    foreach($name in @('AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_TEST_EXE','AINBOX_CORE_TEST_EXE','AINBOX_TELEGRAM_BROWSER_TEST_EXE')){Remove-Item "Env:$name" -ErrorAction SilentlyContinue}
    foreach($leaf in $adapterLeaves){if(Test-Path -LiteralPath (Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf))){throw "Pre-existing adapter build artifact requires inspection before overwrite: $leaf"}}
    $adapterOutputsOwned=$true
    if($FormatOwned){
        if((Invoke-Phase formatOwned {rustfmt --edition 2024 --config skip_children=true @owned}) -ne 0){throw 'Owned formatting failed'}
    }
    if($Browser){
        if(-not $PlaywrightModule){throw 'Browser verification requires installed PlaywrightModule'}
        $module=(Resolve-Path -LiteralPath $PlaywrightModule).Path
        if($FormatOwned){if((Invoke-Phase uiFormatOwned {& ./web/node_modules/.bin/prettier.cmd --write @ownedUi}) -ne 0){throw 'Owned UI formatting failed'}}
    }
    if($Background){
        foreach($file in @('scripts/prepare-telegram-control.ps1','scripts/start-telegram-adapter.ps1')){
            $tokens=$null;$errors=$null
            [void][Management.Automation.Language.Parser]::ParseFile((Join-Path $root $file),[ref]$tokens,[ref]$errors)
            if($errors.Count){throw "PowerShell parse failed: $file"}
        }
    }
    if($AllowLockUpdate){
        $before=[IO.File]::ReadAllText((Join-Path $root 'Cargo.lock'))
        [IO.File]::WriteAllText((Join-Path $output 'before-Cargo.lock'),$before)
        if((Invoke-Phase lockAdmission {cargo check --offline -p ainbox-telegram}) -ne 0){throw 'Adapter lock admission failed'}
        $after=[IO.File]::ReadAllText((Join-Path $root 'Cargo.lock'))
        $adapter='(?ms)^\[\[package\]\]\r?\nname = "ainbox-telegram"\r?\n.*?(?=^\[\[package\]\]|\z)'
        if([regex]::Matches($before,$adapter).Count -ne 1 -or [regex]::Matches($after,$adapter).Count -ne 1){throw 'Expected exactly one adapter package record'}
        if(([regex]::Replace($before,$adapter,'') -replace "`r",'') -cne ([regex]::Replace($after,$adapter,'') -replace "`r",'')){throw 'Non-adapter lock records changed; inspect, do not continue'}
        $oldRecord=[regex]::Match($before,$adapter).Value -replace "`r",''
        $newRecord=[regex]::Match($after,$adapter).Value -replace "`r",''
        if($newRecord -cne $oldRecord.Replace("dependencies = [`n", "dependencies = [`n `"axum`",`n")){throw 'Adapter lock update exceeds the approved Axum dependency'}
        $result.lockUpdateOnlyAddsAdapterAxum=$true
        $result.registryDependenciesUnchanged=$true
    }
    $inputs=@($owned+@('Cargo.toml','Cargo.lock','integrations/telegram/Cargo.toml','integrations/telegram/src/http.rs','integrations/telegram/src/journal.rs','integrations/telegram/src/secrets.rs','integrations/telegram/src/runner.rs','integrations/telegram/src/main.rs','tests/telegram_consumer.rs','tests/support/telegram_continuous.rs','scripts/verify-telegram-control.ps1','scripts/ainbox-build-cache.ps1'))
    if($Browser){$inputs+=@($ownedUi+@('scripts/check-telegram-channel.cjs','scripts/build-workspace-ui.cjs','web/package.json','web/package-lock.json'))}
    if($Background){$inputs+=@('scripts/prepare-telegram-control.ps1','scripts/start-telegram-adapter.ps1')}
    $inputs+=@(Get-ChildItem src,integrations/telegram/src,migrations/sqlite -Recurse -File|ForEach-Object {[IO.Path]::GetRelativePath($root,$_.FullName).Replace('\','/')})
    $inputs=@($inputs|Sort-Object -Unique)
    $result.inputHashes=@($inputs|ForEach-Object {@{path=$_;sha256=(Get-FileHash -LiteralPath $_).Hash}})
    $result.inputHashes|ConvertTo-Json|Set-Content (Join-Path $output 'input-manifest.json')
    if((Invoke-Phase ownedFmt {rustfmt --edition 2024 --check --config skip_children=true @owned}) -ne 0){throw 'Owned fmt failed'}
    if($Browser){
        if((Invoke-Phase uiFormatCheck {npm.cmd --prefix web run format:check}) -ne 0){throw 'UI format check failed'}
        if((Invoke-Phase browserSyntax {node --check scripts/check-telegram-channel.cjs}) -ne 0){throw 'Browser scenario syntax failed'}
        if((Invoke-Phase angular {node scripts/build-workspace-ui.cjs dist/telegram-verify}) -ne 0){throw 'Fresh Angular build failed'}
        $assets=Join-Path $root 'web/dist/telegram-verify/browser'
    }
    if((Invoke-Phase controlHttp {cargo test --offline --locked --no-default-features --test telegram_control_status}) -ne 0){throw 'Control HTTP/SQLite tests failed'}
    if((Invoke-Phase consumerRegression {cargo test --offline --locked --no-default-features --test telegram_consumer}) -ne 0){throw 'Consumer regression tests failed'}
    $fmtExit=Invoke-Phase fullFmt {cargo fmt --all -- --check}
    if($fmtExit -ne 0){
        $known=@('src/postgres.rs','src/postgres/completion.rs','src/postgres/delivery.rs','src/postgres/screenshot_completion.rs','src/service/telegram.rs','src/service/telegram/anchored_screenshots.rs','src/service/telegram/screenshots.rs')
        $actual=@(Get-Content (Join-Path $output 'fullFmt.log')|Select-String '^Diff in (.+):\d+:$'|ForEach-Object {
            $full=$_.Matches[0].Groups[1].Value
            if($full.StartsWith('\\?\')){$full=$full.Substring(4)}
            [IO.Path]::GetRelativePath($root,$full).Replace('\','/')
        }|Sort-Object -Unique)
        if($actual.Count -eq 0 -or @($actual|Where-Object {$_ -notin $known}).Count){throw 'Full fmt failure is outside the verified legacy baseline'}
        $result.formatBaselineFiles=$actual
    }
    if((Invoke-Phase clippy {cargo clippy --offline --workspace --all-targets --locked --no-default-features -- -D warnings}) -ne 0){throw 'Clippy failed'}
    if((Invoke-Phase workspace {cargo test --offline --workspace --locked --no-default-features}) -ne 0){throw 'Workspace tests failed'}
    if((Invoke-Phase build {cargo build --offline --workspace --locked --no-default-features}) -ne 0){throw 'Workspace build failed'}
    if($Cli){
        $env:AINBOX_CORE_TEST_EXE=Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox.exe'
        $env:AINBOX_TELEGRAM_TEST_EXE=Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox-telegram.exe'
        $result.isolatedCredentialProbe=$true
        if((Invoke-Phase managedCli {cargo test --offline --locked --no-default-features --test telegram_consumer standalone_control_cli_links_os_credentials_and_serves_through_copied_core -- --ignored --nocapture}) -ne 0){throw 'Own copied-core / control CLI / isolated credential probe failed'}
    }
    if($Background){
        $env:AINBOX_CORE_TEST_EXE=Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox.exe'
        $env:AINBOX_TELEGRAM_TEST_EXE=Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox-telegram.exe'
        $result.isolatedCredentialProbe=$true
        $result.realStartupChanged=$false
        if((Invoke-Phase background {cargo test --offline --locked --no-default-features --test telegram_consumer background_preparation_previews_links_and_launches_only_owned_fixture -- --ignored --nocapture}) -ne 0){throw 'Isolated background preparation / hidden launcher / fixture shortcut failed'}
    }
    if($Browser){
        if((Invoke-Phase nativeFixtureArtifact {cargo test --offline --locked --no-default-features --test telegram_consumer --no-run --message-format=json}) -ne 0){throw 'Native browser fixture artifact failed'}
        $artifacts=@(Get-Content (Join-Path $output 'nativeFixtureArtifact.log')|ForEach-Object {try {$item=$_|ConvertFrom-Json;if($item.reason -eq 'compiler-artifact' -and $item.target.name -eq 'telegram_consumer' -and $item.executable){$item.executable}}catch{}})
        if($artifacts.Count -ne 1){throw 'Expected exactly one native browser fixture executable'}
        $env:AINBOX_TELEGRAM_BROWSER_TEST_EXE=$artifacts[0]
        if((Invoke-Phase browser {node scripts/check-telegram-channel.cjs $module $assets (Join-Path $output 'browser')}) -ne 0){throw 'Visible Chrome native Telegram flow failed'}
        $result.uiAssets=$assets
        $result.uiAssetHashes=@(Get-ChildItem -LiteralPath $assets -File -Recurse|ForEach-Object {@{path=[IO.Path]::GetRelativePath($assets,$_.FullName);sha256=(Get-FileHash -LiteralPath $_.FullName).Hash}})
    }
    foreach($input in $result.inputHashes){if((Get-FileHash -LiteralPath $input.path).Hash -ne $input.sha256){throw 'Verified control inputs changed during checks'}}
    $result.inputHashesStable=$true
    $result.status=if($fmtExit -ne 0){'checks-passed-with-format-baseline'}else{'passed'}
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    try{
        if(@($result.phases|Where-Object {$_.name -eq 'build' -and $_.exit -eq 0}).Count -eq 1){
            $coreStage=Join-Path $output 'core-candidate';[void][IO.Directory]::CreateDirectory($coreStage)
            $coreFiles=@()
            foreach($leaf in @('ainbox.exe','ainbox.pdb')){
                $source=Join-Path (Join-Path $root 'artifacts/choices-target/debug') $leaf
                if(Test-Path -LiteralPath $source){$hash=(Get-FileHash -LiteralPath $source).Hash;$destination=Join-Path $coreStage $leaf;Copy-Item -LiteralPath $source -Destination $destination;if((Get-FileHash -LiteralPath $destination).Hash -ne $hash){throw 'Core candidate preservation differs'};$coreFiles+=@{leaf=$leaf;sha256=$hash}}
            }
            $result.stagedCoreCandidate=$coreStage;$result.preservedCoreArtifacts=$coreFiles
        }
    }catch{$result.status='failed';$result.corePreservationError=$_.Exception.Message;Write-Warning $_.Exception.Message}
    try { if($adapterOutputsOwned){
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
    }}catch{$result.status='failed';$result.preservationError=$_.Exception.Message;Write-Warning $_.Exception.Message}
    try { Invoke-AInboxPostCheckCleanup -Name choices-target }
    finally {
        foreach($name in $saved.Keys){
            if($saved[$name].present){[Environment]::SetEnvironmentVariable($name,$saved[$name].value)}
            else{Remove-Item "Env:$name" -ErrorAction SilentlyContinue}
        }
        Pop-Location
        $result.finished=[datetimeoffset]::UtcNow.ToString('o')
        $result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json')
        Write-Host "Evidence: $output"
    }
}
if($result.status -eq 'failed'){exit 1}
