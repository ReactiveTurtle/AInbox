param([Parameter(Mandatory=$true)][string]$PlaywrightModule, [switch]$TimeoutProbe, [switch]$PolicyE2E, [string]$UiAssets)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through official invoke-verify.ps1.' }
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output = Join-Path $root ('artifacts/core-ui-runtime/' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
$acl = New-Object Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true, $false)
$acl.SetOwner($sid)
$acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')))
Set-Acl -LiteralPath $output -AclObject $acl
$saved = @{}
foreach ($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_UI_TEST_OUTPUT','AINBOX_UI_TEST_ASSETS','AINBOX_UI_TEST_PLAYWRIGHT','AINBOX_UI_TEST_CANDIDATE_SHA256')) { $saved[$name] = [Environment]::GetEnvironmentVariable($name) }
$results = [ordered]@{ session=$env:BOY_SCOUT_VERIFY_SESSION; wrapperPid=$PID; output=$output; status='failed'; startedAt=[DateTimeOffset]::UtcNow.ToString('o') }
function Invoke-Phase([string]$Name, [scriptblock]$Command) {
    $results[$Name] = @{command=$Command.ToString();cwd=$root;exit=$null}
    & $Command *> (Join-Path $output ($Name + '.log'))
    $code = $LASTEXITCODE
    $results[$Name].exit = $code
    Write-Host "$Name exit=$code"
    return $code
}
Push-Location $root
try {
    $env:CARGO_TARGET_DIR = Join-Path $root 'artifacts/choices-target'
    $env:CARGO_BUILD_BUILD_DIR = $env:CARGO_TARGET_DIR
    $env:AINBOX_UI_TEST_OUTPUT = $output
    $env:AINBOX_UI_TEST_ASSETS = Join-Path $root 'web/dist/consumer-access-verify/browser'
    if ($PolicyE2E) {
        if ($TimeoutProbe -or -not $UiAssets) { throw 'PolicyE2E requires explicit fresh UiAssets, not TimeoutProbe.' }
        $env:AINBOX_UI_TEST_ASSETS = (Resolve-Path -LiteralPath $UiAssets).Path
    }
    $env:AINBOX_UI_TEST_PLAYWRIGHT = (Resolve-Path -LiteralPath $PlaywrightModule).Path
    if (-not (Test-Path (Join-Path $env:AINBOX_UI_TEST_ASSETS 'index.html'))) { throw 'Prepared UI absent; no install or build was attempted.' }
    # Finish formatting only the new test before the immutable pre-run snapshot.
    if (-not $PolicyE2E -and (Invoke-Phase formatNewTest { rustfmt --edition 2024 --config skip_children=true tests/core_ui_runtime.rs }) -ne 0) { throw 'New test formatting failed.' }
    $files = @('tests/core_ui_runtime.rs','scripts/check-core-ui-runtime.cjs','scripts/verify-core-ui-runtime.ps1')
    if ($PolicyE2E) { $files += 'scripts/check-integration-policy-core.cjs' }
    [void][IO.Directory]::CreateDirectory((Join-Path $output 'source'))
    $snapshots = @($files | ForEach-Object {
        $file = $_
        $destination = Join-Path (Join-Path $output 'source') $file
        [void][IO.Directory]::CreateDirectory((Split-Path -Parent $destination))
        Copy-Item -LiteralPath $file -Destination $destination
        @{path=$file;sha256=(Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant();bytes=(Get-Item -LiteralPath $file).Length;before=$(if ($PolicyE2E) { 'artifacts/itr035-native-policy/before-manifest.json (check explicit exists field)' } else { 'absent; artifacts/itr-029-independent/preedit-absence.json' })}
    })
    $snapshots | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $output 'final-tests-manifest.json')
    # Buffer output preserves Git diff bytes; exit 1 is the expected new-file difference.
    & node -e 'const fs=require("node:fs"),cp=require("node:child_process"),path=require("node:path");const [out,policy,...files]=process.argv.slice(1);const chunks=files.filter(f=>policy!=="True"||f!=="scripts/check-core-ui-runtime.cjs").map(f=>{const before=path.join("artifacts/itr035-native-policy/before",f);try{return cp.execFileSync("git",["diff","--no-index","--binary","--",policy==="True"&&fs.existsSync(before)?before:"NUL",f]);}catch(e){if(e.status!==1)throw e;return e.stdout;}});fs.writeFileSync(path.join(out,"new-tests.patch"),Buffer.concat(chunks));' $output $PolicyE2E.ToString() @files
    if ($LASTEXITCODE -ne 0) { throw 'Lossless new-file diff capture failed.' }
    Get-ChildItem -LiteralPath $env:AINBOX_UI_TEST_ASSETS -File | Get-FileHash -Algorithm SHA256 | Select-Object Path,Hash | ConvertTo-Json | Set-Content (Join-Path $output 'prepared-ui-hashes.json')
    $packageFile = Join-Path $env:AINBOX_UI_TEST_PLAYWRIGHT 'package.json'
    $results.playwright = @{module=$env:AINBOX_UI_TEST_PLAYWRIGHT;version=(Get-Content -LiteralPath $packageFile -Raw | ConvertFrom-Json).version;packageSha256=(Get-FileHash -LiteralPath $packageFile -Algorithm SHA256).Hash}
    $results.uiProvenance = 'Existing web/dist/consumer-access-verify/browser artifact, hashed read-only; no fresh UI build or install; source revision of prepared build not independently established.'
    if ($PolicyE2E) { $results.uiProvenance = 'Fresh independent verify-integration-policy-ui.ps1 build under same wrapper before native test; artifacts/itr035-native-policy/run-receipt.json and prepared-ui-hashes.json' }
    $results.sourceHead = (& git rev-parse HEAD)
    if ($results.sourceHead -ne '67d7c642f8d63b8803bdca3927a5f92ba444e2c2') { throw 'HEAD changed.' }
    $compiler = & rustc -vV
    if ($LASTEXITCODE -ne 0) { throw 'Cannot identify Rust host.' }
    $hostTarget = ($compiler | Where-Object { $_ -match '^host: ' }) -replace '^host: ', ''
    if ($hostTarget -notmatch '-pc-windows-msvc$' -or ($env:CARGO_BUILD_TARGET -and $env:CARGO_BUILD_TARGET -ne $hostTarget)) { throw 'Expected native Windows MSVC graph.' }
    $text = & cargo metadata --offline --locked --no-default-features --filter-platform $hostTarget --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'Graph preflight failed; no compile.' }
    $metadata = $text | ConvertFrom-Json
    $ids = @($metadata.resolve.nodes | ForEach-Object { $_.id })
    $packages = @($metadata.packages | Where-Object { $_.id -in $ids })
    $packages | Select-Object name,version,id | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $output 'packages.json')
    $banned = @($packages | Where-Object { $_.name -in @('parking_lot','parking_lot_core','futures-intrusive','sqlx') -or $_.name.StartsWith('sqlx-') })
    if ($banned.Count) { throw 'Forbidden native graph; no compile.' }
    $results.graphPackages = $packages.Count
    if ((Invoke-Phase syntax { node --check scripts/check-core-ui-runtime.cjs }) -ne 0) { throw 'Node syntax failed.' }
    if ($PolicyE2E -and (Invoke-Phase policySyntax { node --check scripts/check-integration-policy-core.cjs }) -ne 0) { throw 'Policy Node syntax failed.' }
    # Check every changed Rust input plus the new test; never reformat legacy files.
    $manifest = Get-Content artifacts/itr-029-independent/baseline-manifest.json -Raw | ConvertFrom-Json
    $owned = @($manifest | Where-Object { $_.changed -and $_.path.EndsWith('.rs') } | ForEach-Object { $_.path }) + @('tests/core_ui_runtime.rs')
    $results.ownedFiles = $owned
    if ((Invoke-Phase ownedFmt { rustfmt --edition 2024 --check --config skip_children=true @owned }) -ne 0) { throw 'Owned format failed.' }
    if ($PolicyE2E) {
        if ((Invoke-Phase policyClippy { cargo clippy --offline --locked --no-default-features --test core_ui_runtime -- -D warnings }) -ne 0) { throw 'Policy harness clippy failed.' }
        if ((Invoke-Phase policyBrowser { cargo test --offline --locked --no-default-features --test core_ui_runtime native_integration_policy_completion_pipeline -- --ignored --exact --nocapture }) -ne 0) { throw 'Native policy pipeline failed; no automatic retry.' }
        $results.status = 'passed'
    } elseif ($TimeoutProbe) {
        if ((Invoke-Phase rustCheck { cargo check --offline --locked --no-default-features --test core_ui_runtime }) -ne 0) { throw 'Timeout probe Rust check failed.' }
        if ((Invoke-Phase timeoutProbe { cargo test --offline --locked --no-default-features --test core_ui_runtime owned_chrome_timeout_cleanup -- --ignored --exact --nocapture }) -ne 0) { throw 'Owned blank Chrome timeout probe failed; no automatic retry.' }
        $results.status = 'passed'
    } else {
    $format = Invoke-Phase fullFmt { cargo fmt --all -- --check }
    if ((Invoke-Phase clippy { cargo clippy --offline --workspace --all-targets --locked --no-default-features -- -D warnings }) -ne 0) { throw 'Clippy failed.' }
    if ((Invoke-Phase tests { cargo test --offline --workspace --locked --no-default-features }) -ne 0) { throw 'Native tests failed.' }
    if ((Invoke-Phase build { cargo build --offline --locked --no-default-features }) -ne 0) { throw 'Core build failed.' }
    $env:AINBOX_UI_TEST_CANDIDATE_SHA256 = (Get-FileHash -LiteralPath (Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox.exe') -Algorithm SHA256).Hash.ToLowerInvariant()
    $results.candidateSha256 = $env:AINBOX_UI_TEST_CANDIDATE_SHA256
    if ((Invoke-Phase browser { cargo test --offline --locked --no-default-features --test core_ui_runtime native_consumer_ui_and_copied_core_locked_screen -- --ignored --exact --nocapture }) -ne 0) { throw 'Native browser scenario failed; no automatic retry.' }
    $results.status = if ($format -eq 0) { 'passed' } else { 'runtime-passed-existing-fullfmt-failure' }
    }
} catch {
    $results.error = $_.Exception.Message
    Write-Warning $_.Exception.Message
} finally {
    Remove-Item -LiteralPath (Join-Path $output 'open.html') -Force -ErrorAction SilentlyContinue
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
    Pop-Location
    try { Invoke-AInboxPostCheckCleanup -Name choices-target; $results.cleanup='owning finally hook returned; see wrapper log for actual completed/deferred outcome' } catch { $results.cleanup=$_.Exception.Message; $results.status='failed' }
    if ($snapshots) {
        $post = @($snapshots | ForEach-Object { @{path=$_.path;sha256=(Get-FileHash -LiteralPath (Join-Path $root $_.path) -Algorithm SHA256).Hash.ToLowerInvariant();expected=$_.sha256} })
        $post | ConvertTo-Json | Set-Content (Join-Path $output 'stable-post-tests.json')
        if (@($post | Where-Object { $_.sha256 -ne $_.expected }).Count) { $results.status='failed'; $results.error='Test source changed during execution.' }
    }
    $results.finishedAt = [DateTimeOffset]::UtcNow.ToString('o')
    $results | ConvertTo-Json -Depth 8 | Set-Content (Join-Path $output 'receipt.json')
    Write-Host "Independent receipt: $output/receipt.json"
}
if ($results.status -eq 'passed') { exit 0 } else { exit 1 }
