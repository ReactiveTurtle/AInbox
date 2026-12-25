param([string]$OutputDirectory)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$verifier=Join-Path $PSScriptRoot 'verify-rust-quality.ps1'
$testPath=$PSCommandPath
if(-not $OutputDirectory){$OutputDirectory=Join-Path $root ('artifacts/quality-environment/'+[guid]::NewGuid().ToString('N'))}
$evidenceDirectory=[IO.Path]::GetFullPath($OutputDirectory)
if(Test-Path -LiteralPath $evidenceDirectory){throw 'Focused regression requires a fresh evidence directory'}
[void][IO.Directory]::CreateDirectory($evidenceDirectory)

# Parse real production blocks. No verifier entrypoint, Cargo, cache helper or
# bootstrap is executed. Only the cleanup operation itself is a focused fake.
function Parse-Script([string]$Path){
 $tokens=$null;$errors=$null
 $parsed=[Management.Automation.Language.Parser]::ParseFile($Path,[ref]$tokens,[ref]$errors)
 if($errors.Count -ne 0){throw "PowerShell syntax errors in $([IO.Path]::GetFileName($Path))"}
 return $parsed
}
$ast=Parse-Script $verifier
$null=Parse-Script $testPath
$assignments=@($ast.EndBlock.Statements|Where-Object {$_ -is [Management.Automation.Language.AssignmentStatementAst] -and $_.Left.VariablePath.UserPath -eq 'saved'})
$captureLoops=@($ast.EndBlock.Statements|Where-Object {$_ -is [Management.Automation.Language.ForEachStatementAst] -and $_.Body.Extent.Text.Contains('$saved[$name]=')})
$tries=@($ast.EndBlock.Statements|Where-Object {$_ -is [Management.Automation.Language.TryStatementAst]})
if($assignments.Count -ne 1 -or $captureLoops.Count -ne 1 -or $tries.Count -ne 1){throw 'Production capture/try shape changed; review focused extraction'}
$gateTry=$tries[0]
$cleanupTries=@($gateTry.Finally.Statements|Where-Object {$_ -is [Management.Automation.Language.TryStatementAst]})
if($cleanupTries.Count -ne 1 -or $gateTry.CatchClauses.Count -ne 1){throw 'Production cleanup/catch shape changed'}
$restoreLoops=@($cleanupTries[0].Finally.Statements|Where-Object {$_ -is [Management.Automation.Language.ForEachStatementAst] -and $_.Condition.Extent.Text -eq '$saved.Keys'})
if($restoreLoops.Count -ne 1){throw 'Production finally restoration shape changed'}
$names=@($captureLoops[0].Condition.FindAll({param($n) $n -is [Management.Automation.Language.StringConstantExpressionAst]},$true)|ForEach-Object {$_.Value})
$expectedNames=@('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','CLIPPY_CONF_DIR','CARGO_INCREMENTAL','CARGO_PROFILE_DEV_DEBUG','CARGO_PROFILE_TEST_DEBUG')
if(($names -join '|') -cne ($expectedNames -join '|')){throw 'Expected all eight production-managed names exactly'}
$mutationParts=@()
$foundContinuation=$false
foreach($statement in $gateTry.Body.Statements){
 if($statement -is [Management.Automation.Language.IfStatementAst] -and $statement.Extent.Text -match '^if\s*\(\$ContinueVerifiedRun\)'){$foundContinuation=$true;break}
 $mutationParts+=$statement.Extent.Text
}
if(-not $foundContinuation -or $mutationParts.Count -ne 6){throw 'Production setup boundary changed; no build statements may be extracted'}
$captureText=$assignments[0].Extent.Text+"`n"+$captureLoops[0].Extent.Text
$mutationText=$mutationParts -join "`n"
$restoreText=$restoreLoops[0].Extent.Text
$finallyText=$gateTry.Finally.Extent.Text
$captureBlock=[scriptblock]::Create($captureText)
$restoreBlock=[scriptblock]::Create($restoreText)
foreach($block in @(@('capture',$captureText),@('mutation',$mutationText),@('restore',$restoreText),@('finally',$finallyText))){
 Set-Content -LiteralPath (Join-Path $evidenceDirectory ($block[0]+'.ps1')) -Value $block[1]
}
$sourceHashes=@(foreach($file in @($verifier,$testPath)){@{path=$file;sha256=(Get-FileHash -LiteralPath $file).Hash}})

