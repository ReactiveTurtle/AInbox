param([Parameter(Mandatory=$true)][string]$PlaywrightModule)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through invoke-verify.ps1.' }
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output = Join-Path $root ('artifacts/sqlite-workspace/' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
$acl = New-Object Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true, $false)
$acl.SetOwner($sid)
$acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')))
Set-Acl -LiteralPath $output -AclObject $acl
$saved = @{}
foreach ($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_UI_TEST_OUTPUT','AINBOX_UI_TEST_ASSETS','AINBOX_UI_TEST_PLAYWRIGHT','AINBOX_UI_TEST_CANDIDATE_SHA256')) { $saved[$name] = [Environment]::GetEnvironmentVariable($name) }
$result = [ordered]@{ session=$env:BOY_SCOUT_VERIFY_SESSION; output=$output; started=[DateTimeOffset]::UtcNow.ToString('o'); phases=@(); status='failed' }
function Invoke-Phase([string]$Name, [scriptblock]$Command) {
    & $Command *> (Join-Path $output ($Name + '.log'))
    $code = $LASTEXITCODE
    $result.phases += @{name=$Name; command=$Command.ToString(); exit=$code}
    Write-Host "$Name exit=$code"
    return $code
}
Push-Location $root
try {
    $env:CARGO_TARGET_DIR = Join-Path $root 'artifacts/choices-target'
    $env:CARGO_BUILD_BUILD_DIR = $env:CARGO_TARGET_DIR
    $env:AINBOX_UI_TEST_OUTPUT = $output
    $env:AINBOX_UI_TEST_ASSETS = Join-Path $root 'web/dist/sqlite-workspace-verify/browser'
    $env:AINBOX_UI_TEST_PLAYWRIGHT = (Resolve-Path -LiteralPath $PlaywrightModule).Path
    if ((Invoke-Phase ownedFmt { rustfmt --edition 2024 --check --config skip_children=true src/sqlite.rs src/sqlite/workspace.rs src/service/core.rs src/service/admin.rs tests/workspace_sqlite.rs tests/core_ui_runtime.rs tests/core_runtime.rs }) -ne 0) { throw 'Owned formatting failed.' }
    [void](Invoke-Phase fullFmt { cargo fmt --all -- --check })
    if ((Invoke-Phase uiFmt { npm.cmd --prefix web run format:check }) -ne 0) { throw 'UI formatting failed.' }
    if ((Invoke-Phase clippy { cargo clippy --offline --workspace --all-targets --locked --no-default-features -- -D warnings }) -ne 0) { throw 'Clippy failed.' }
    if ((Invoke-Phase tests { cargo test --offline --workspace --locked --no-default-features }) -ne 0) { throw 'Tests failed.' }
    if ((Invoke-Phase build { cargo build --offline --locked --no-default-features }) -ne 0) { throw 'Core build failed.' }
    if ((Invoke-Phase uiBuild { npm.cmd --prefix web run build -- --output-path dist/sqlite-workspace-verify }) -ne 0) { throw 'UI build failed.' }
    $env:AINBOX_UI_TEST_CANDIDATE_SHA256 = (Get-FileHash -LiteralPath (Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox.exe') -Algorithm SHA256).Hash
    $result.candidateSha256 = $env:AINBOX_UI_TEST_CANDIDATE_SHA256
    if ((Invoke-Phase browser { cargo test --offline --locked --no-default-features --test core_ui_runtime native_consumer_ui_and_copied_core_locked_screen -- --ignored --exact --nocapture }) -ne 0) { throw 'Native Chrome scenario failed.' }
    $result.status = 'passed'
} catch { $result.error=$_.Exception.Message; Write-Warning $_.Exception.Message }
finally {
    Remove-Item -LiteralPath (Join-Path $output 'open.html') -Force -ErrorAction SilentlyContinue
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
    Pop-Location
    Invoke-AInboxPostCheckCleanup -Name choices-target
    $result.finished=[DateTimeOffset]::UtcNow.ToString('o')
    $result | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $output 'receipt.json')
    Write-Host "Evidence: $output"
}
if ($result.status -eq 'passed') { exit 0 }; exit 1
