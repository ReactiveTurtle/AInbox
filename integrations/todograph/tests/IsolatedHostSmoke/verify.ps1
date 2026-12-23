param(
    [Parameter(Mandatory = $true)] [string]$TodoGraphRoot,
    [string]$PackageCache = (Join-Path $HOME '.nuget/packages'),
    [switch]$Browser,
    [string]$ShellRoot,
    [string]$PlaywrightModule,
    [string]$ChromeExecutable
)

$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Use the TodoGraph scripts/invoke-verify.ps1 wrapper.' }
function Get-FixtureFileSha256([string]$LiteralPath) {
    $sha256 = [Security.Cryptography.SHA256]::Create()
    try {
        $stream = [IO.File]::OpenRead($LiteralPath)
        try {
            [pscustomobject]@{
                Algorithm = 'SHA256'
                Hash = [BitConverter]::ToString($sha256.ComputeHash($stream)).Replace('-', '')
                Path = $LiteralPath
            }
        } finally { $stream.Dispose() }
    } finally { $sha256.Dispose() }
}
$hostRoot = (Resolve-Path -LiteralPath $TodoGraphRoot).Path
if ((Get-Location).Path -ne $hostRoot -or -not (Test-Path -LiteralPath (Join-Path $hostRoot 'scripts/invoke-verify.ps1') -PathType Leaf)) {
    throw 'TodoGraphRoot must be the checkout locked by its invoke-verify.ps1 wrapper.'
}
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../../../..')).Path
$artifacts = Get-Item -LiteralPath (Join-Path $repo 'artifacts')
if (-not $artifacts.PSIsContainer -or ($artifacts.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'An existing plain AInbox artifacts directory is required.'
}
$package = Join-Path $PackageCache 'mcmaster.netcore.plugins/2.0.0/mcmaster.netcore.plugins.2.0.0.nupkg'
if (-not (Test-Path -LiteralPath $package -PathType Leaf)) { throw 'The TodoGraph host dependency McMaster.NETCore.Plugins 2.0.0 is not available in the supplied local NuGet cache.' }
if (!$Browser -and ($ShellRoot -or $PlaywrightModule -or $ChromeExecutable)) { throw 'Browser inputs require -Browser.' }
if ($Browser) {
    if (!$ShellRoot -or !$PlaywrightModule -or !$ChromeExecutable) { throw 'Pass explicit -ShellRoot, -PlaywrightModule and -ChromeExecutable.' }
    $shell = Get-Item -LiteralPath $ShellRoot
    $pw = Get-Item -LiteralPath $PlaywrightModule
    $chrome = Get-Item -LiteralPath $ChromeExecutable
    $expectedRoot = Join-Path $hostRoot 'src\TodoGraph.Api\wwwroot'
    if (!$shell.PSIsContainer -or $shell.FullName.TrimEnd('\') -ne $expectedRoot -or ($shell.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $pw.PSIsContainer -or $pw.Name -ne 'index.mjs' -or ($pw.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $chrome.PSIsContainer -or $chrome.Name -ne 'chrome.exe' -or ($chrome.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Require the checked-out prebuilt wwwroot and plain local Playwright index.mjs and Chrome executable files.'
    }
    foreach ($inputFile in @($shell, $pw, $chrome)) {
        if ($inputFile.FullName -notmatch '^[A-Za-z]:\\') { throw 'Browser inputs must be local files, not a network share.' }
        $ancestor = if ($inputFile.PSIsContainer) { $inputFile.Parent } else { $inputFile.Directory }
        while ($ancestor) {
            if ($ancestor.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Browser input traverses a reparse point.' }
            $ancestor = $ancestor.Parent
        }
    }
}
$nonce = [Guid]::NewGuid().ToString('N')
$prefix = if ($Browser) { 'itr-027-run-' } else { 'itr-025-run-' }
$run = (New-Item -ItemType Directory -Path (Join-Path $artifacts.FullName ($prefix + $nonce))).FullName
try {
    $env:DOTNET_CLI_HOME = Join-Path $run 'dotnet-home'
    $env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
    $env:DOTNET_NOLOGO = '1'
    $env:DOTNET_CLI_WORKLOAD_UPDATE_NOTIFY_DISABLE = 'true'
    $env:NUGET_PACKAGES = Join-Path $run 'packages'
    $env:NUGET_HTTP_CACHE_PATH = Join-Path $run 'http-cache'
    $env:TEMP = $run
    $env:TMP = $run
    if ($Browser) {
        $evidence = (New-Item -ItemType Directory -Path (Join-Path $artifacts.FullName ('itr-027-browser-' + $nonce))).FullName
        Write-Host "Browser evidence: $evidence"
        $snapshot = (New-Item -ItemType Directory -Path (Join-Path $run 'prebuilt-shell')).FullName
        function Get-ShellInputs([string]$directory) {
            foreach ($entry in Get-ChildItem -LiteralPath $directory -Force) {
                if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Reparse entry in prebuilt shell.' }
                if ($entry.PSIsContainer) {
                    Get-ShellInputs $entry.FullName
                } elseif ($entry.Extension -in @('.html', '.js', '.css', '.ico', '.svg', '.woff', '.woff2', '.json')) {
                    $relative = $entry.FullName.Substring($shell.FullName.TrimEnd('\').Length + 1).Replace('\', '/')
                    if ($relative -notmatch '^(?:[A-Za-z0-9_-]+\.(?:html|js|css|ico|svg)|(?:fonts|routing)/[A-Za-z0-9_./-]+)$') { throw 'Unexpected prebuilt asset path.' }
                    [pscustomobject]@{ path = $relative; bytes = $entry.Length; sha256 = (Get-FixtureFileSha256 -LiteralPath $entry.FullName).Hash }
                }
            }
        }
        $inventory = @(Get-ShellInputs $shell.FullName | Sort-Object path)
        if ($inventory.Count -gt 500 -or ($inventory | Measure-Object bytes -Sum).Sum -gt 32MB -or 'index.html' -notin $inventory.path) {
            throw 'Missing or oversized compiled TodoGraph shell; no build or fallback.'
        }
        $html = Get-Content -LiteralPath (Join-Path $shell.FullName 'index.html') -Raw
        $script = [regex]::Match($html, '<script\s+src="([A-Za-z0-9_-]+\.js)"\s+type="module"')
        if ($html -notmatch '<app-root>' -or !$script.Success -or $script.Groups[1].Value -notin $inventory.path) {
            throw 'Incompatible prebuilt shell entry document; no build or fallback.'
        }
        foreach ($asset in $inventory) {
            $destination = Join-Path $snapshot $asset.path
            New-Item -ItemType Directory -Force (Split-Path -Parent $destination) | Out-Null
            Copy-Item -LiteralPath (Join-Path $shell.FullName $asset.path) -Destination $destination
            if ((Get-FixtureFileSha256 -LiteralPath $destination).Hash -ne $asset.sha256) { throw 'Prebuilt asset changed during snapshot.' }
        }
        $inventoryJson = ConvertTo-Json -InputObject $inventory -Depth 4 -Compress
        [pscustomobject]@{
            provenance = 'Existing prebuilt checkout assets; not built or attributed to a source revision by this run.'
            shellRoot = $shell.FullName; assets = $inventory
            playwright = Get-FixtureFileSha256 -LiteralPath $pw.FullName; chrome = Get-FixtureFileSha256 -LiteralPath $chrome.FullName
        } | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $evidence 'prebuilt-inputs.json') -Encoding UTF8
        $ui = Join-Path $run 'fixture-ui'
        # Official fixture-only ESM bundling with the existing UI SDK and local dependencies.
        & node.exe (Join-Path $hostRoot 'scripts/build-plugin-ui.mjs') $ui --package (Join-Path $PSScriptRoot 'Fixture')
        $bundleExit = $LASTEXITCODE
        if ($bundleExit -ne 0) { throw "Fixture-only UI bundler exit $bundleExit; no fallback." }
        $bundle = Join-Path $ui 'ainbox-consumer-smoke-fixture/ui/main.js'
        Get-FixtureFileSha256 -LiteralPath $bundle | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $evidence 'fixture-bundle.json') -Encoding UTF8
    }
    $feed = (New-Item -ItemType Directory -Path (Join-Path $run 'feed')).FullName
    Copy-Item -LiteralPath $package -Destination $feed
    $outputs = Join-Path $run 'build'
    $options = @('-nologo', '-p:Configuration=Release', "-p:ArtifactsPath=$outputs", "-p:TodoGraphRoot=$hostRoot",
        "-p:RestoreSources=$feed", '-p:RestoreFallbackFolders=', '-p:NuGetAudit=false', '-p:UseSharedCompilation=false')
    $pluginProject = Join-Path $PSScriptRoot 'Fixture/PluginFixture.csproj'
    $smokeProject = Join-Path $PSScriptRoot 'HostSmoke.csproj'
    Push-Location -LiteralPath $run
    try {
        # Evaluate without targets, then build with identical global properties. Check both
        # external project references, not just the entry project output directory.
        foreach ($project in @($pluginProject, $smokeProject,
            (Join-Path $hostRoot 'src/Modules/Contracts/ModuleContracts.csproj'),
            (Join-Path $hostRoot 'src/Plugins/Host/TodoGraph.Plugins.Host.csproj'))) {
            $evaluated = & dotnet msbuild $project @options '-getProperty:OutputPath,IntermediateOutputPath,MSBuildProjectExtensionsPath,UseArtifactsOutput'
            if ($LASTEXITCODE -ne 0) { throw 'Output-isolation evaluation failed; no build attempted.' }
            $properties = ($evaluated -join "`n" | ConvertFrom-Json).Properties
            foreach ($name in @('OutputPath', 'IntermediateOutputPath', 'MSBuildProjectExtensionsPath')) {
                $absolute = [IO.Path]::GetFullPath([IO.Path]::Combine((Split-Path -Parent $project), $properties.$name))
                if ($properties.UseArtifactsOutput -ne 'true' -or -not $absolute.StartsWith($outputs + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
                    throw "Unsafe MSBuild $name for $(Split-Path -Leaf $project); no build attempted."
                }
            }
            Write-Host "Isolated SDK bin/obj/restore paths: $(Split-Path -Leaf $project)"
        }
        foreach ($project in @($pluginProject, $smokeProject)) {
            & dotnet build $project @options --disable-build-servers
            if ($LASTEXITCODE -ne 0) { throw "Fixture build failed: $(Split-Path -Leaf $project)." }
        }
        $hostDll = Join-Path $outputs 'bin/HostSmoke/release/HostSmoke.dll'
        $fixture = Join-Path $outputs 'bin/PluginFixture/release'
        & dotnet $hostDll $fixture
        $httpExit = $LASTEXITCODE
        if ($httpExit -ne 0) { throw "Actual TodoGraph private GET/PUT smoke exit $httpExit." }
        if ($Browser) {
            & dotnet $hostDll $fixture --browser $snapshot $bundle (Join-Path $PSScriptRoot 'browser.mjs') $pw.FullName $chrome.FullName $evidence
            $browserExit = $LASTEXITCODE
            if ($browserExit -ne 0) { throw "Native TodoGraph Chrome smoke exit $browserExit; see $evidence." }
            @(
                Get-FixtureFileSha256 -LiteralPath (Join-Path $evidence 'before.png')
                Get-FixtureFileSha256 -LiteralPath (Join-Path $evidence 'after.png')
            ) | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $evidence 'screenshot-hashes.json') -Encoding UTF8
        }
    }
    finally { Pop-Location }
}
finally {
    try {
        if ($Browser -and $inventoryJson) {
            $current = @(Get-ShellInputs $shell.FullName | Sort-Object path)
            if ((ConvertTo-Json -InputObject $current -Depth 4 -Compress) -cne $inventoryJson) { throw 'Prebuilt shell changed during verification; evidence is not valid.' }
            Write-Host 'Prebuilt shell inventory and SHA256 unchanged.'
        }
    } finally {
        $env:TEMP = [IO.Path]::GetDirectoryName($run)
        $env:TMP = $env:TEMP
        Remove-Item -LiteralPath $run -Recurse -Force
        Write-Host 'Disposable smoke directory cleanup PASS.'
    }
}