function Read-ManagedEnvironment {
 $values=@{};$present=@{};$process=[Environment]::GetEnvironmentVariables()
 foreach($name in $names){$present[$name]=$process.Contains($name);$values[$name]=[Environment]::GetEnvironmentVariable($name)}
 return @{values=$values;present=$present}
}
function Assert-Environment([hashtable]$Expected,[string]$Context){
 $actual=Read-ManagedEnvironment
 foreach($name in $names){
  if($actual.present[$name] -ne $Expected.present[$name]){throw "$Context presence mismatch: $name"}
  if(-not [Object]::Equals($actual.values[$name],$Expected.values[$name])){throw "$Context exact-value mismatch: $name"}
 }
}
function Assert-CompactDuringCleanup {
 $expected=@{values=@{};present=@{}}
 foreach($name in $names){$expected.present[$name]=$false;$expected.values[$name]=$null}
 foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR')){$expected.present[$name]=$true;$expected.values[$name]=Join-Path $root 'artifacts/choices-target'}
 foreach($name in @('CARGO_INCREMENTAL','CARGO_PROFILE_DEV_DEBUG','CARGO_PROFILE_TEST_DEBUG')){$expected.present[$name]=$true;$expected.values[$name]=if($name -eq 'CARGO_INCREMENTAL'){'0'}else{'1'}}
 Assert-Environment $expected 'during-cleanup'
}

# Replace only phase work, not the real capture, setup, catch or nested finally.
$caseBody=$mutationText+@'

