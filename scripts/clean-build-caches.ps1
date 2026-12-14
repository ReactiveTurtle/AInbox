param([switch]$Apply, [switch]$ActivateOnly)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run this script through the shared invoke-verify.ps1 build/test lock.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
if ($ActivateOnly) {
    if ($Apply) { throw 'Choose -Apply or -ActivateOnly, not both.' }
    Enable-AInboxPostCheckCleanup
    return
}
$volume = [IO.DriveInfo]::new([IO.Path]::GetPathRoot($PSScriptRoot))
$before = $volume.AvailableFreeSpace
$root = Split-Path -Parent $PSScriptRoot
$runtime = Join-Path $root 'target\debug\ainbox.exe'
$runtimeBefore = if (Test-Path -LiteralPath $runtime) { (Get-FileHash -LiteralPath $runtime -Algorithm SHA256).Hash } else { $null }
foreach ($name in @('choices-target','workspace-target','native-permission-target')) {
    Clear-AInboxBuildCache -Name $name -Preview:(-not $Apply)
}
$after = $volume.AvailableFreeSpace
$runtimeAfter = if (Test-Path -LiteralPath $runtime) { (Get-FileHash -LiteralPath $runtime -Algorithm SHA256).Hash } else { $null }
if ($runtimeBefore -ne $runtimeAfter) { throw 'Installed executable changed during maintenance; this script never writes there. Check concurrent service maintenance.' }
Write-Host "Volume free bytes before: $before; after: $after; observed delta: $($after - $before)."
if ($Apply) {
    $receiptRoot = Join-Path $root 'artifacts\build-cache-maintenance'
    [IO.Directory]::CreateDirectory($receiptRoot) | Out-Null
    $receipt = Join-Path $receiptRoot ('cleaned-' + [Guid]::NewGuid().ToString('N') + '.json')
    [pscustomobject]@{
        completedAt = [datetimeoffset]::UtcNow.ToString('o')
        sessionId = $env:BOY_SCOUT_VERIFY_SESSION
        caches = @('choices-target','workspace-target','native-permission-target')
        freeBeforeBytes = $before
        freeAfterBytes = $after
        observedFreeDeltaBytes = $after - $before
        installedExecutableSha256 = $runtimeAfter
        readyExecutablesAndSymbolsPreserved = $true
    } | ConvertTo-Json | Set-Content -LiteralPath $receipt -Encoding UTF8
    Write-Host "Maintenance receipt: $receipt"
    # -Apply applies the user's selected policy as well as the initial cleanup.
    # The caller runs the disposable verification before this explicit step.
    Enable-AInboxPostCheckCleanup
}
if (-not $Apply) { Write-Host 'Preview only. -Apply is required for the explicitly selected three caches.' }
