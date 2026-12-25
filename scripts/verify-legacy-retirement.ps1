param([string]$Baseline,[switch]$FormatOwned)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/legacy-retirement/runs/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_TEST_EXE','AINBOX_TELEGRAM_BACKGROUND_TEST_EXE')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$owned=@('src/main.rs','src/lib.rs','src/service.rs','src/service/cli.rs','src/service/http/openapi.rs','src/screenshots.rs','tests/core_runtime.rs','tests/inbox_http.rs','tests/service_logging_cli.rs')
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;phases=@();workingInstallationTouched=$false;postgresCalls=0;realTelegramCalls=0;modelCalls=0;baselineVerified=$false}
function Phase([string]$Name,[scriptblock]$Action){
 & $Action *> (Join-Path $output ($Name+'.log'))
 $code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code};Write-Host "$Name exit=$code"
 if($code -ne 0){throw "$Name failed"}
}
function Packages([string]$Text){
 foreach($block in ($Text -split '(?m)^\[\[package\]\]\r?\n'|Select-Object -Skip 1)){
  $fields=[ordered]@{}
  foreach($name in @('name','version','source','checksum')){
   $match=[regex]::Match($block,'(?m)^'+$name+' = "([^"]*)"\r?$')
   $fields[$name]=if($match.Success){$match.Groups[1].Value}else{''}
  }
  $fields|ConvertTo-Json -Compress
 }
}
Push-Location $root
try{
 $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target';$env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
 foreach($name in @('AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_TEST_EXE','AINBOX_TELEGRAM_BACKGROUND_TEST_EXE')){[Environment]::SetEnvironmentVariable($name,$null)}
 if($Baseline){
  $Baseline=(Resolve-Path -LiteralPath $Baseline).Path
  $before=@(Packages ([IO.File]::ReadAllText((Join-Path $Baseline 'before-Cargo.lock'))))
  foreach($file in (Get-Content (Join-Path $Baseline 'migration-hashes.json') -Raw|ConvertFrom-Json)){
   if((Get-FileHash -LiteralPath $file.path).Hash -cne $file.sha256){throw 'Historical migration bytes changed'}
  }
  $result.migrationFilesPreserved=@(Get-Content (Join-Path $Baseline 'migration-hashes.json') -Raw|ConvertFrom-Json).Count
 }
 $compiler=@(rustc -vV)
 if($LASTEXITCODE -ne 0){throw 'Cannot determine verification host'}
 $hostTarget=($compiler|Where-Object {$_ -match '^host: '}) -replace '^host: ',''
 if(-not $hostTarget -or $hostTarget -notmatch '-pc-windows-msvc$'){throw 'Expected native Windows MSVC host'}
 $result.hostTarget=$hostTarget
 Phase resolve {cargo metadata --offline --quiet --filter-platform $hostTarget --format-version 1}
 if($Baseline){
  $after=@(Packages ([IO.File]::ReadAllText((Join-Path $root 'Cargo.lock'))))
  if(@($after|Where-Object {$_ -notin $before}).Count){throw 'Remaining dependency version/source/checksum changed; no build'}
  $result.removedLockPackages=@($before|Where-Object {$_ -notin $after}).Count;$result.baselineVerified=$true
 }
 $metadata=Get-Content (Join-Path $output 'resolve.log') -Raw|ConvertFrom-Json
 if(@($metadata.packages|Where-Object {$_.name -eq 'sqlx' -or $_.name.StartsWith('sqlx-')}).Count){throw 'Retired SQLx remains in dependency graph'}
 foreach($file in Get-ChildItem scripts -Filter '*.ps1' -File){
  $tokens=$null;$errors=$null
  [void][Management.Automation.Language.Parser]::ParseFile($file.FullName,[ref]$tokens,[ref]$errors)
  if($errors.Count){throw "PowerShell parse failed: $($file.Name)"}
 }
 if($FormatOwned){Phase formatOwned {rustfmt --edition 2024 --config skip_children=true @owned}}
 Phase fmt {cargo fmt --all -- --check}
 Phase schema {node scripts/check-integration-schema.cjs}
 Phase clippy {cargo clippy --offline --workspace --all-targets --locked -- -D warnings}
 Phase targeted {cargo test --offline --locked --test core_runtime --test inbox_http --test service_logging_cli --test role_registration_sqlite --test consumer_actions_sqlite}
 Phase workspace {cargo test --offline --workspace --locked}
 Phase build {cargo build --offline --locked -p ainbox}
 $result.status='passed-not-installed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{
 try{Invoke-AInboxPostCheckCleanup -Name choices-target}
 finally{
  foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
  Pop-Location;$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json');Write-Host "Evidence: $output"
 }
}
if($result.status -ne 'passed-not-installed'){exit 1}
