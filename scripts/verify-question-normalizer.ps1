$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$out=Join-Path $root ('artifacts/question-normalizer/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($out)
$result=[ordered]@{status='failed';phases=@();nativeCalls=0;modelCalls=0;installed=$false;activated=$false}
Push-Location $root
try {
    $files=@('integrations/opencode/src/question-normalizer.mjs','integrations/opencode/tests/question-normalizer.test.mjs','integrations/opencode/src/index.mjs','integrations/opencode/src/completion-source.mjs','integrations/opencode/src/completion-bridge.mjs','integrations/opencode/src/provider-http.mjs','integrations/opencode/package.json')
    $result.inputHashes=@($files|ForEach-Object {@{path=$_;sha256=(Get-FileHash $_).Hash}})
    node --check integrations/opencode/src/question-normalizer.mjs
    if($LASTEXITCODE -ne 0){throw 'Normalizer syntax failed'}
    node --check integrations/opencode/tests/question-normalizer.test.mjs
    if($LASTEXITCODE -ne 0){throw 'Test syntax failed'}
    node --test integrations/opencode/tests/question-normalizer.test.mjs *> (Join-Path $out 'targeted.log')
    $code=$LASTEXITCODE
    $result.phases+=@{name='targeted';exit=$code}
    Write-Host "targeted exit=$code"
    if($code -ne 0){throw 'Question normalizer tests failed'}
    npm.cmd --prefix integrations/opencode test *> (Join-Path $out 'full-node.log')
    $full=$LASTEXITCODE
    $result.phases+=@{name='full-node';exit=$full}
    Write-Host "full-node exit=$full"
    foreach($input in $result.inputHashes){if((Get-FileHash $input.path).Hash -ne $input.sha256){throw 'Normalizer inputs changed during verification'}}
    $result.status=if($full -eq 0){'passed'}else{'targeted-passed-full-suite-failed'}
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    Pop-Location
    $result.at=[datetimeoffset]::UtcNow.ToString('o')
    $result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $out 'receipt.json')
    Write-Host "Evidence: $out"
}
if($result.status -ne 'passed'){exit 1}