$events.Add('phase')
if($failureKind -in @('phase','phase-and-cleanup')){throw 'fixture phase failure'}
$result.status='passed-not-installed'
'@
$caseRunner=[scriptblock]::Create($captureText+"`ntry {`n"+$caseBody+"`n}"+$gateTry.CatchClauses[0].Extent.Text+"`nfinally"+$finallyText)
function Test-Case([string]$InitialKind,[string]$FailureKind){
 $expected=@{values=@{};present=@{}}
 $canaries=@()
 foreach($name in $names){
  switch($InitialKind){
   absent {[Environment]::SetEnvironmentVariable($name,[NullString]::Value);$value=$null;$present=$false}
   empty {[Environment]::SetEnvironmentVariable($name,'');$value='';$present=$true}
   unicode {$value=(' R05712E/{0} = точное 日本語 🧪 ; / end ' -f $name);[Environment]::SetEnvironmentVariable($name,$value);$present=$true;$canaries+=$value}
   default {throw 'Unexpected initial-state fixture'}
  }
  $expected.values[$name]=$value;$expected.present[$name]=$present
 }
 Assert-Environment $expected 'initial'
 $output=Join-Path $evidenceDirectory ($InitialKind+'-'+$FailureKind)
 [void][IO.Directory]::CreateDirectory($output)
 $CompactDebug=$true
 $events=[Collections.Generic.List[string]]::new()
 $result=[ordered]@{status='failed';cleanup='not-started';phases=@();installed=$false;workingRestarts=0;botCalls=0;modelCalls=0}
 function Invoke-AInboxPostCheckCleanup([string]$Name){
  if($Name -cne 'choices-target'){throw 'Unexpected cleanup capability'}
  Assert-CompactDuringCleanup
  $events.Add('cleanup')
  if($failureKind -in @('cleanup','phase-and-cleanup')){throw 'fixture cleanup failure'}
 }
 Push-Location $root
 $streams=@(. $caseRunner *>&1)
 Assert-Environment $expected 'restored'
 if(($events -join '|') -cne 'phase|cleanup'){throw 'Phase/cleanup path was not actually executed'}
 $receipt=Get-Content -LiteralPath (Join-Path $output 'receipt.json') -Raw|ConvertFrom-Json
 $shouldFail=$FailureKind -ne 'success'
 if($receipt.status -cne $(if($shouldFail){'failed'}else{'passed-not-installed'})){throw 'Production failure status changed'}
 $expectedCleanup=if($FailureKind -in @('cleanup','phase-and-cleanup')){'failed'}else{'completed'}
 if($receipt.cleanup -cne $expectedCleanup){throw 'Production cleanup status changed'}
 if($FailureKind -in @('phase','phase-and-cleanup')){
  if($receipt.error -cne 'fixture phase failure'){throw 'Original phase failure was lost'}
 }elseif($receipt.error){throw 'Unexpected production phase error'}
 if($FailureKind -in @('cleanup','phase-and-cleanup')){
  if($receipt.cleanupError -cne 'fixture cleanup failure'){throw 'Original cleanup failure was lost'}
 }elseif($receipt.cleanupError){throw 'Unexpected production cleanup error'}
 $capturedText=($streams|Out-String)+(Get-Content -LiteralPath (Join-Path $output 'receipt.json') -Raw)
 foreach($canary in $canaries){if($capturedText.Contains($canary)){throw 'Fixture value was exposed in output/receipt'}}
 return @{initial=$InitialKind;path=$FailureKind;namesChecked=$names.Count;presenceEqual=$true;exactValueEqual=$true;compactThroughCleanup=$true;noValuesLogged=$true;phaseErrorPreserved=($FailureKind -in @('phase','phase-and-cleanup'));cleanupErrorPreserved=($FailureKind -in @('cleanup','phase-and-cleanup'))}
}

$original=Read-ManagedEnvironment
$cases=@()
$summary=[ordered]@{status='failed';scope='real production capture/setup/catch/nested finally; fake phase work and cleanup I/O only; no Cargo/build';session=$env:BOY_SCOUT_VERIFY_SESSION;cwd=(Get-Location).Path;powershell=$PSVersionTable.PSVersion.ToString();framework=[System.Runtime.InteropServices.RuntimeInformation]::FrameworkDescription;sourceHashes=$sourceHashes;cases=@();outerEnvironmentRestored=$false}
try {
 foreach($initial in @('absent','empty','unicode')){
  foreach($failureKind in @('success','phase','cleanup','phase-and-cleanup')){$cases+=Test-Case $initial $failureKind}
 }
 foreach($file in $sourceHashes){if((Get-FileHash -LiteralPath $file.path).Hash -cne $file.sha256){throw 'Focused regression source changed during execution'}}
 $summary.status='passed-no-build'
}catch{
 $summary.error=$_.Exception.Message
 throw
}finally{
 try {
  $saved=$original.values
  . $restoreBlock
  Assert-Environment $original 'outer-process'
  $summary.outerEnvironmentRestored=$true
 }catch{
  $summary.status='failed';$summary.restoreError=$_.Exception.Message
  throw
 }finally{
  $summary.cases=$cases
  $summary.extractedHashes=@(Get-ChildItem -LiteralPath $evidenceDirectory -Filter *.ps1|ForEach-Object {@{path=$_.Name;sha256=(Get-FileHash -LiteralPath $_.FullName).Hash}})
  $summary|ConvertTo-Json -Depth 8|Set-Content -LiteralPath (Join-Path $evidenceDirectory 'receipt.json')
 }
}
Write-Host "Verifier environment: $($cases.Count) cases / $($cases.Count*$names.Count) managed-name restorations passed; presence and exact values; no Cargo/build. Evidence: $evidenceDirectory"
$global:LASTEXITCODE=0
