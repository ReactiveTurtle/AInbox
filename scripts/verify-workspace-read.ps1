param([switch]$FormatOwned, [string]$PlaywrightModule = 'C:/Users/denis.aktuganov/.config/opencode/node_modules/playwright', [ValidateSet('All','Backend','Runtime','Quality')][string]$Stage = 'All')
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through invoke-verify.ps1.' }
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output = Join-Path $root ('artifacts/workspace-read/ITR086-ownerread-b/run-' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved = @{}
foreach ($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_UI_TEST_OUTPUT','AINBOX_UI_TEST_ASSETS','AINBOX_UI_TEST_PLAYWRIGHT','AINBOX_UI_TEST_CANDIDATE_SHA256')) { $saved[$name] = [Environment]::GetEnvironmentVariable($name) }
$owned = @('src/service/workspace.rs','src/sqlite/workspace.rs','src/postgres/workspace.rs','tests/workspace_http.rs','tests/workspace_sqlite.rs')
$result = [ordered]@{ session=$env:BOY_SCOUT_VERIFY_SESSION; started=[DateTimeOffset]::UtcNow.ToString('o'); phases=@(); status='failed' }
function Get-SourceHashes {
    $files = @(& git -C $root ls-files --cached --others --exclude-standard | Sort-Object -Unique | Where-Object { $_ -match '\.(rs|toml|lock|sql|ps1|cjs|mjs|ts|html|scss|json)$' })
    if ($LASTEXITCODE -ne 0) { throw 'Cannot enumerate stable source inputs.' }
    @($files | ForEach-Object { $file = Join-Path $root $_; if (Test-Path -LiteralPath $file -PathType Leaf) { @{path=$_;sha256=(Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash} } })
}
function Get-CandidateHashes {
    @('ainbox.exe','ainbox.pdb' | ForEach-Object {
        $file = Join-Path $root ('artifacts/choices-target/debug/' + $_)
        if (-not (Test-Path -LiteralPath $file)) { throw "Built candidate missing: $file" }
        @{path=$_;sha256=(Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash}
    })
}
function Invoke-Phase([string]$Name, [scriptblock]$Command) {
    & $Command *> (Join-Path $output ($Name + '.log'))
    $code = $LASTEXITCODE
    $result.phases += @{name=$Name; command=$Command.ToString(); cwd=$root; exit=$code}
    Write-Host "$Name exit=$code"
    if ($code -ne 0) { throw "$Name failed; see $output/$Name.log" }
}
Push-Location $root
try {
    $env:CARGO_TARGET_DIR = Join-Path $root 'artifacts/choices-target'
    $env:CARGO_BUILD_BUILD_DIR = $env:CARGO_TARGET_DIR
    $env:AINBOX_TEST_DATABASE_URL = $null
    $env:AINBOX_ALLOW_COMPLETION_MODEL_CALLS = $null
    if ($Stage -eq 'Quality') {
        if ($FormatOwned) { throw 'Quality never formats source.' }
        $sourceBefore = Get-SourceHashes
        $sourceBefore | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $output 'source-before.json')
    }
    if ($FormatOwned) {
        Invoke-Phase formatOwned { rustfmt --edition 2024 --config skip_children=true tests/workspace_sqlite.rs }
    }
    if ($Stage -ne 'Quality') {
        Invoke-Phase ownedFmt { rustfmt --edition 2024 --check --config skip_children=true @owned }
        Invoke-Phase uiFmt { & web/node_modules/.bin/prettier.cmd --check web/src/app/app.ts web/src/app/app.html }
    }
    if ($Stage -in @('All','Backend')) {
        Invoke-Phase workspaceHttp { cargo test --offline --locked --test workspace_http }
        Invoke-Phase workspaceSqlite { cargo test --offline --locked --test workspace_sqlite }
    }
    if ($Stage -ne 'Runtime') {
        & cargo fmt --all -- --check *> (Join-Path $output 'fullFmt.log')
        $result.phases += @{name='fullFmt';command='cargo fmt --all -- --check';cwd=$root;exit=$LASTEXITCODE;note='preexisting failures recorded, no broad formatting'}
        Invoke-Phase clippy { cargo clippy --offline --workspace --all-targets --locked -- -D warnings }
        Invoke-Phase tests { cargo test --offline --workspace --locked }
        Invoke-Phase build { cargo build --offline --locked }
        $result.candidateBeforeCleanup = Get-CandidateHashes
    }
    if ($Stage -in @('All','Runtime')) {
        Invoke-Phase freshUi { node scripts/build-workspace-ui.cjs dist/workspace-read-verify }
        Invoke-Phase syntax { node --check scripts/check-core-ui-runtime.cjs }
        $runtime = Join-Path $output 'runtime'
        [void][IO.Directory]::CreateDirectory($runtime)
        # Same disposable-grant directory protection as verify-core-ui-runtime.ps1.
        $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
        $acl = New-Object Security.AccessControl.DirectorySecurity
        $acl.SetAccessRuleProtection($true, $false)
        $acl.SetOwner($sid)
        $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')))
        Set-Acl -LiteralPath $runtime -AclObject $acl
        $env:AINBOX_UI_TEST_OUTPUT = $runtime
        $env:AINBOX_UI_TEST_ASSETS = Join-Path $root 'web/dist/workspace-read-verify/browser'
        $env:AINBOX_UI_TEST_PLAYWRIGHT = (Resolve-Path $PlaywrightModule).Path
        $env:AINBOX_UI_TEST_CANDIDATE_SHA256 = (Get-FileHash (Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox.exe')).Hash
        Invoke-Phase browser { cargo test --offline --locked --test core_ui_runtime native_consumer_ui_and_copied_core_locked_screen -- --ignored --exact --nocapture }
    }
    $result.status = 'passed'
} catch { $result.error=$_.Exception.Message; Write-Warning $_.Exception.Message }
finally {
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
    Pop-Location
    try { Invoke-AInboxPostCheckCleanup -Name choices-target; $result.cleanup='owning cleanup returned; inspect cleanup log/outcome' }
    catch { $result.cleanup=$_.Exception.Message; $result.status='failed' }
    finally {
        try {
            if ($result.candidateBeforeCleanup) {
                $result.candidateAfterCleanup = Get-CandidateHashes
                $result.candidateRetained = (($result.candidateBeforeCleanup | ForEach-Object { $_.path + ':' + $_.sha256 }) -join ';') -eq (($result.candidateAfterCleanup | ForEach-Object { $_.path + ':' + $_.sha256 }) -join ';')
                if (-not $result.candidateRetained) { throw 'Candidate hash changed during cleanup.' }
            }
            if ($sourceBefore) {
                $sourceAfter = Get-SourceHashes
                $sourceAfter | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $output 'source-after.json')
                $beforeLines = @($sourceBefore | ForEach-Object { $_.path + ':' + $_.sha256 })
                $afterLines = @($sourceAfter | ForEach-Object { $_.path + ':' + $_.sha256 })
                $changes = @(Compare-Object $beforeLines $afterLines)
                $result.sourceStable = $changes.Count -eq 0
                if ($changes.Count) { $changes | ConvertTo-Json | Set-Content (Join-Path $output 'source-changes.json'); throw 'Source inputs changed during verification.' }
            }
        } catch { $result.error=$_.Exception.Message; $result.status='failed' }
        $result.finished=[DateTimeOffset]::UtcNow.ToString('o')
        $result | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $output 'receipt.json')
        Write-Host "Evidence: $output"
    }
}
if ($result.status -eq 'passed') { exit 0 }; exit 1
