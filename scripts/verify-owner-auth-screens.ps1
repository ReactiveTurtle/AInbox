param([Parameter(Mandatory=$true)][string]$PlaywrightModule)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$output=Join-Path $root ('artifacts/owner-auth/ITR097-auth-screens/runs/'+[Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;cwd=$root;phases=@();workingInstallTouched=$false;cargoInvoked=$false}
function Phase([string]$Name,[scriptblock]$Command){
    & $Command *> (Join-Path $output ($Name+'.log'))
    $code=$LASTEXITCODE
    $result.phases+=@{name=$Name;command=$Command.ToString().Trim();exit=$code}
    Write-Host "$Name exit=$code"
    if($code -ne 0){throw "$Name failed ($code); see $output/$Name.log"}
}
Push-Location $root
try {
    $ui=@('web/src/app/app.html','web/src/app/owner-login.ts','web/src/app/owner-login.html','web/src/app/owner-login.scss','web/src/app/owner-session-policy.ts')
    Phase format {& ./web/node_modules/.bin/prettier.cmd --check @ui}
    foreach($script in @('check-owner-auth-runtime.cjs','check-owner-auth-faults.cjs','check-owner-auth-screens.cjs')){
        Phase ('syntax-'+$script) {node --check "scripts/$script"}
    }
    Phase policy {node scripts/check-owner-auth-policy.cjs}
    $inputs=@(Get-ChildItem web/src -Recurse -File | Get-FileHash -Algorithm SHA256 | Select-Object Path,Hash)
    $inputs+=@(Get-FileHash web/angular.json,web/package.json,web/package-lock.json -Algorithm SHA256 | Select-Object Path,Hash)
    $inputs | ConvertTo-Json | Set-Content (Join-Path $output 'ui-source-manifest.json')
    Phase angular {node scripts/build-workspace-ui.cjs dist/auth-screens-verify}
    $assets=(Resolve-Path 'web/dist/auth-screens-verify/browser').Path
    @(Get-ChildItem $assets -Recurse -File | ForEach-Object {
        @{path=[IO.Path]::GetRelativePath($assets,$_.FullName);sha256=(Get-FileHash $_.FullName -Algorithm SHA256).Hash}
    }) | ConvertTo-Json | Set-Content (Join-Path $output 'ui-assets-manifest.json')
    $module=(Resolve-Path -LiteralPath $PlaywrightModule).Path
    Phase runtime {node scripts/check-owner-auth-screens.cjs $module $assets $output}
    $result.status='passed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    if($inputs){
        $result.inputsStable=(@($inputs | Where-Object {(Get-FileHash -LiteralPath $_.Path -Algorithm SHA256).Hash -ne $_.Hash}).Count -eq 0)
        if(-not $result.inputsStable){$result.status='failed';$result.error='UI input changed during verification'}
    }
    Pop-Location
    $result.finished=[datetimeoffset]::UtcNow.ToString('o')
    $result | ConvertTo-Json -Depth 6 | Set-Content (Join-Path $output 'receipt.json')
    Write-Host "Evidence: $output"
}
if($result.status -ne 'passed'){exit 1}
exit 0
