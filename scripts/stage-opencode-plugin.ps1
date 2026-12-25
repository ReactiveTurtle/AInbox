param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('\A[A-Za-z0-9][A-Za-z0-9_-]{0,63}\z')]
    [string]$Name
)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through invoke-verify.ps1.' }
if ($Name -match '^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])$') { throw 'Reserved Windows output name.' }

$repo = Split-Path -Parent $PSScriptRoot
$source = Join-Path $repo 'integrations/opencode'
$artifacts = Join-Path $repo 'artifacts'
$stageRoot = Join-Path $artifacts 'opencode-staging'
foreach ($dir in @($artifacts, $stageRoot)) {
    if (-not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir | Out-Null }
    $item = Get-Item -LiteralPath $dir -Force
    if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Not a local staging directory: $dir"
    }
}
$output = Join-Path $stageRoot $Name
if (Test-Path -LiteralPath $output) { throw "Staging output already exists: $output" }

$node = (Get-Command node.exe -CommandType Application | Select-Object -First 1).Source
$npm = (Get-Command npm.cmd -CommandType Application | Select-Object -First 1).Source
& $node -e "process.exit(process.platform==='win32'&&process.arch==='x64'&&parseInt(process.versions.node,10)>=24?0:1)"
if ($LASTEXITCODE -ne 0) { throw 'Staging requires Windows x64 Node.js 24 or later and npm.cmd.' }

$work = Join-Path $stageRoot ('.stage-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
try {
    $package = Join-Path $work 'package'
    New-Item -ItemType Directory -Path (Join-Path $package 'src') | Out-Null
    foreach ($file in @('package.json', 'package-lock.json', 'src/index.mjs', 'src/completion-bridge.mjs',
        'src/completion-source.mjs', 'src/event-publisher.mjs', 'src/provider-http.mjs',
        'src/registration.mjs', 'src/secret-store.mjs', 'src/watch-rpc.mjs',
        'src/watch-contract.mjs', 'src/watch-controller.mjs', 'src/watch-menu.mjs',
        'src/global-watch.mjs', 'src/tui.tsx',
        'src/initialization-diagnostic.mjs', 'src/action-bridge.mjs', 'src/action-provider.mjs',
        'src/native-new-task.mjs', 'src/native-question-client.mjs', 'src/question-bridge.mjs',
        'src/question-normalizer.mjs', 'src/native-answer-question.mjs')) {
        [IO.File]::Copy((Join-Path $source $file), (Join-Path $package $file))
    }

    # No inherited npm settings, user/global npmrc, production credentials or source node_modules.
    $start = New-Object System.Diagnostics.ProcessStartInfo
    $start.FileName = Join-Path $env:SystemRoot 'System32/cmd.exe'
    $start.Arguments = '/d /s /c ""%AINBOX_STAGE_NPM%" ci --omit=dev --include=optional --ignore-scripts --no-audit --no-fund --no-bin-links --no-update-notifier --registry=https://registry.npmjs.org/ --userconfig=../user.npmrc --globalconfig=../global.npmrc --cache=../cache --fetch-retries=0 --fetch-timeout=20000"'
    $start.WorkingDirectory = $package
    $start.UseShellExecute = $false
    $start.EnvironmentVariables.Clear()
    foreach ($key in @('SystemRoot', 'WINDIR', 'COMSPEC', 'PATHEXT')) {
        $start.EnvironmentVariables[$key] = [Environment]::GetEnvironmentVariable($key)
    }
    $start.EnvironmentVariables['PATH'] = "$(Split-Path -Parent $node);$(Join-Path $env:SystemRoot 'System32')"
    $start.EnvironmentVariables['AINBOX_STAGE_NPM'] = $npm
    foreach ($key in @('HOME', 'USERPROFILE', 'LOCALAPPDATA', 'APPDATA', 'TEMP', 'TMP')) {
        $start.EnvironmentVariables[$key] = $work
    }
    $process = [Diagnostics.Process]::Start($start)
    try {
        $process.WaitForExit()
        if ($process.ExitCode -ne 0) { throw "Locked npm ci failed (exit $($process.ExitCode))." }
    } finally { $process.Dispose() }

    # Keep npm's distribution files and license notices, but not its internal install lock.
    $modules = Join-Path $package 'node_modules'
    $installLock = Join-Path $modules '.package-lock.json'
    if (Test-Path -LiteralPath $installLock) { Remove-Item -LiteralPath $installLock }
    $scope = Join-Path $modules '@napi-rs'
    $moduleEntries = @(Get-ChildItem -LiteralPath $modules -Force)
    $scopeEntries = @(Get-ChildItem -LiteralPath $scope -Force)
    $opencodeEntries = @(Get-ChildItem -LiteralPath (Join-Path $modules '@opencode') -Force)
    $schemaEntries = @(Get-ChildItem -LiteralPath (Join-Path $modules '@standard-schema') -Force)
    if ((($moduleEntries.Name | Sort-Object) -join ',') -cne '@napi-rs,@opencode,@standard-schema,effect' -or
        (($scopeEntries.Name | Sort-Object) -join ',') -cne 'keyring,keyring-win32-x64-msvc' -or
        (($opencodeEntries.Name | Sort-Object) -join ',') -cne 'client,protocol,schema' -or
        $schemaEntries.Count -ne 1 -or $schemaEntries[0].Name -cne 'spec' -or
        -not (Test-Path -LiteralPath (Join-Path $scope 'keyring-win32-x64-msvc/keyring.win32-x64-msvc.node') -PathType Leaf)) {
        throw 'Unexpected production dependency layout; expected locked keyring and official OpenCode client tree.'
    }

    # Same-volume rename refuses an existing destination, including after the early check.
    [IO.Directory]::Move($package, $output)
    Write-Host "Staged (not installed or enabled): $output"
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
