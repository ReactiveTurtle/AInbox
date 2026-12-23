param([Parameter(Mandatory=$true)][string]$PlaywrightModule)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/integration-registry/'+[Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
$acl=New-Object Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true,$false)
$acl.SetOwner($sid)
$acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
Set-Acl -LiteralPath $output -AclObject $acl
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_UI_TEST_OUTPUT','AINBOX_UI_TEST_ASSETS','AINBOX_UI_TEST_PLAYWRIGHT','AINBOX_UI_TEST_CANDIDATE_SHA256')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$owned=@('src/service/integration_admin.rs','src/sqlite/integrations.rs','tests/consumer_admin_sqlite.rs','tests/core_ui_runtime.rs')
$web=@('web/src/app/app.ts','web/src/app/app.html','web/src/app/consumer-access.ts','web/src/app/consumer-access.html')
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;started=[datetimeoffset]::UtcNow.ToString('o');phases=@();modelCalls=0;postgresOptIn=$false;installed=$false}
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
    $env:AINBOX_UI_TEST_OUTPUT=$output
    $env:AINBOX_UI_TEST_ASSETS=Join-Path $root 'web/dist/integration-registry-verify/browser'
    $env:AINBOX_UI_TEST_PLAYWRIGHT=(Resolve-Path -LiteralPath $PlaywrightModule).Path
    $tree=@(& cargo tree --offline --locked --no-default-features --prefix none --format '{p}')
    if($LASTEXITCODE -ne 0){throw 'Default graph failed'}
    if(@($tree|Where-Object {$_ -match '^(sqlx(-\S+)?|parking_lot(_core)?|futures-intrusive)\s'}).Count){throw 'Legacy dependency in default graph'}
    $tree|Set-Content (Join-Path $output 'tree.txt')
    & rustfmt --edition 2024 --config skip_children=true @owned
    if($LASTEXITCODE -ne 0){throw 'Owned Rust format failed'}
    if((Invoke-Phase ownedFmt {rustfmt --edition 2024 --check --config skip_children=true @owned}) -ne 0){throw 'Owned fmt failed'}
    & ./web/node_modules/.bin/prettier.cmd --write @web
    if($LASTEXITCODE -ne 0){throw 'Owned UI format failed'}
    if((Invoke-Phase webFmt {npm.cmd --prefix web run format:check}) -ne 0){throw 'UI fmt failed'}
    if((Invoke-Phase webBuild {npm.cmd --prefix web run build -- --output-path dist/integration-registry-verify}) -ne 0){throw 'Staged UI build failed'}
    foreach($script in @('scripts/check-core-ui-runtime.cjs','scripts/check-consumer-access.cjs','scripts/check-integration-policy-ui.cjs','scripts/check-favicon.cjs')){
        & node --check $script
        if($LASTEXITCODE -ne 0){throw "Node syntax failed: $script"}
    }
    [void](Invoke-Phase fullFmt {cargo fmt --all -- --check})
    if((Invoke-Phase clippy {cargo clippy --offline --workspace --all-targets --locked --no-default-features -- -D warnings}) -ne 0){throw 'Default Clippy failed'}
    if((Invoke-Phase tests {cargo test --offline --workspace --locked --no-default-features}) -ne 0){throw 'Default workspace tests failed'}
    if((Invoke-Phase build {cargo build --offline --locked --no-default-features}) -ne 0){throw 'Default build failed'}
    $candidate=Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox.exe'
    $env:AINBOX_UI_TEST_CANDIDATE_SHA256=(Get-FileHash $candidate).Hash.ToLowerInvariant()
    $result.candidate=$candidate
    $result.sha256=$env:AINBOX_UI_TEST_CANDIDATE_SHA256
    if((Invoke-Phase nativeBrowser {cargo test --offline --locked --no-default-features --test core_ui_runtime native_consumer_ui_and_copied_core_locked_screen -- --ignored --exact --nocapture}) -ne 0){throw 'Native registry UI scenario failed; no automatic retry'}
    if((Invoke-Phase consumerRegression {node scripts/check-consumer-access.cjs $env:AINBOX_UI_TEST_PLAYWRIGHT ('--assets='+$env:AINBOX_UI_TEST_ASSETS)}) -ne 0){throw 'Consumer UI regression failed'}
    if((Invoke-Phase policyRegression {node scripts/check-integration-policy-ui.cjs $env:AINBOX_UI_TEST_PLAYWRIGHT $env:AINBOX_UI_TEST_ASSETS}) -ne 0){throw 'Policy UI regression failed'}
    $result.status=if(@($result.phases|Where-Object {$_.name -eq 'fullFmt' -and $_.exit -ne 0}).Count){'checks-passed-with-format-baseline'}else{'passed'}
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
    Remove-Item -LiteralPath (Join-Path $output 'open.html') -Force -ErrorAction SilentlyContinue
    Pop-Location
    Invoke-AInboxPostCheckCleanup -Name choices-target
    $result.finished=[datetimeoffset]::UtcNow.ToString('o')
    $result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $output 'receipt.json')
    Write-Host "Evidence: $output"
}
if($result.status -eq 'failed'){exit 1}
