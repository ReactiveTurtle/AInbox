param(
    [string]$PlaywrightModule = 'C:/Users/denis.aktuganov/.config/opencode/node_modules/playwright'
)
$ErrorActionPreference = 'Stop'
if (!$env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through D:/Projects/boy-scout/scripts/invoke-verify.ps1 with a unique SessionId.' }
Set-Location (Split-Path -Parent $PSScriptRoot)
if (!(Test-Path (Join-Path $PlaywrightModule 'package.json'))) { throw 'Installed Playwright is unavailable; do not install.' }
$run = Join-Path (Get-Location) ('artifacts/navigation-copy/ITR085-b7e21c94/runtime-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $run | Out-Null
$previous = $env:AINBOX_NAVIGATION_EVIDENCE
$env:AINBOX_NAVIGATION_EVIDENCE = $run
$receipt = [ordered]@{ session = $env:BOY_SCOUT_VERIFY_SESSION; cwd = (Get-Location).Path; started = [DateTime]::UtcNow.ToString('o'); status = 'running'; commands = @(); hashes = @(); screenshots = @(); scope = 'Fresh Angular + disposable loopback HTTP/in-memory fixtures. No Rust/auth/production lifecycle or real external actions.' }
try {
    $files = @('scripts/verify-navigation-copy.ps1','scripts/build-workspace-ui.cjs','scripts/check-workspace-ui.cjs','scripts/check-consumer-access.cjs') + @(Get-ChildItem web/src -Recurse -File | ForEach-Object { $_.FullName })
    $receipt.hashes = @($files | ForEach-Object { $h = Get-FileHash $_ -Algorithm SHA256; @{ path = $h.Path; sha256 = $h.Hash } })
    $commands = @(
        @('--check', 'scripts/check-workspace-ui.cjs'),
        @('--check', 'scripts/check-consumer-access.cjs'),
        @('scripts/build-workspace-ui.cjs', 'dist/navigation-copy-verify'),
        @('scripts/check-workspace-ui.cjs', $PlaywrightModule, 'web/dist/navigation-copy-verify/browser', '--no-narrow', '--expect-access-command'),
        @('scripts/check-consumer-access.cjs', $PlaywrightModule, '--assets=web/dist/navigation-copy-verify/browser')
    )
    foreach ($arguments in $commands) {
        $log = Join-Path $run ('command-' + $receipt.commands.Count + '.log')
        & node @arguments *> $log
        $code = $LASTEXITCODE
        Get-Content $log | Write-Host
        $receipt.commands += @{ executable = 'node'; arguments = $arguments; exit = $code; log = $log }
        if ($code -ne 0) { throw "node $($arguments -join ' ') failed: exit $code; see $log" }
    }
    foreach ($item in $receipt.hashes) {
        if ((Get-FileHash $item.path -Algorithm SHA256).Hash -ne $item.sha256) { throw "Input changed during verification: $($item.path)" }
    }
    $receipt.status = 'PASS'
} catch {
    $receipt.status = 'FAIL'
    $receipt.error = $_.Exception.Message
    throw
} finally {
    $receipt.screenshots = @(Get-ChildItem $run -Recurse -Filter *.png | ForEach-Object { @{ path = $_.FullName; sha256 = (Get-FileHash $_.FullName -Algorithm SHA256).Hash; modified = $_.LastWriteTimeUtc.ToString('o') } })
    $receipt.finished = [DateTime]::UtcNow.ToString('o')
    $receipt | ConvertTo-Json -Depth 10 | Set-Content (Join-Path $run 'receipt.json') -Encoding utf8
    $env:AINBOX_NAVIGATION_EVIDENCE = $previous
    Write-Host "R026 receipt: $run/receipt.json"
}
