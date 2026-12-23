param([Parameter(Mandatory=$true)][string]$PlaywrightModule, [switch]$FormatTest)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
. (Join-Path $PSScriptRoot 'owner-auth-verification-inputs.ps1')
$output=Join-Path $root ('artifacts/owner-auth/ITR092-direct-runtime/'+[Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_OWNER_RUNTIME_OUTPUT','AINBOX_OWNER_RUNTIME_UI','AINBOX_OWNER_RUNTIME_PLAYWRIGHT','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;cwd=$root;started=[datetimeoffset]::UtcNow.ToString('o');phases=@();cleanup='not-started';productionEdits=$false;modelCalls=0}
function Invoke-Phase([string]$Name,[scriptblock]$Command){
    & $Command *> (Join-Path $output ($Name+'.log'))
    $code=$LASTEXITCODE
    $result.phases+=@{name=$Name;command=$Command.ToString().Trim();cwd=(Get-Location).Path;exit=$code}
    Write-Host "$Name exit=$code"
    if($code -ne 0){throw "$Name failed ($code); see $output/$Name.log"}
}
Push-Location $root
try {
    $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target'
    $env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
    $env:AINBOX_OWNER_RUNTIME_OUTPUT=$output
    $handoff='artifacts/owner-auth/ITR091-direct-registration/handoff'
    $env:AINBOX_OWNER_RUNTIME_UI=Join-Path $root "$handoff/ui"
    $env:AINBOX_OWNER_RUNTIME_PLAYWRIGHT=(Resolve-Path -LiteralPath $PlaywrightModule).Path
    $env:AINBOX_TEST_DATABASE_URL=$null
    $env:AINBOX_ALLOW_COMPLETION_MODEL_CALLS=$null
    $production=@(Get-ChildItem src,web/src,migrations -Recurse -File | Get-FileHash -Algorithm SHA256 | Select-Object Path,Hash)
    $production+=@(Get-FileHash Cargo.toml,Cargo.lock -Algorithm SHA256 | Select-Object Path,Hash)
    $production | ConvertTo-Json | Set-Content (Join-Path $output 'source-before.json')
    foreach($entry in (Get-Content "$handoff/ui-source-manifest.json" -Raw | ConvertFrom-Json)){
        if((Get-FileHash $entry.path -Algorithm SHA256).Hash -ne $entry.sha256){throw "UI input differs from retained ITR091 build: $($entry.path)"}
    }
    $nativeInputs=@(Get-AInboxOwnerNativeInputs $root $handoff)
    $nativeInputs | ConvertTo-Json | Set-Content (Join-Path $output 'native-source-manifest.current.json')
    foreach($entry in (Get-Content "$handoff/ui-manifest.json" -Raw | ConvertFrom-Json)){
        if((Get-FileHash (Join-Path $env:AINBOX_OWNER_RUNTIME_UI $entry.path) -Algorithm SHA256).Hash -ne $entry.sha256){throw 'Retained UI asset hash differs'}
    }
    $result.uiProvenance='ITR091 UI assets/source unchanged; native manifest permits ONLY verified R024-migration-count-correction; current native manifest retained; actual copied exe hashed after compile; no Angular rebuild/install'
    $result.handoff=$handoff
    $files=@('tests/owner_auth_runtime.rs','scripts/check-owner-auth-runtime.cjs','scripts/verify-owner-auth-runtime.ps1','scripts/owner-auth-verification-inputs.ps1')
    if($FormatTest){Invoke-Phase formatTest {rustfmt --edition 2024 --config skip_children=true tests/owner_auth_runtime.rs}}
    [void][IO.Directory]::CreateDirectory((Join-Path $output 'final'))
    $tests=@($files | ForEach-Object {
        $dest=Join-Path (Join-Path $output 'final') $_
        [void][IO.Directory]::CreateDirectory((Split-Path -Parent $dest))
        Copy-Item -LiteralPath $_ -Destination $dest
        @{path=$_;sha256=(Get-FileHash $_ -Algorithm SHA256).Hash;baseline='artifacts/owner-auth/ITR092-direct-runtime/baseline';originalBaseline='absent; artifacts/owner-auth/ITR090-runtime/baseline/new-files.json'}
    })
    $tests | ConvertTo-Json | Set-Content (Join-Path $output 'test-manifest.json')
    Invoke-Phase testDiff {node -e 'const fs=require("node:fs"),cp=require("node:child_process"),path=require("node:path"); const [out,...files]=process.argv.slice(1);for(const [name,base] of [["tests-only.diff","NUL"],["read-runtime.diff","artifacts/owner-auth/ITR094-owner-read-runtime/baseline"]]){const chunks=files.map(f=>{const before=base==="NUL"?base:path.join(base,f);try{return cp.execFileSync("git",["diff","--no-index","--binary","--",fs.existsSync(before)?before:"NUL",f]);}catch(e){if(e.status!==1)throw e;return e.stdout;}});fs.writeFileSync(path.join(out,name),Buffer.concat(chunks));}' $output @files}
    Invoke-Phase syntax {node --check scripts/check-owner-auth-runtime.cjs}
    Invoke-Phase testFmt {rustfmt --edition 2024 --check --config skip_children=true tests/owner_auth_runtime.rs}
    Invoke-Phase runtime {cargo test --offline --locked --test owner_auth_runtime actual_owner_registration_login_and_restart -- --ignored --exact --nocapture}
    $result.status='passed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    try {
        if($production){
            $changed=@($production | Where-Object {(Get-FileHash -LiteralPath $_.Path -Algorithm SHA256).Hash -ne $_.Hash})
            $result.productionStable=($changed.Count -eq 0)
            if($changed.Count){$result.status='failed';$result.error='Production input changed during test';$changed | ConvertTo-Json | Set-Content (Join-Path $output 'unstable-source.json')}
        }
        if($tests){
            $result.testsStable=(@($tests | Where-Object {(Get-FileHash $_.path -Algorithm SHA256).Hash -ne $_.sha256}).Count -eq 0)
            if(-not $result.testsStable){$result.status='failed';$result.error='Test input changed during execution'}
        }
        try {
            $result.cleanup='running'
            Invoke-AInboxPostCheckCleanup -Name choices-target *>&1 | ForEach-Object {
                $_ | Out-String | Add-Content (Join-Path $output 'cleanup.log')
                if($_ -is [System.Management.Automation.WarningRecord]){$result.cleanup='deferred'}
                Write-Host $_
            }
            if($result.cleanup -eq 'running'){$result.cleanup='completed'}
        }catch{$result.cleanup='failed';$result.cleanupError=$_.Exception.Message;$result.status='failed'}
    } finally {
        try {foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])};Pop-Location}
        finally {
            $result.finished=[datetimeoffset]::UtcNow.ToString('o')
            $result | ConvertTo-Json -Depth 7 | Set-Content (Join-Path $output 'receipt.json')
            Write-Host "Evidence: $output"
        }
    }
}
if($result.status -ne 'passed'){exit 1}
exit 0
