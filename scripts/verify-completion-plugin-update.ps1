param([Parameter(Mandatory=$true)][string]$PluginName)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$output=Join-Path $root ('artifacts/completion-plugin-update/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$inputs=@(Get-ChildItem (Join-Path $root 'integrations/opencode/src'),(Join-Path $root 'integrations/opencode/tests'),(Join-Path $root 'integrations/opencode/scripts') -Recurse -File|ForEach-Object {[IO.Path]::GetRelativePath($root,$_.FullName)})
$inputs+=@('integrations/opencode/package.json','integrations/opencode/package-lock.json','scripts/check-completion-listener-upgrade.mjs','scripts/stage-opencode-plugin.ps1','scripts/verify-completion-plugin-update.ps1')
$result=[ordered]@{status='failed';installed=$false;modelCalls=0;workingConfigTouched=$false;phases=@();inputHashes=@();plugin=$null;pluginHashes=@()}
function Phase([string]$Name,[scriptblock]$Command){& $Command *> (Join-Path $output ($Name+'.log'));$code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code};Write-Host "$Name exit=$code";if($code -ne 0){throw "$Name failed"}}
Push-Location $root
try {
 $result.inputHashes=@($inputs|ForEach-Object {@{path=$_;sha256=(Get-FileHash -LiteralPath $_).Hash}})
 Phase node {npm.cmd --prefix integrations/opencode test}
 Phase legacy {node scripts/check-completion-listener-upgrade.mjs artifacts/opencode-staging/r020-initdiag-20261222}
 Phase stage {& ./scripts/stage-opencode-plugin.ps1 -Name $PluginName}
 $result.plugin=Join-Path $root ('artifacts/opencode-staging/'+$PluginName)
 Phase nativeLoader {node integrations/opencode/scripts/verify-loader.mjs 'C:/Users/denis.aktuganov/.opencode/bin/opencode.exe' $PluginName}
 foreach($input in $result.inputHashes){if((Get-FileHash $input.path).Hash -ne $input.sha256){throw 'Verified plugin input changed'}}
 $result.pluginHashes=@(Get-ChildItem $result.plugin -Recurse -File|ForEach-Object {@{path=[IO.Path]::GetRelativePath($result.plugin,$_.FullName);sha256=(Get-FileHash -LiteralPath $_.FullName).Hash}})
 $result.status='verified-not-installed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{Pop-Location;$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json');Write-Host "Plugin verification: $output"}
if($result.status -ne 'verified-not-installed'){exit 1}
