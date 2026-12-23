$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$output=Join-Path $root ('artifacts/question-publication/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$result=[ordered]@{status='failed';phases=@();nativeCalls=0;modelCalls=0;realTelegramCalls=0;installed=$false;activated=$false;session=$env:BOY_SCOUT_VERIFY_SESSION}
function Phase([string]$Name,[scriptblock]$Action){& $Action *> (Join-Path $output ($Name+'.log'));$code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code};Write-Host "$Name exit=$code";if($code -ne 0){throw "$Name failed"}}
Push-Location $root
try{
    $files=@(Get-ChildItem integrations/opencode/src,integrations/opencode/tests -File -Recurse|Where-Object {$_.Extension -in @('.mjs','.tsx','.json')}|ForEach-Object {[IO.Path]::GetRelativePath($root,$_.FullName).Replace('\','/')})
    $files+=@('integrations/opencode/package.json','integrations/opencode/package-lock.json','scripts/verify-question-publication.ps1')
    $result.inputHashes=@($files|Sort-Object -Unique|ForEach-Object {@{path=$_;sha256=(Get-FileHash -LiteralPath $_).Hash}})
    Phase bridgeSyntax {node --check integrations/opencode/src/question-bridge.mjs}
    Phase testSyntax {node --check integrations/opencode/tests/question-bridge.test.mjs}
    Phase targeted {node --test integrations/opencode/tests/question-bridge.test.mjs integrations/opencode/tests/question-normalizer.test.mjs}
    Phase fullNode {npm.cmd --prefix integrations/opencode test}
    foreach($input in $result.inputHashes){if((Get-FileHash -LiteralPath $input.path).Hash -ne $input.sha256){throw 'Question publication input changed during verification'}}
    $result.status='passed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{Pop-Location;$result.finished=[datetimeoffset]::UtcNow.ToString('o');$result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $output 'receipt.json');Write-Host "Evidence: $output"}
if($result.status -ne 'passed'){exit 1}
