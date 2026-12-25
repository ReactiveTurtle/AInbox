param([switch]$VerifyExisting)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$name='r030-completion-popups-20261224'
$plugin=Join-Path $root ('artifacts/opencode-staging/'+$name)
$old=Join-Path $root 'artifacts/opencode-staging/r029-question-feedback-20261224'
if((Test-Path -LiteralPath $plugin) -and -not $VerifyExisting){throw 'Candidate already exists; use VerifyExisting to recheck without overwrite'}
if($VerifyExisting -and -not (Test-Path -LiteralPath $plugin -PathType Container)){throw 'Existing candidate missing'}
$output=Join-Path $root ('artifacts/completion-popup-candidate/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$result=[ordered]@{status='failed';plugin=$plugin;phases=@();hashes=@();changedFiles=@();installed=$false;modelCalls=0;realTelegramCalls=0;workingConfigChanged=$false}
function Phase([string]$PhaseName,[scriptblock]$action){
 & $action *> (Join-Path $output ($PhaseName+'.log'))
 $code=$LASTEXITCODE;$result.phases+=@{name=$PhaseName;exit=$code};Write-Host "$PhaseName exit=$code"
 if($code -ne 0){throw "$PhaseName failed"}
}
Push-Location $root
try{
 $tokens=$null;$errors=$null
 [void][Management.Automation.Language.Parser]::ParseFile((Join-Path $root 'scripts/check-watch-hover-window.ps1'),[ref]$tokens,[ref]$errors)
 if($errors.Count){throw 'Window automation parse failed'}
 Phase node {npm.cmd --prefix integrations/opencode test}
 if(-not $VerifyExisting){Phase stage {& ./scripts/stage-opencode-plugin.ps1 -Name $name}}
 $result.reusedExistingPackage=$VerifyExisting.IsPresent
 $result.hashes=@(Get-ChildItem -LiteralPath $plugin -File -Recurse|ForEach-Object {@{path=[IO.Path]::GetRelativePath($plugin,$_.FullName);sha256=(Get-FileHash -LiteralPath $_.FullName).Hash}})
 $oldFiles=@(Get-ChildItem -LiteralPath $old -File -Recurse|ForEach-Object {[IO.Path]::GetRelativePath($old,$_.FullName)}|Sort-Object)
 if(Compare-Object @($result.hashes.path|Sort-Object) $oldFiles){throw 'Package file list changed'}
 $changed=@($result.hashes|Where-Object {$_.sha256 -cne (Get-FileHash -LiteralPath (Join-Path $old $_.path)).Hash})
 if((($changed.path|Sort-Object) -join ',') -cne 'src\tui.tsx,src\watch-menu.mjs'){throw 'Package differs outside the two completion UI files'}
 $result.changedFiles=@($changed.path)
 foreach($file in $result.hashes|Where-Object {$_.path.StartsWith('src\')}){
  if((Get-FileHash -LiteralPath (Join-Path $root ('integrations/opencode/'+$file.path))).Hash -cne $file.sha256){throw 'Staged/source mismatch'}
 }
 Phase loader {& ./scripts/verify-opencode-plugin.ps1 -StagedName $name}
 $binary=(Get-Command opencode -CommandType Application|Select-Object -First 1).Source
 Phase nativePopups {node scripts/check-watch-hover.mjs $binary --completion-popups --package-root $plugin}
 foreach($file in $result.hashes){if((Get-FileHash -LiteralPath (Join-Path $plugin $file.path)).Hash -cne $file.sha256){throw 'Frozen package changed during verification'}}
 $result.status='prepared-not-installed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{Pop-Location;$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json');Write-Host "Evidence: $output"}
if($result.status -ne 'prepared-not-installed'){throw 'Completion popup candidate verification failed'}
