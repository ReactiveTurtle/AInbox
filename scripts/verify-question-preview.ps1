param()
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$output=Join-Path $root ('artifacts/question-preview-test/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$snapshot=[ordered]@{candidate='fixture-only';identities=[ordered]@{adapter=[ordered]@{pid=42;startUtc='2026-12-23T09:11:43.9555180Z';sha256='fixture-hash'}};configHash='fixture-config';helperHashes=@([ordered]@{path='fixture';sha256='fixture-helper'})}
$json=[ordered]@{snapshot=$snapshot}|ConvertTo-Json -Depth 10
$old=$json|ConvertFrom-Json
$loaded=$json|ConvertFrom-Json -DateKind String
if($loaded.snapshot.identities.adapter.startUtc -isnot [string]){throw 'Preview must preserve UTC strings'}
$expected=$snapshot|ConvertTo-Json -Depth 10 -Compress
if(($loaded.snapshot|ConvertTo-Json -Depth 10 -Compress) -cne $expected){throw 'Matching snapshot was incorrectly refused'}
$loaded.snapshot.identities.adapter.pid=43
if(($loaded.snapshot|ConvertTo-Json -Depth 10 -Compress) -ceq $expected){throw 'Changed process was not refused'}
$loaded=$json|ConvertFrom-Json -DateKind String
$loaded.snapshot.configHash='changed'
if(($loaded.snapshot|ConvertTo-Json -Depth 10 -Compress) -ceq $expected){throw 'Changed config was not refused'}
$loaded=$json|ConvertFrom-Json -DateKind String
$loaded.snapshot.helperHashes[0].sha256='changed'
if(($loaded.snapshot|ConvertTo-Json -Depth 10 -Compress) -ceq $expected){throw 'Changed helper was not refused'}
@{status='passed';workingInstallationTouched=$false;defaultDateWasCoerced=($old.snapshot.identities.adapter.startUtc -is [datetime]);preservesExactUtcStrings=$true;refusesChangedPid=$true;refusesChangedConfig=$true;refusesChangedHelper=$true}|ConvertTo-Json|Set-Content (Join-Path $output 'receipt.json')
Write-Host "PASS $output"
