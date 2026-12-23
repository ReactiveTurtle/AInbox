param([switch]$WithoutFileHash)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Use the shared invoke-verify.ps1 build/test lock.' }
$windowsPowerShell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
if (-not $WithoutFileHash) {
    & $windowsPowerShell -NoProfile -ExecutionPolicy Bypass -File $PSCommandPath -WithoutFileHash
    exit $LASTEXITCODE
}
if ($PSVersionTable.PSVersion.Major -ne 5 -or $PSVersionTable.PSVersion.Minor -ne 1 -or $PSVersionTable.PSEdition -ne 'Desktop') {
    throw 'Hash regression requires Windows PowerShell 5.1 Desktop.'
}
function global:Get-FileHash { throw 'Get-FileHash deliberately unavailable in cache fixture.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$root = Join-Path $env:LOCALAPPDATA ('Temp\opencode\ainbox-cache-fixture-' + [Guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory((Join-Path $root 'src')) | Out-Null
[IO.Directory]::CreateDirectory((Join-Path $root 'scripts')) | Out-Null
$encoding = [Text.UTF8Encoding]::new($false)
[IO.File]::WriteAllText((Join-Path $root 'Cargo.toml'), "[package]`nname = `"ainbox`"`nversion = `"0.0.0`"`nedition = `"2024`"`n", $encoding)
$main = @'
fn main() {
    if std::env::args().any(|arg| arg == "--hold") {
        std::thread::sleep(std::time::Duration::from_secs(120));
    }
    println!("ready fixture");
}
'@ + "`n"
[IO.File]::WriteAllText((Join-Path $root 'src\main.rs'), $main, $encoding)
[IO.File]::WriteAllText((Join-Path $root 'src\lib.rs'), "pub mod service {`n    pub mod native_permissions {} `n}`n", $encoding)
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1') -Destination (Join-Path $root 'scripts\ainbox-build-cache.ps1')
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'verify-external-permissions.ps1') -Destination (Join-Path $root 'scripts\verify-external-permissions.ps1')
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'verify-choices.ps1') -Destination (Join-Path $root 'scripts\verify-choices.ps1')
[IO.File]::WriteAllText((Join-Path $root 'scripts\build-cache-policy.json'), '{"enabled":true,"activatedAt":null}', $encoding)
$oldBuild = $env:CARGO_BUILD_BUILD_DIR
$oldTarget = $env:CARGO_TARGET_DIR
function Assert-CacheTest { param([bool]$Condition,[string]$Message) if (-not $Condition) { throw $Message } }
function Expect-CacheRefusal {
    param([scriptblock]$Action,[string]$Message)
    $refused = $false
    try { & $Action } catch { $refused = $true }
    Assert-CacheTest $refused $Message
}
function Invoke-CacheFixtureScript {
    param([string]$Path)
    $escaped = $Path.Replace("'", "''")
    & $windowsPowerShell -NoProfile -ExecutionPolicy Bypass -Command "function global:Get-FileHash { throw 'Get-FileHash deliberately unavailable in owning fixture.' }; & '$escaped'"
    $global:LASTEXITCODE = $LASTEXITCODE
}
try {
    Expect-CacheRefusal { Get-FileHash } 'Get-FileHash shadow was not active.'
    $vector = Join-Path $root 'hash-vector[1].txt'
    [IO.File]::WriteAllBytes($vector, [byte[]]@())
    Assert-CacheTest ((Get-AInboxCacheFileHash -LiteralPath $vector) -ceq 'E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855') 'Empty SHA256 known vector failed.'
    [IO.File]::WriteAllBytes($vector, [Text.Encoding]::ASCII.GetBytes('abc'))
    Assert-CacheTest ((Get-AInboxCacheFileHash -LiteralPath $vector) -ceq 'BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD') 'abc SHA256 known vector failed.'
    $vectorLock = [IO.File]::Open($vector, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
    try { Expect-CacheRefusal { Get-AInboxCacheFileHash -LiteralPath $vector } 'Hash ignored an exclusive file lock.' }
    finally { $vectorLock.Dispose() }
    [IO.File]::Delete($vector)
    Expect-CacheRefusal { Get-AInboxCacheFileHash -LiteralPath $vector } 'Hash accepted a missing file.'
    Write-Host "PASS: Windows PowerShell $($PSVersionTable.PSVersion), Get-FileHash shadow, literal path, independent empty/abc SHA256 vectors and hash failures."
    & rustfmt --edition 2024 (Join-Path $root 'src\main.rs') (Join-Path $root 'src\lib.rs')
    if ($LASTEXITCODE) { throw 'Fixture formatting failed.' }
    $formattedMain = [IO.File]::ReadAllText((Join-Path $root 'src\main.rs'))
    $target = Join-Path $root 'artifacts\choices-target'
    $env:CARGO_BUILD_BUILD_DIR = $target
    $env:CARGO_TARGET_DIR = $target
    & cargo build --offline --manifest-path (Join-Path $root 'Cargo.toml') --target-dir $target
    if ($LASTEXITCODE) { throw 'Disposable Cargo fixture build failed.' }
    $ready = Join-Path $target 'debug\ainbox.exe'
    $hash = Get-AInboxCacheFileHash -LiteralPath $ready
    $receipt = Join-Path $target 'verification\result.json'
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($receipt)) | Out-Null
    [IO.File]::WriteAllText($receipt, 'durable verification result')
    $mainTarget = Join-Path $root 'target'
    [IO.Directory]::CreateDirectory($mainTarget) | Out-Null
    [IO.File]::WriteAllText((Join-Path $mainTarget 'service.db'), 'runtime sentinel')

    $savedSession = $env:BOY_SCOUT_VERIFY_SESSION
    try {
        $env:BOY_SCOUT_VERIFY_SESSION = $null
        Expect-CacheRefusal { Clear-AInboxBuildCache -ProjectRoot $root -Name choices-target } 'Cleanup without shared admission was accepted.'
    } finally { $env:BOY_SCOUT_VERIFY_SESSION = $savedSession }
    Expect-CacheRefusal { Clear-AInboxBuildCache -ProjectRoot $root -Name target } 'Runtime target was accepted.'
    $unknown = Join-Path $target 'debug\personal-notes.txt'
    [IO.File]::WriteAllText($unknown, 'do not delete unknown content')
    Expect-CacheRefusal { Clear-AInboxBuildCache -ProjectRoot $root -Name choices-target } 'Unknown entry was not protected.'
    [IO.File]::Delete($unknown)
    $database = Join-Path $target 'debug\deps\unexpected.db'
    [IO.File]::WriteAllText($database, 'database sentinel')
    Expect-CacheRefusal { Clear-AInboxBuildCache -ProjectRoot $root -Name choices-target } 'Database inside cache was not protected.'
    Assert-CacheTest ([IO.File]::ReadAllText($database) -eq 'database sentinel') 'Unexpected database changed.'
    [IO.File]::Delete($database)
    $outside = Join-Path $root 'outside'
    [IO.Directory]::CreateDirectory($outside) | Out-Null
    [IO.File]::WriteAllText((Join-Path $outside 'state.db'), 'outside sentinel')
    $link = Join-Path $target 'debug\deps\external-link'
    New-Item -ItemType Junction -Path $link -Target $outside | Out-Null
    try { Expect-CacheRefusal { Clear-AInboxBuildCache -ProjectRoot $root -Name choices-target } 'Junction was followed.' }
    finally { [IO.Directory]::Delete($link) }
    Assert-CacheTest ([IO.File]::ReadAllText((Join-Path $outside 'state.db')) -eq 'outside sentinel') 'Outside data changed.'
    $lock = [IO.File]::Open((Join-Path $target 'debug\.cargo-lock'), [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::ReadWrite)
    try { Expect-CacheRefusal { Clear-AInboxBuildCache -ProjectRoot $root -Name choices-target } 'Active Cargo handle was not protected.' }
    finally { $lock.Dispose() }
    $running = Start-Process -FilePath $ready -ArgumentList '--hold' -PassThru -WindowStyle Hidden
    try { Expect-CacheRefusal { Clear-AInboxBuildCache -ProjectRoot $root -Name choices-target } 'Running candidate was not protected.' }
    finally { if (-not $running.HasExited) { $running.Kill(); $running.WaitForExit() }; $running.Dispose() }

    # Actual cargo clean, not a deletion mock; preserve the executable by hash.
    Clear-AInboxBuildCache -ProjectRoot $root -Name choices-target
    Assert-CacheTest (-not (Test-Path -LiteralPath (Join-Path $target 'debug\deps'))) 'Dependencies remained after cleanup.'
    Assert-CacheTest ((Get-AInboxCacheFileHash -LiteralPath $ready) -eq $hash) 'Ready executable changed.'
    Assert-CacheTest ([IO.File]::ReadAllText($receipt) -eq 'durable verification result') 'Verification receipt changed.'
    Assert-CacheTest ([IO.File]::ReadAllText((Join-Path $mainTarget 'service.db')) -eq 'runtime sentinel') 'Runtime target changed.'
    $result = & $ready
    Assert-CacheTest ($result -eq 'ready fixture') 'Preserved executable no longer runs.'

    # Run an actual owning verification script against the private mini crate:
    # success must trigger finally cleanup without touching any real service/DB.
    $env:CARGO_TARGET_DIR = $oldTarget
    $env:CARGO_BUILD_BUILD_DIR = $null
    $fixturePolicy = Join-Path $root 'scripts\build-cache-policy.json'
    [IO.File]::WriteAllText($fixturePolicy, '{"enabled":false,"activatedAt":null}', $encoding)
    Invoke-CacheFixtureScript -Path (Join-Path $root 'scripts\verify-external-permissions.ps1')
    Assert-CacheTest ($LASTEXITCODE -eq 0) 'Disabled cleanup changed verification success.'
    Assert-CacheTest (Test-Path -LiteralPath (Join-Path $root 'artifacts\native-permission-target\debug\deps')) 'Disabled policy still deleted cache files.'
    Enable-AInboxPostCheckCleanup -ProjectRoot $root
    $activated = [IO.File]::ReadAllText($fixturePolicy) | ConvertFrom-Json
    Assert-CacheTest ($activated.enabled -eq $true -and $activated.activatedAt) 'Atomic activation was not persisted.'
    Enable-AInboxPostCheckCleanup -ProjectRoot $root
    Invoke-CacheFixtureScript -Path (Join-Path $root 'scripts\verify-external-permissions.ps1')
    Assert-CacheTest ($LASTEXITCODE -eq 0) 'Owning verification hook failed.'
    Assert-CacheTest (-not (Test-Path -LiteralPath (Join-Path $root 'artifacts\native-permission-target\debug\deps'))) 'Success hook did not clean dependencies.'
    # A failed check also cleans, but must keep its nonzero exit code.
    $env:CARGO_BUILD_BUILD_DIR = $target
    & cargo build --frozen --manifest-path (Join-Path $root 'Cargo.toml') --target-dir $target
    if ($LASTEXITCODE) { throw 'Failure-hook setup build failed.' }
    $env:CARGO_BUILD_BUILD_DIR = $null
    Assert-CacheTest (Test-Path -LiteralPath (Join-Path $target 'debug\deps')) 'Failure-hook setup did not create cache files.'
    [IO.File]::WriteAllText((Join-Path $root 'src\main.rs'), 'fn main(){println!("bad formatting");}', $encoding)
    Invoke-CacheFixtureScript -Path (Join-Path $root 'scripts\verify-choices.ps1')
    Assert-CacheTest ($LASTEXITCODE -ne 0) 'Cleanup concealed verification failure.'
    Write-Host "PASS: failed owning hook retained exit $LASTEXITCODE."
    Assert-CacheTest (-not (Test-Path -LiteralPath (Join-Path $target 'debug\deps'))) 'Failure hook did not clean dependencies.'
    [IO.File]::WriteAllText((Join-Path $root 'src\main.rs'), $formattedMain, $encoding)
    $global:LASTEXITCODE = 0
    Write-Host "PASS: real Cargo clean, ready exe/hash, reports, runtime exclusion, links, active process/lock, atomic activation and success/failure hooks. Fixture: $root"
} finally {
    $env:CARGO_TARGET_DIR = $oldTarget
    $env:CARGO_BUILD_BUILD_DIR = $oldBuild
}
