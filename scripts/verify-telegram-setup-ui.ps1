param([Parameter(Mandatory=$true)][string]$PlaywrightModule,[switch]$FormatOwned)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/telegram-setup-ui/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TELEGRAM_BROWSER_TEST_EXE','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS')){
 $saved[$name]=[Environment]::GetEnvironmentVariable($name)
}
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;phases=@();workingInstallationTouched=$false;realTelegramCalls=0;modelCalls=0;rustSourceChanged=$false}
function Phase([string]$name,[scriptblock]$action){
 & $action *> (Join-Path $output ($name+'.log'))
 $code=$LASTEXITCODE
 $result.phases+=@{name=$name;exit=$code}
 Write-Host "$name exit=$code"
 if($code -ne 0){throw "$name failed"}
}
Push-Location $root
try{
 $module=(Resolve-Path -LiteralPath $PlaywrightModule).Path
 $owned=@('web/src/app/telegram-channel.ts','web/src/app/telegram-channel.html','web/src/app/telegram-channel.scss','web/src/app/app.html','web/src/app/consumer-access.ts','web/src/app/consumer-access.html')
 if($FormatOwned){Phase formatOwned {& ./web/node_modules/.bin/prettier.cmd --write @owned}}
 $inputs=@($owned+@('scripts/check-telegram-channel.cjs','scripts/verify-telegram-setup-ui.ps1','scripts/build-workspace-ui.cjs','web/package.json','web/package-lock.json','Cargo.toml','Cargo.lock'))
 $inputs+=@(Get-ChildItem src,integrations/telegram/src,tests,migrations/sqlite -Recurse -File|ForEach-Object {[IO.Path]::GetRelativePath($root,$_.FullName).Replace('\','/')})
 $result.inputHashes=@($inputs|Sort-Object -Unique|ForEach-Object {@{path=$_;sha256=(Get-FileHash -LiteralPath $_).Hash}})
 Phase formatCheck {npm.cmd --prefix web run format:check}
 Phase browserSyntax {node --check scripts/check-telegram-channel.cjs}
 Phase angular {node scripts/build-workspace-ui.cjs dist/telegram-setup-verify}
 $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target'
 $env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
 foreach($name in @('AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS')){Remove-Item "Env:$name" -ErrorAction SilentlyContinue}
 Phase nativeFixture {cargo test --offline --locked --no-default-features --test telegram_consumer --no-run --message-format=json}
 $artifacts=@(Get-Content (Join-Path $output 'nativeFixture.log')|ForEach-Object {try{$item=$_|ConvertFrom-Json;if($item.reason -eq 'compiler-artifact' -and $item.target.name -eq 'telegram_consumer' -and $item.executable){$item.executable}}catch{}})
 if($artifacts.Count -ne 1){throw 'Expected exactly one native fixture executable'}
 $env:AINBOX_TELEGRAM_BROWSER_TEST_EXE=$artifacts[0]
 $assets=Join-Path $root 'web/dist/telegram-setup-verify/browser'
 Phase browser {node scripts/check-telegram-channel.cjs $module $assets (Join-Path $output 'browser')}
 foreach($input in $result.inputHashes){if((Get-FileHash -LiteralPath $input.path).Hash -ne $input.sha256){throw 'Input changed during verification'}}
 $result.assets=$assets
 $result.assetHashes=@(Get-ChildItem $assets -File -Recurse|ForEach-Object {@{path=[IO.Path]::GetRelativePath($assets,$_.FullName);sha256=(Get-FileHash -LiteralPath $_.FullName).Hash}})
 $result.status='passed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{
 try{Invoke-AInboxPostCheckCleanup -Name choices-target}
 finally{
  foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name],'Process')}
  Pop-Location
  $result.finished=[datetimeoffset]::UtcNow.ToString('o')
  $result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json')
  Write-Host "Evidence: $output"
 }
}
if($result.status -ne 'passed'){exit 1}
