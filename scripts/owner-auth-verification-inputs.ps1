# Test-only provenance guard: permit exactly the independently verified migration-test correction.
function Get-AInboxOwnerNativeInputs([string]$Root,[string]$Handoff) {
    $before='4FC98CC19931AB321F6CFD28E8A0713C837202FBE7EAFAEDCE7B91BA3E400118'
    $after='F5EA728671D11D5FCC029D094A812C359194357F54499D3AE452B8F89E975886'
    $evidence=Join-Path $Root 'artifacts/owner-auth/R024-migration-count-correction'
    $receipt=Get-Content (Join-Path $evidence 'receipt.json') -Raw | ConvertFrom-Json
    $delta=@(Get-Content (Join-Path $evidence 'itr091-native-source-differences.json') -Raw | ConvertFrom-Json)
    if($receipt.status -ne 'passed' -or $receipt.testCount -ne 1 -or $receipt.baselineSha256 -ne $before -or $receipt.finalSha256 -ne $after){throw 'Migration correction evidence mismatch'}
    if($delta.Count -ne 1 -or $delta[0].path -ne 'src/sqlite/tests.rs' -or $delta[0].itr091Sha256 -ne $before -or $delta[0].finalSha256 -ne $after){throw 'Migration correction delta differs from exact approved test-only change'}
    $found=0
    foreach($entry in (Get-Content (Join-Path $Root "$Handoff/native-source-manifest.json") -Raw | ConvertFrom-Json)){
        $expected=$entry.sha256
        if($entry.path -eq 'src/sqlite/tests.rs'){
            if($expected -ne $before){throw 'Original ITR091 migration-test baseline changed'}
            $expected=$after; $found++
        }
        $actual=(Get-FileHash (Join-Path $Root $entry.path) -Algorithm SHA256).Hash
        if($actual -ne $expected){throw "Unapproved native input delta: $($entry.path)"}
        @{path=$entry.path;sha256=$actual}
    }
    if($found -ne 1){throw 'Original ITR091 migration-test input missing or duplicated'}
}
