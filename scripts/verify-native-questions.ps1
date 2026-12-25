param([switch]$Publication,[switch]$Callback)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$output=Join-Path $root ('artifacts/native-questions/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$inputs=@(Get-ChildItem (Join-Path $root 'integrations/opencode/src'),(Join-Path $root 'integrations/opencode/tests') -Recurse -File|ForEach-Object {[IO.Path]::GetRelativePath($root,$_.FullName)})
$inputs+=@('integrations/opencode/package.json','integrations/opencode/package-lock.json',
 'scripts/probe-opencode-question-api.mjs','scripts/verify-native-questions.ps1','scripts/stage-opencode-plugin.ps1',
 'scripts/check-integration-policy-core.cjs')
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;workingInstallationChanged=$false;
 modelCalls=0;realTelegramCalls=0;realCoreCalls=0;nativeEvidence=$null;phases=@();inputHashes=@()}
function Phase([string]$Name,[scriptblock]$Command){
 & $Command *> (Join-Path $output ($Name+'.log'))
 $code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code}
 Write-Host "$Name exit=$code"
 if($code -ne 0){throw "$Name failed"}
}
Push-Location $root
try {
 $result.inputHashes=@($inputs|ForEach-Object {@{path=$_;sha256=(Get-FileHash -LiteralPath $_).Hash}})
 Phase syntax {node --check scripts/probe-opencode-question-api.mjs}
 Phase plugin {npm.cmd --prefix integrations/opencode test}
 $binary=(Get-Command opencode -CommandType Application|Select-Object -First 1).Source
 $nativeMode=if($Callback){'--question-callback'}elseif($Publication){'--source-questions'}else{'--bound-client'}
 Phase native {node scripts/probe-opencode-question-api.mjs $binary $nativeMode}
 $line=Get-Content (Join-Path $output 'native.log')|Where-Object {$_ -match '^passed: (.+receipt\.json)$'}|Select-Object -Last 1
 if(-not $line -or $line -notmatch '^passed: (.+receipt\.json)$'){throw 'Native proof path missing'}
 $result.nativeEvidence=$Matches[1]
 $proof=Get-Content -LiteralPath $result.nativeEvidence -Raw|ConvertFrom-Json
 $expectedMode=if($Callback){'question-callback'}elseif($Publication){'source-questions'}else{'bound-client'}
 if($proof.status -ne 'passed' -or $proof.mode -ne $expectedMode -or $proof.sessionsCreated -ne $proof.sessionsRemoved -or
    -not $proof.boundClient.exactChildAnswer -or $proof.modelCalls -ne 0 -or $proof.workingConfigChanged){throw 'Native proof incomplete'}
 if(($Publication -or $Callback) -and (-not $proof.runtimePublication.allThreeTerminalInCoreFixture -or -not $proof.runtimePublication.completionOff -or -not $proof.runtimePublication.childCompletionOff)){throw 'Runtime publication proof incomplete'}
 if($Callback -and (-not $proof.nativeCallback.exactRootAndChildAnswers -or -not $proof.nativeCallback.repeatedDispatchAcceptedWithoutReapply)){throw 'Runtime callback proof incomplete'}
 foreach($input in $result.inputHashes){if((Get-FileHash -LiteralPath $input.path).Hash -ne $input.sha256){throw 'Verified input changed'}}
 $result.status='passed-not-installed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{Pop-Location;$result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $output 'receipt.json');Write-Host "Evidence: $output"}
if($result.status -ne 'passed-not-installed'){exit 1}
