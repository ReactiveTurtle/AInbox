# Small disposable real cargo-clean check; does not compile or touch a working app.
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$fixture=Join-Path $env:LOCALAPPDATA ('Temp/opencode/ainbox-low-space-'+[guid]::NewGuid().ToString('N'))
$stage=Join-Path 'D:/AInbox-verification-recovery' ([guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory((Join-Path $fixture 'src'))
[IO.File]::WriteAllText((Join-Path $fixture 'Cargo.toml'),"[package]`nname = `"ainbox`"`nversion = `"0.0.0`"`nedition = `"2024`"`n")
[IO.File]::WriteAllText((Join-Path $fixture 'src/main.rs'),'fn main() {}')
$target=Join-Path $fixture 'artifacts/choices-target';$profile=Join-Path $target 'debug'
[void][IO.Directory]::CreateDirectory((Join-Path $profile 'deps'))
[IO.File]::WriteAllText((Join-Path $target 'CACHEDIR.TAG'),'Signature: 8a477f597d28d172789f06886806bc55')
[IO.File]::WriteAllText((Join-Path $profile 'deps/removable.rmeta'),'disposable intermediate')
foreach($leaf in @('ainbox.exe','ainbox.pdb')){[IO.File]::WriteAllText((Join-Path $profile $leaf),('fixture preservation sentinel '+$leaf))}
[IO.File]::WriteAllText((Join-Path $fixture 'unrelated.txt'),'must remain')
$hashes=@{};foreach($leaf in @('ainbox.exe','ainbox.pdb')){$hashes[$leaf]=Get-AInboxCacheFileHash (Join-Path $profile $leaf)}
function Refuses([scriptblock]$Action){$refused=$false;try{& $Action}catch{$refused=$true};if(-not $refused){throw 'Unsafe preservation destination accepted'}}
try{
 Refuses {Clear-AInboxBuildCache -ProjectRoot $fixture -Name choices-target -PreservationDirectory 'D:/other-recovery/12345678901234567890123456789012'}
 Refuses {Clear-AInboxBuildCache -ProjectRoot $fixture -Name choices-target -PreservationDirectory 'D:/AInbox-verification-recovery/not-a-guid'}
 [void][IO.Directory]::CreateDirectory($stage);[IO.File]::WriteAllText((Join-Path $stage 'foreign.txt'),'do not overwrite')
 Refuses {Clear-AInboxBuildCache -ProjectRoot $fixture -Name choices-target -PreservationDirectory $stage}
 if([IO.File]::ReadAllText((Join-Path $stage 'foreign.txt')) -cne 'do not overwrite'){throw 'Existing directory was modified'}
 [IO.File]::Delete((Join-Path $stage 'foreign.txt'));[IO.Directory]::Delete($stage)
 Clear-AInboxBuildCache -ProjectRoot $fixture -Name choices-target -PreservationDirectory $stage
 foreach($leaf in $hashes.Keys){if((Get-AInboxCacheFileHash (Join-Path $profile $leaf)) -cne $hashes[$leaf]){throw 'Preserved bytes changed'}}
 if((Test-Path $stage) -or (Test-Path (Join-Path $profile 'deps'))){throw 'Recovery stage/intermediates remained'}
 if([IO.File]::ReadAllText((Join-Path $fixture 'unrelated.txt')) -cne 'must remain'){throw 'Unrelated file changed'}
 Write-Host 'PASS: actual cargo clean, cross-volume exe/PDB preservation, exact destination and existing-directory refusal; no compilation or working files.'
 $global:LASTEXITCODE=0
}finally{
 # Only this newly created tiny fixture. An incomplete preservation stage stays for inspection.
 [IO.Directory]::Delete($fixture,$true)
}
