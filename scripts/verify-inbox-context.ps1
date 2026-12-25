param([switch]$FormatOwned,[switch]$BackendOnly,[string]$PlaywrightModule='C:/Users/denis.aktuganov/.config/opencode/node_modules/playwright')
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$out=Join-Path $root ('artifacts/inbox-context/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($out)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_CONTEXT_RUNTIME_OUTPUT','AINBOX_CONTEXT_RUNTIME_UI','AINBOX_CONTEXT_RUNTIME_PLAYWRIGHT')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$rust=@('src/service/workspace.rs','src/sqlite/workspace.rs','tests/workspace_http.rs','tests/workspace_sqlite.rs')
$ui=@('web/src/app/app.ts','web/src/app/app.html','web/src/app/app.scss')
if(-not $BackendOnly){$rust+=@('tests/workspace_context_runtime.rs')}
$inputs=@($rust+$ui+'scripts/verify-inbox-context.ps1')
if(-not $BackendOnly){$inputs+=@('scripts/check-inbox-context.cjs')}
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;phases=@();inputHashes=@();candidate=@();cleanup='not-started';installed=$false;realTelegramCalls=0;nativeModelCalls=0;workingRestarts=0;backendOnly=[bool]$BackendOnly}
function Phase([string]$Name,[scriptblock]$Action){
 & $Action *> (Join-Path $out ($Name+'.log'))
 $code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code};Write-Host "$Name exit=$code"
 if($code -ne 0){throw "$Name failed"}
}
Push-Location $root
try{
 $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target';$env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
 $env:AINBOX_TEST_DATABASE_URL=$null;$env:AINBOX_ALLOW_COMPLETION_MODEL_CALLS=$null
 if($FormatOwned){
  Phase rustFormat {rustfmt --edition 2024 --config skip_children=true @rust}
  if(-not $BackendOnly){Phase uiFormat {& ./web/node_modules/.bin/prettier.cmd --write @ui}}
 }
 foreach($file in $inputs){$result.inputHashes+=@{path=$file;sha256=(Get-FileHash -LiteralPath (Join-Path $root $file)).Hash}}
 Phase workspaceSqlite {cargo test --offline --locked --test workspace_sqlite}
 Phase workspaceHttp {cargo test --offline --locked --test workspace_http}
 if(-not $BackendOnly){
  Phase uiFormatCheck {npm.cmd --prefix web run format:check}
  Phase freshUi {node scripts/build-workspace-ui.cjs dist/inbox-context-verify}
  Phase browserSyntax {node --check scripts/check-inbox-context.cjs}
  Phase build {cargo build --offline --locked --bin ainbox}
  $env:AINBOX_CONTEXT_RUNTIME_OUTPUT=Join-Path $out 'runtime';[void][IO.Directory]::CreateDirectory($env:AINBOX_CONTEXT_RUNTIME_OUTPUT)
  $env:AINBOX_CONTEXT_RUNTIME_UI=Join-Path $root 'web/dist/inbox-context-verify/browser'
  $env:AINBOX_CONTEXT_RUNTIME_PLAYWRIGHT=(Resolve-Path -LiteralPath $PlaywrightModule).Path
  Phase browser {cargo test --offline --locked --test workspace_context_runtime real_owner_inbox_context_navigation_and_read_only_projection -- --ignored --exact --nocapture}
  Phase fmt {cargo fmt --all -- --check}
  Phase clippy {cargo clippy --offline --workspace --all-targets --locked -- -D warnings}
  Phase workspace {cargo test --offline --workspace --locked}
  foreach($leaf in @('ainbox.exe','ainbox.pdb')){
   $source=Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf);$destination=Join-Path $out ('candidate/'+$leaf)
   [void][IO.Directory]::CreateDirectory((Split-Path -Parent $destination));$hash=(Get-FileHash -LiteralPath $source).Hash
   [IO.File]::Copy($source,$destination,$false)
   if((Get-FileHash -LiteralPath $destination).Hash -cne $hash){throw 'Candidate preservation changed bytes'}
   $result.candidate+=@{path=$destination;sha256=$hash}
  }
  Copy-Item -LiteralPath $env:AINBOX_CONTEXT_RUNTIME_UI -Destination (Join-Path $out 'candidate/ui') -Recurse
 }
 Phase whitespace {git diff --check -- @rust @ui}
 foreach($input in $result.inputHashes){if((Get-FileHash -LiteralPath (Join-Path $root $input.path)).Hash -cne $input.sha256){throw 'Source changed during verification'}}
 $result.status=if($BackendOnly){'passed-backend-not-installed'}else{'passed-not-installed'}
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{
 try{
  $result.cleanup='completed'
  Invoke-AInboxPostCheckCleanup -Name choices-target *>&1 | ForEach-Object {
   if($_ -is [Management.Automation.WarningRecord]){$result.cleanup='deferred';$result.cleanupWarnings=@($result.cleanupWarnings)+$_.ToString()}
   Write-Host $_
  }
 }catch{$result.cleanup='failed';$result.cleanupError=$_.Exception.Message;$result.status='failed'}
 finally{
  foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
  Pop-Location;$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $out 'receipt.json');Write-Host "Evidence: $out"
 }
}
if($result.status -notin @('passed-backend-not-installed','passed-not-installed')){throw 'Inbox context verification failed'}
$global:LASTEXITCODE=0
