param([ValidateSet('Faults','Quality')][string]$Stage='Faults', [string]$PlaywrightModule, [switch]$ResumeQuality)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
. (Join-Path $PSScriptRoot 'owner-auth-verification-inputs.ps1')
$output=Join-Path $root ('artifacts/owner-auth/ITR093-auth-faults/'+[Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$result=[ordered]@{status='failed';stage=$Stage;session=$env:BOY_SCOUT_VERIFY_SESSION;cwd=$root;started=[datetimeoffset]::UtcNow.ToString('o');phases=@();cleanup='not-started';workingInstallTouched=$false;modelCalls=0;postgresOptIn=$false}
$saved=@{}
$cleared=@('AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_DATABASE_URL','AINBOX_DIAGNOSTICS_DATABASE_URL','AINBOX_TEST_OPENCODE_URL','AINBOX_TEST_OPENCODE_SESSION','AINBOX_OPENCODE_PASSWORD','AINBOX_NATIVE_FIXTURE_URL','AINBOX_NATIVE_FIXTURE_PASSWORD','AINBOX_TODOGRAPH_SOURCE','AINBOX_BROWSER_PLAYWRIGHT','AINBOX_VK_BROWSER_PLAYWRIGHT')
foreach($name in (@('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR')+$cleared)){$saved[$name]=@{present=(Test-Path -LiteralPath "Env:$name");value=[Environment]::GetEnvironmentVariable($name,'Process')}}
function Phase([string]$Name,[scriptblock]$Command,[switch]$Diagnostic){
    & $Command *> (Join-Path $output ($Name+'.log'))
    $code=$LASTEXITCODE
    $result.phases+=@{name=$Name;command=$Command.ToString().Trim();cwd=(Get-Location).Path;exit=$code}
    Write-Host "$Name exit=$code"
    if($code -ne 0 -and -not $Diagnostic){throw "$Name failed ($code); see $output/$Name.log"}
}
Push-Location $root
try {
    $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target'
    $env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
    foreach($name in $cleared){if(Test-Path -LiteralPath "Env:$name"){Remove-Item -LiteralPath "Env:$name"}}
    Phase optInEnvironment {node -e 'const names=process.argv.slice(1); const presence=names.map(name=>({name,present:Object.hasOwn(process.env,name)})); console.log(JSON.stringify(presence)); if(presence.some(entry=>entry.present))process.exitCode=1;' @cleared}
    $handoff='artifacts/owner-auth/ITR091-direct-registration/handoff'
    foreach($manifest in @('ui-source-manifest.json')){
        foreach($entry in (Get-Content "$handoff/$manifest" -Raw | ConvertFrom-Json)){
            if((Get-FileHash $entry.path -Algorithm SHA256).Hash -ne $entry.sha256){throw "Stable ITR091 input changed: $($entry.path)"}
        }
    }
    $nativeInputs=@(Get-AInboxOwnerNativeInputs $root $handoff)
    $nativeInputs | ConvertTo-Json | Set-Content (Join-Path $output 'native-source-manifest.current.json')
    $round2='artifacts/owner-auth/R024-migration-count-correction-round2'
    $round2Receipt=Get-Content "$round2/receipt.json" -Raw | ConvertFrom-Json
    $addedTest=Get-Content "$round2/added-test-input.json" -Raw | ConvertFrom-Json
    $testBefore='D0BCC44D6572FC4191B011BEEB5A686587E1E96400ABB1FC380BA056DDF7BCAA'
    $testAfter='D761628BB0E12AB7A9915BE2C6E663FCBA6CB558B16958AD977E3F46C399EDDB'
    if($round2Receipt.status -ne 'passed' -or $round2Receipt.testCount -ne 1 -or $round2Receipt.baselineSha256 -ne $testBefore -or $round2Receipt.finalSha256 -ne $testAfter){throw 'Round2 correction receipt mismatch'}
    if($addedTest.path -ne 'tests/integration_policy_sqlite.rs' -or $addedTest.baselineSha256 -ne $testBefore -or $addedTest.finalSha256 -ne $testAfter -or $addedTest.includedInItr091NativeManifest -ne $false){throw 'Round2 test-input metadata differs from exact approved delta'}
    if((Get-FileHash "$round2/baseline/tests/integration_policy_sqlite.rs" -Algorithm SHA256).Hash -ne $testBefore -or (Get-FileHash $addedTest.path -Algorithm SHA256).Hash -ne $testAfter){throw 'Round2 test baseline/current hash mismatch'}
    $result.addedTestInput=@{path=$addedTest.path;sha256=$testAfter;baselineSha256=$testBefore;correctionEvidence=$round2}
    $assets=Join-Path $root "$handoff/ui"
    foreach($entry in (Get-Content "$handoff/ui-manifest.json" -Raw | ConvertFrom-Json)){
        if((Get-FileHash (Join-Path $assets $entry.path) -Algorithm SHA256).Hash -ne $entry.sha256){throw 'ITR091 UI asset mismatch'}
    }
    $result.uiProvenance="$handoff UI source/assets unchanged; native manifest permits ONLY verified R024-migration-count-correction; current native manifest retained; no UI rebuild/install"
    $production=@(Get-ChildItem src,web/src,migrations,$assets -Recurse -File | Get-FileHash -Algorithm SHA256 | Select-Object Path,Hash)
    $production+=@(Get-ChildItem integrations/telegram/src,vendor/sqlx-core -Recurse -File | Get-FileHash -Algorithm SHA256 | Select-Object Path,Hash)
    $production+=@(Get-FileHash Cargo.toml,Cargo.lock,integrations/telegram/Cargo.toml -Algorithm SHA256 | Select-Object Path,Hash)
    $production+=@(Get-FileHash tests/integration_policy_sqlite.rs -Algorithm SHA256 | Select-Object Path,Hash)
    $production | ConvertTo-Json | Set-Content (Join-Path $output 'source-before.json')
    $files=@('tests/owner_auth_sqlite.rs','tests/owner_auth_runtime.rs','scripts/check-owner-auth-runtime.cjs','scripts/verify-owner-auth-runtime.ps1','scripts/check-owner-auth-faults.cjs','scripts/verify-owner-auth-final.ps1','scripts/owner-auth-verification-inputs.ps1','src/sqlite/tests.rs','tests/integration_policy_sqlite.rs')
    $tests=@($files | ForEach-Object {
        $dest=Join-Path (Join-Path $output 'final') $_
        [void][IO.Directory]::CreateDirectory((Split-Path -Parent $dest)); Copy-Item $_ $dest
        @{path=$_;sha256=(Get-FileHash $_ -Algorithm SHA256).Hash;originalBaseline=$(if($_ -eq 'src/sqlite/tests.rs'){'artifacts/owner-auth/ITR087-phaseA/handoff-20261221-a/baseline/src/sqlite/tests.rs'}elseif($_ -eq 'tests/integration_policy_sqlite.rs'){"$round2/baseline/tests/integration_policy_sqlite.rs"}else{'absent; B1 HTTP/T1/T2 baseline manifests'});qualityBaseline='artifacts/owner-auth/ITR094-owner-read-runtime/baseline/manifest.json'}
    })
    $tests | ConvertTo-Json | Set-Content (Join-Path $output 'test-manifest.json')
    Phase testDiff {node -e 'const fs=require("node:fs"),cp=require("node:child_process"),path=require("node:path");const [out,...files]=process.argv.slice(1);const diff=(a,b)=>{try{return cp.execFileSync("git",["diff","--no-index","--binary","--",a,b]);}catch(e){if(e.status!==1)throw e;return e.stdout;}};const baselines={"src/sqlite/tests.rs":"artifacts/owner-auth/ITR087-phaseA/handoff-20261221-a/baseline/src/sqlite/tests.rs","tests/integration_policy_sqlite.rs":"artifacts/owner-auth/R024-migration-count-correction-round2/baseline/tests/integration_policy_sqlite.rs"};fs.writeFileSync(path.join(out,"tests-only.diff"),Buffer.concat(files.map(f=>diff(baselines[f]||"NUL",f))));for(const [name,base] of [["quality-verifier.diff","artifacts/owner-auth/ITR094-owner-read-runtime/baseline/scripts/verify-owner-auth-final.ps1"],["round2-verifier.diff","artifacts/owner-auth/ITR094-owner-read-runtime/quality-round2-baseline/verify-owner-auth-final.ps1"]])fs.writeFileSync(path.join(out,name),diff(base,"scripts/verify-owner-auth-final.ps1"));' $output @files}
    if($Stage -eq 'Faults'){
        if(-not $PlaywrightModule){throw 'Fault stage requires PlaywrightModule'}
        Phase syntax {node --check scripts/check-owner-auth-faults.cjs}
        $module=(Resolve-Path -LiteralPath $PlaywrightModule).Path
        Phase faults {node scripts/check-owner-auth-faults.cjs $module $assets $output}
        $result.status='passed'
    }else{
        $result.priorRuntimeEvidence=@('artifacts/owner-auth/ITR092-direct-runtime/7f73901724a447ab8c79dee0f0bd9b7c/receipt.json','artifacts/owner-auth/ITR093-auth-faults/c6538f5a50d54bdbbec7f0bfb9924003/receipt.json')
        foreach($receipt in $result.priorRuntimeEvidence){if((Get-Content $receipt -Raw | ConvertFrom-Json).status -ne 'passed'){throw 'Required prior runtime evidence not passed'}}
        if($ResumeQuality){
            $previous='artifacts/owner-auth/ITR093-auth-faults/6fd49e3bbc2b45e1a10802b3419f324e/receipt.json'
            $prior=Get-Content $previous -Raw | ConvertFrom-Json
            foreach($entry in (Get-Content (Join-Path (Split-Path -Parent $previous) 'source-before.json') -Raw | ConvertFrom-Json)){
                $relative=[IO.Path]::GetRelativePath($root,$entry.Path).Replace('\','/')
                $expected=$entry.Hash
                if($relative -eq 'src/sqlite/tests.rs'){$expected=($nativeInputs | Where-Object {$_.path -eq 'src/sqlite/tests.rs'}).sha256}
                if((Get-FileHash $entry.Path -Algorithm SHA256).Hash -ne $expected){throw "Prior independent quality input changed: $relative"}
            }
            foreach($name in @('ownedFmt','uiFormat','schema','defaultGraph','defaultClippy')){
                $phase=@($prior.phases | Where-Object {$_.name -eq $name})
                if($phase.Count -ne 1 -or $phase[0].exit -ne 0){throw "Required prior quality phase not passed: $name"}
            }
            $known=@('src/postgres.rs','src/postgres/completion.rs','src/postgres/delivery.rs','src/postgres/screenshot_completion.rs','src/service/telegram.rs','src/service/telegram/anchored_screenshots.rs','src/service/telegram/screenshots.rs')
            if($prior.formatBaselineFiles.Count -ne 7 -or (Compare-Object @($prior.formatBaselineFiles | Sort-Object) @($known | Sort-Object))){throw 'Prior full-fmt baseline differs'}
            $result.resumedFrom=$previous
            $result.formatBaselineFiles=$prior.formatBaselineFiles
            $result.notRepeatedIndependentPhases=@('uiFormat','fullFmt','schema','defaultGraph')
            $formatBaseline=$true
            Phase changedTestFmt {rustfmt --edition 2024 --check --config skip_children=true tests/owner_auth_runtime.rs src/sqlite/tests.rs tests/integration_policy_sqlite.rs}
        }else{
        $ownedRust=@('tests/owner_auth_runtime.rs')
        foreach($manifest in @('artifacts/owner-auth/ITR087-phaseA/handoff-20261221-a/manifest.json','artifacts/owner-auth/ITR088-http/handoff/manifest.json','artifacts/owner-auth/ITR089-ui/handoff/manifest.json',"$handoff/manifest.json")){
            $ownedRust+=@(Get-Content $manifest -Raw | ConvertFrom-Json | Where-Object {$_.path.EndsWith('.rs') -and (Test-Path -LiteralPath $_.path)} | ForEach-Object {$_.path})
        }
        $ownedRust=@($ownedRust | Sort-Object -Unique)
        $result.ownedRust=$ownedRust
        Phase ownedFmt {rustfmt --edition 2024 --check --config skip_children=true @ownedRust}
        $ownedUi=@('web/src/app/owner-session-policy.ts','web/src/app/owner-session.ts','web/src/app/owner-auth.interceptor.ts','web/src/app/owner-login.ts','web/src/app/owner-login.html','web/src/app/app.ts','web/src/app/app.html','web/src/app/app.config.ts','web/src/app/consumer-access.ts')
        Phase uiFormat {& ./web/node_modules/.bin/prettier.cmd --check @ownedUi}
        Phase fullFmt {cargo fmt --all -- --check} -Diagnostic
        $formatBaseline=$result.phases[-1].exit -ne 0
        if($formatBaseline){
            $known=@('src/postgres.rs','src/postgres/completion.rs','src/postgres/delivery.rs','src/postgres/screenshot_completion.rs','src/service/telegram.rs','src/service/telegram/anchored_screenshots.rs','src/service/telegram/screenshots.rs')
            $actual=@(Get-Content (Join-Path $output 'fullFmt.log') | Select-String '^Diff in (.+):\d+:$' | ForEach-Object {
                $full=$_.Matches[0].Groups[1].Value
                if($full.StartsWith('\\?\')){$full=$full.Substring(4)}
                [IO.Path]::GetRelativePath($root,$full).Replace('\','/')
            } | Sort-Object -Unique)
            $result.formatBaselineFiles=$actual
            $result.formatBaselineProvenance='Existing scripts/verify-telegram-consumer.ps1:54-61; no unrelated formatting performed'
            if($actual.Count -eq 0 -or @($actual | Where-Object {$_ -notin $known}).Count){throw 'Full fmt failure differs from verified seven-file legacy baseline'}
        }
        Phase schema {node scripts/check-integration-schema.cjs}
        Phase defaultGraph {cargo tree --offline --locked --prefix none --format '{p}'}
        if(@(Get-Content (Join-Path $output 'defaultGraph.log') | Where-Object {$_ -match '^(sqlx(-\S+)?|parking_lot(_core)?)\s'}).Count){throw 'Unexpected legacy dependency in default SQLite graph'}
        }
        Phase defaultClippy {cargo clippy --offline --workspace --all-targets --locked -- -D warnings}
        Phase defaultTests {cargo test --offline --workspace --locked}
        Phase defaultBuild {cargo build --offline --locked}
        $candidate=Join-Path $output 'default-candidate'
        [void][IO.Directory]::CreateDirectory($candidate)
        $candidateFiles=@(foreach($leaf in @('ainbox.exe','ainbox.pdb')){
            $source=Join-Path $env:CARGO_TARGET_DIR "debug/$leaf"
            $hash=(Get-FileHash $source -Algorithm SHA256).Hash
            Copy-Item $source (Join-Path $candidate $leaf)
            if((Get-FileHash (Join-Path $candidate $leaf) -Algorithm SHA256).Hash -ne $hash -or (Get-FileHash $source -Algorithm SHA256).Hash -ne $hash){throw 'Default candidate changed during preservation'}
            @{path=$leaf;sha256=$hash;bytes=(Get-Item (Join-Path $candidate $leaf)).Length}
        })
        Copy-Item $assets (Join-Path $candidate 'ui') -Recurse
        foreach($manifest in @('ui-manifest.json','ui-source-manifest.json')){Copy-Item "$handoff/$manifest" (Join-Path $candidate $manifest)}
        $nativeInputs | ConvertTo-Json | Set-Content (Join-Path $candidate 'native-source-manifest.json')
        Copy-Item 'artifacts/owner-auth/R024-migration-count-correction/receipt.json' (Join-Path $candidate 'migration-test-correction-receipt.json')
        Copy-Item "$round2/receipt.json" (Join-Path $candidate 'migration-test-correction-round2-receipt.json')
        Copy-Item "$round2/added-test-input.json" (Join-Path $candidate 'added-test-input.json')
        $tests | ConvertTo-Json | Set-Content (Join-Path $candidate 'quality-test-input-manifest.json')
        $candidateFiles | ConvertTo-Json | Set-Content (Join-Path $candidate 'candidate-manifest.json')
        @{feature='default SQLite (no legacy-postgres)';command='cargo build --offline --locked';sourceManifest='../source-before.json';uiProvenance=$handoff;retainedBeforeLegacy=$true} | ConvertTo-Json | Set-Content (Join-Path $candidate 'build-provenance.json')
        $result.defaultCandidate=$candidate
        $result.defaultCandidateFiles=$candidateFiles
        Phase legacyProvenance {& ./scripts/check-sqlx-core-patch.ps1}
        Phase legacyClippy {cargo clippy --offline --workspace --all-targets --locked --features legacy-postgres -- -D warnings}
        Phase legacyTests {cargo test --offline --workspace --locked --features legacy-postgres}
        foreach($entry in $candidateFiles){if((Get-FileHash (Join-Path $candidate $entry.path) -Algorithm SHA256).Hash -ne $entry.sha256){throw 'Retained DEFAULT candidate changed after legacy checks'}}
        $result.defaultCandidateStableAfterLegacy=$true
        $result.status=if($formatBaseline){'checks-passed-with-format-baseline'}else{'passed'}
    }
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    try {
        try {
        foreach($name in @('defaultTests','legacyTests')){
            $log=Join-Path $output ($name+'.log')
            if(Test-Path $log){
                $text=Get-Content $log -Raw
                $summaries=@([regex]::Matches($text,'test result: (?<result>\w+)\. (?<passed>\d+) passed; (?<failed>\d+) failed; (?<ignored>\d+) ignored') | ForEach-Object {@{result=$_.Groups['result'].Value;passed=[int]$_.Groups['passed'].Value;failed=[int]$_.Groups['failed'].Value;ignored=[int]$_.Groups['ignored'].Value}})
                $counts=@{passed=($summaries | Measure-Object -Property passed -Sum).Sum;failed=($summaries | Measure-Object -Property failed -Sum).Sum;ignored=($summaries | Measure-Object -Property ignored -Sum).Sum;summaries=$summaries;ignoredReasons=@($text -split "`n" | Where-Object {$_ -match '^test .* \.\.\. ignored'})}
                $counts | ConvertTo-Json -Depth 6 | Set-Content (Join-Path $output ($name+'-counts.json'))
                $result[$name+'Counts']=$counts
            }
        }
        if($production){
            $result.productionStable=(@($production | Where-Object {(Get-FileHash $_.Path -Algorithm SHA256).Hash -ne $_.Hash}).Count -eq 0)
            if(-not $result.productionStable){$result.status='failed';$result.error='Production/UI input changed during test'}
        }
        if($tests){
            $result.testsStable=(@($tests | Where-Object {(Get-FileHash $_.path -Algorithm SHA256).Hash -ne $_.sha256}).Count -eq 0)
            if(-not $result.testsStable){$result.status='failed';$result.error='Test input changed during test'}
        }
        }catch{$result.status='failed';$result.finalValidationError=$_.Exception.Message}
        finally {
        try {
            $result.cleanup='running'
            Invoke-AInboxPostCheckCleanup -Name choices-target *>&1 | ForEach-Object {
                $_ | Out-String | Add-Content (Join-Path $output 'cleanup.log')
                if($_ -is [System.Management.Automation.WarningRecord]){$result.cleanup='deferred'}
                Write-Host $_
            }
            if($result.cleanup -eq 'running'){$result.cleanup='completed'}
        }catch{$result.cleanup='failed';$result.cleanupError=$_.Exception.Message;$result.status='failed'}
        }
    } finally {
        try {foreach($name in $saved.Keys){if($saved[$name].present){Set-Item -LiteralPath "Env:$name" -Value $saved[$name].value}elseif(Test-Path -LiteralPath "Env:$name"){Remove-Item -LiteralPath "Env:$name"}};Pop-Location}
        finally {
            $result.finished=[datetimeoffset]::UtcNow.ToString('o')
            $result | ConvertTo-Json -Depth 7 | Set-Content (Join-Path $output 'receipt.json')
            Write-Host "Evidence: $output"
        }
    }
}
if($result.status -notin @('passed','checks-passed-with-format-baseline')){exit 1}
exit 0
