param([Parameter(Mandatory=$true)][string]$PlaywrightModule)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$module=(Resolve-Path -LiteralPath $PlaywrightModule).Path
$out=Join-Path $root ('artifacts/workspace-scroll-verify/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($out)
$assets=Join-Path $root 'web/dist/scroll-verify/browser'
$result=[ordered]@{status='failed';phases=@();installed=$false;rustChanged=$false;viewport=$null;visibleMaximizedChrome=$true}
function Phase([string]$name,[scriptblock]$action){
    & $action *> (Join-Path $out ($name+'.log'))
    $code=$LASTEXITCODE
    $result.phases+=@{name=$name;exit=$code}
    Write-Host "$name exit=$code"
    if($code -ne 0){throw "$name failed"}
}
Push-Location $root
try {
    Phase format {& ./web/node_modules/.bin/prettier.cmd --write web/src/app/app.scss web/src/app/app.html web/src/app/app.ts}
    Phase formatCheck {npm.cmd --prefix web run format:check}
    Phase syntax {node --check scripts/check-workspace-scroll.cjs}
    Phase build {npm.cmd --prefix web run build -- --output-path dist/scroll-verify}
    $result.inputHashes=@('web/src/app/app.scss','web/src/app/app.html','web/src/app/app.ts','scripts/check-workspace-scroll.cjs')|ForEach-Object {@{path=$_;sha256=(Get-FileHash $_).Hash}}
    Phase scroll {node scripts/check-workspace-scroll.cjs $module $assets}
    Phase workspace {node scripts/check-workspace-ui.cjs $module $assets --no-narrow}
    Phase consumers {node scripts/check-consumer-access.cjs $module ('--assets='+$assets)}
    Phase policies {node scripts/check-integration-policy-ui.cjs $module $assets}
    foreach($input in $result.inputHashes){if((Get-FileHash $input.path).Hash -ne $input.sha256){throw 'Verified input changed during check'}}
    $result.assets=$assets
    $result.assetHashes=@(Get-ChildItem $assets -File -Recurse|ForEach-Object {@{relative=$_.FullName.Substring($assets.Length+1);sha256=(Get-FileHash $_.FullName).Hash}})
    $result.status='passed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    Pop-Location
    $result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $out 'receipt.json')
    Write-Host "Evidence: $out"
}
if($result.status -ne 'passed'){exit 1}
