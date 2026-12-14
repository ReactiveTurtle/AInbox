$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) {
    throw 'Run this fixture through the shared boy-scout invoke-verify.ps1 lock.'
}

$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../../..')).Path
$run = Join-Path $root 'artifacts/todograph-client-itr-024'
New-Item -ItemType Directory -Path $run | Out-Null
try {
    $env:DOTNET_CLI_HOME = Join-Path $run 'dotnet-home'
    $env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
    $env:DOTNET_NOLOGO = '1'
    $env:DOTNET_CLI_WORKLOAD_UPDATE_NOTIFY_DISABLE = 'true'
    $env:NUGET_PACKAGES = Join-Path $run 'packages'
    $env:NUGET_HTTP_CACHE_PATH = Join-Path $run 'http-cache'
    $env:TEMP = $run
    $env:TMP = $run
    Push-Location -LiteralPath $run
    try {
        $project = Join-Path $PSScriptRoot 'ConsumerClientFixture.csproj'
        & dotnet build $project --nologo --configuration Release --disable-build-servers `
            --artifacts-path $run -p:UseSharedCompilation=false "-p:RestoreSources=$run" -p:NuGetAudit=false
        if ($LASTEXITCODE -ne 0) { throw 'Fixture build failed.' }
        & dotnet (Join-Path $run 'bin/ConsumerClientFixture/release/ConsumerClientFixture.dll')
        if ($LASTEXITCODE -ne 0) { throw 'Loopback fixture failed.' }
    }
    finally {
        Pop-Location
    }
}
finally {
    # This directory was created above without -Force; never remove a pre-existing directory.
    Remove-Item -LiteralPath $run -Recurse -Force
    Write-Host 'Fixture artifact cleanup PASS.'
}
