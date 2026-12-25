# AInbox development tooling. Not sourced by the service.
function Get-AInboxCacheFileHash {
    param([Parameter(Mandatory=$true)][string]$LiteralPath)
    $sha256 = [Security.Cryptography.SHA256]::Create()
    $stream = $null
    try {
        $stream = [IO.File]::Open($LiteralPath, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
        return [BitConverter]::ToString($sha256.ComputeHash($stream)).Replace('-', '')
    } finally {
        try { if ($null -ne $stream) { $stream.Dispose() } }
        finally { $sha256.Dispose() }
    }
}

function Assert-AInboxCachePath {
    param([string]$Path)
    for ($current = [IO.Path]::GetFullPath($Path); $current; $current = [IO.Path]::GetDirectoryName($current)) {
        if ((Test-Path -LiteralPath $current) -and ((Get-Item -LiteralPath $current -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Cache cleanup refuses link/junction: $current"
        }
    }
}

function Assert-AInboxCacheIdle {
    param([string]$Target)
    $prefix = $Target.TrimEnd('\') + '\'
    foreach ($process in @(Get-CimInstance Win32_Process -ErrorAction Stop)) {
        if ($process.ExecutablePath -and $process.ExecutablePath.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
            throw "Cache is used by process $($process.ProcessId): $($process.Name)"
        }
        # Cargo's target can be passed via inherited env rather than command line.
        # An unrelated direct cargo/rustc run is conservatively a reason to defer.
        if ($process.Name -in @('cargo.exe','rustc.exe','rustdoc.exe')) {
            throw "Compiler process $($process.ProcessId) is active; retry cleanup after it exits."
        }
    }
    foreach ($name in @('.cargo-lock','.cargo-build-lock','.cargo-artifact-lock')) {
        $path = Join-Path $Target ('debug\' + $name)
        if (Test-Path -LiteralPath $path) {
            $probe = [IO.File]::Open($path, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
            $probe.Dispose()
        }
    }
}

function Clear-AInboxBuildCache {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory=$true)]
        [ValidateSet('choices-target','workspace-target','native-permission-target')][string]$Name,
        [string]$ProjectRoot = (Split-Path -Parent $PSScriptRoot),
        [string]$PreservationDirectory,
        [switch]$Preview
    )
    $ErrorActionPreference = 'Stop'
    if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Cache cleanup requires the shared invoke-verify.ps1 build/test lock.' }
    # Explicit low-space recovery only: not a new cache root or an automatic fallback.
    if ($PreservationDirectory) {
        $PreservationDirectory = [IO.Path]::GetFullPath($PreservationDirectory).TrimEnd('\')
        if ([IO.Path]::GetDirectoryName($PreservationDirectory) -ine 'D:\AInbox-verification-recovery' -or
            [IO.Path]::GetFileName($PreservationDirectory) -notmatch '^[a-fA-F0-9]{32}$') {
            throw 'Recovery preservation requires a unique GUID directory directly under D:\AInbox-verification-recovery.'
        }
        Assert-AInboxCachePath $PreservationDirectory
        if (Test-Path -LiteralPath $PreservationDirectory) { throw 'Recovery preservation directory already exists; inspect it, do not overwrite.' }
    }
    $root = [IO.Path]::GetFullPath($ProjectRoot)
    Assert-AInboxCachePath $root
    $manifest = Join-Path $root 'Cargo.toml'
    if (-not (Test-Path -LiteralPath $manifest) -or [IO.File]::ReadAllText($manifest) -notmatch '(?m)^name\s*=\s*"ainbox"\s*$') {
        throw 'Expected the explicitly selected AInbox Cargo project.'
    }
    $target = Join-Path $root ('artifacts\' + $Name)
    Assert-AInboxCachePath $target
    if (-not (Test-Path -LiteralPath $target)) { Write-Host "Cache absent: $Name"; return }
    $tag = Join-Path $target 'CACHEDIR.TAG'
    Assert-AInboxCachePath $tag
    if (-not (Test-Path -LiteralPath $tag) -or -not [IO.File]::ReadAllText($tag).StartsWith('Signature: 8a477f597d28d172789f06886806bc55')) {
        throw "Missing/invalid Cargo cache signature: $target"
    }
    $profile = Join-Path $target 'debug'
    if (-not (Test-Path -LiteralPath $profile)) { Write-Host "Cache already clean: $Name"; return }
    Assert-AInboxCachePath $profile
    $directories = @('.fingerprint','build','deps','examples','incremental')
    $files = @('.cargo-lock','.cargo-build-lock','.cargo-artifact-lock','ainbox.d','ainbox.exe','ainbox.pdb','libainbox.d','libainbox.rlib')
    foreach ($entry in @(Get-ChildItem -LiteralPath $profile -Force)) {
        if (($entry.PSIsContainer -and $entry.Name -notin $directories) -or (-not $entry.PSIsContainer -and $entry.Name -notin $files)) {
            throw "Unknown profile entry preserved; inspect before cleanup: $($entry.FullName)"
        }
    }
    # Validate the entire narrow profile without following reparse points. Cargo
    # clean must never be allowed to traverse into durable/foreign directories.
    $pending = New-Object 'Collections.Generic.Stack[string]'
    $pending.Push($profile)
    [long]$bytes = 0
    while ($pending.Count) {
        $directory = $pending.Pop()
        foreach ($entry in ([IO.DirectoryInfo]::new($directory)).EnumerateFileSystemInfos()) {
            if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Cache contains a link/junction: $($entry.FullName)" }
            if ($entry.Attributes -band [IO.FileAttributes]::Directory) { $pending.Push($entry.FullName) }
            else {
                if ($entry.Extension -in @('.db','.sqlite','.sqlite3') -or $entry.Name -match '(-wal|-shm)$') {
                    throw "Database/sidecar inside profile preserved; inspect before cleanup: $($entry.FullName)"
                }
                $bytes += $entry.Length
            }
        }
    }
    Assert-AInboxCacheIdle $target
    if ($Preview) { Write-Host "Preview $Name : $bytes logical profile bytes; ready exe/PDB and external receipts will be kept."; return }
    $stage = if ($PreservationDirectory) { $PreservationDirectory } else {
        Join-Path $root ('artifacts\build-cache-maintenance\' + [Guid]::NewGuid().ToString('N'))
    }
    Assert-AInboxCachePath $stage
    [IO.Directory]::CreateDirectory($stage) | Out-Null
    $preserved = @()
    foreach ($leaf in @('ainbox.exe','ainbox.pdb')) {
        $source = Join-Path $profile $leaf
        if (Test-Path -LiteralPath $source) {
            $hash = Get-AInboxCacheFileHash -LiteralPath $source
            $destination = Join-Path $stage $leaf
            [IO.File]::Copy($source, $destination, $false)
            if ((Get-AInboxCacheFileHash -LiteralPath $destination) -ne $hash) { throw "Preservation hash mismatch; backup: $stage" }
            $preserved += [pscustomobject]@{ Leaf=$leaf; Hash=$hash; Backup=$destination }
        }
    }
    $previousBuild = $env:CARGO_BUILD_BUILD_DIR
    $previousExit = $global:LASTEXITCODE
    try {
        Assert-AInboxCacheIdle $target
        # Force BOTH Cargo output roots inside the selected cache, even if a
        # caller has a custom build.build-dir in environment/configuration.
        $env:CARGO_BUILD_BUILD_DIR = $target
        & cargo clean --frozen --manifest-path $manifest --target-dir $target --profile dev
        if ($LASTEXITCODE -ne 0) { throw "Cargo cache cleanup failed ($LASTEXITCODE); retained candidate backup: $stage" }
    } finally {
        $env:CARGO_BUILD_BUILD_DIR = $previousBuild
        $global:LASTEXITCODE = $previousExit
        Assert-AInboxCachePath $profile
        [IO.Directory]::CreateDirectory($profile) | Out-Null
        foreach ($item in $preserved) {
            $destination = Join-Path $profile $item.Leaf
            Assert-AInboxCachePath $destination
            if (Test-Path -LiteralPath $destination) {
                if ((Get-AInboxCacheFileHash -LiteralPath $destination) -ne $item.Hash) {
                    throw "Candidate changed; not overwritten. Original retained at $($item.Backup)"
                }
            } else { [IO.File]::Copy($item.Backup, $destination, $false) }
            if ((Get-AInboxCacheFileHash -LiteralPath $destination) -ne $item.Hash) { throw "Restored candidate hash mismatch; backup: $stage" }
        }
    }
    foreach ($item in $preserved) { [IO.File]::Delete($item.Backup) }
    [IO.Directory]::Delete($stage)
    Write-Host "Cleaned $Name intermediate artifacts; ready exe/PDB and verification receipts retained."
}

function Enable-AInboxPostCheckCleanup {
    param([string]$ProjectRoot = (Split-Path -Parent $PSScriptRoot))
    $ErrorActionPreference = 'Stop'
    if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Activation requires the shared invoke-verify.ps1 build/test lock.' }
    $policy = Join-Path ([IO.Path]::GetFullPath($ProjectRoot)) 'scripts\build-cache-policy.json'
    Assert-AInboxCachePath $policy
    $current = [IO.File]::ReadAllText($policy) | ConvertFrom-Json
    if ($current.enabled -isnot [bool]) { throw 'Invalid build-cache policy enabled value.' }
    if ($current.enabled) { Write-Host 'Post-check cleanup is already activated.'; return }
    $token = [Guid]::NewGuid().ToString('N')
    $prepared = Join-Path ([IO.Path]::GetDirectoryName($policy)) ("build-cache-policy-$token.tmp")
    $previous = Join-Path ([IO.Path]::GetDirectoryName($policy)) ("build-cache-policy-$token.previous")
    [IO.File]::WriteAllText($prepared, ([pscustomobject]@{
        enabled = $true
        activatedAt = [datetimeoffset]::UtcNow.ToString('o')
    } | ConvertTo-Json), [Text.UTF8Encoding]::new($false))
    # Windows PowerShell can marshal $null to an empty backup filename for this
    # overload. Use a real same-directory backup path, then delete only that file.
    [IO.File]::Replace($prepared, $policy, $previous)
    $actual = [IO.File]::ReadAllText($policy) | ConvertFrom-Json
    if ($actual.enabled -isnot [bool] -or -not $actual.enabled) { throw "Activation not confirmed; inspect $policy and $previous" }
    [IO.File]::Delete($previous)
    Write-Host 'Post-check cleanup activated for the three managed caches.'
}

function Invoke-AInboxPostCheckCleanup {
    param([Parameter(Mandatory=$true)][string]$Name)
    $savedExit = $global:LASTEXITCODE
    try {
        $policyPath = Join-Path $PSScriptRoot 'build-cache-policy.json'
        if (-not (Test-Path -LiteralPath $policyPath)) { Write-Host 'AInbox post-check cleanup is not activated.'; return }
        $policy = [IO.File]::ReadAllText($policyPath) | ConvertFrom-Json
        if ($policy.enabled -isnot [bool]) { throw 'Invalid build-cache policy enabled value.' }
        if (-not $policy.enabled) { Write-Host 'AInbox post-check cleanup awaits verification/activation.'; return }
        Clear-AInboxBuildCache -Name $Name
    }
    catch { Write-Warning "AInbox cache cleanup deferred: $($_.Exception.Message) Retry Clear-AInboxBuildCache -Name $Name under invoke-verify after resolving the cause; no service stop was attempted." }
    finally { $global:LASTEXITCODE = $savedExit }
}
