param()
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$vendor=Join-Path $root 'vendor/sqlx-core'
$cargoHome=if($env:CARGO_HOME){$env:CARGO_HOME}else{Join-Path $env:USERPROFILE '.cargo'}
$archives=@(Get-ChildItem (Join-Path $cargoHome 'registry/cache') -Filter 'sqlx-core-0.9.1.crate' -Recurse -File)
$expected='c08f9787cc5aff062567dea2205f8ae37a617b04342633ab4f74944858ea6072'
$archive=$archives|Where-Object {(Get-FileHash $_.FullName).Hash.ToLowerInvariant() -eq $expected}|Select-Object -First 1
if(-not $archive){throw 'Verified SQLx-core0.9.1 registry archive absent; cannot establish source provenance'}
$entries=@(& tar -tf $archive.FullName)
if($LASTEXITCODE -ne 0){throw 'Cannot inspect original crate archive'}
foreach($entry in $entries){if(-not $entry.StartsWith('sqlx-core-0.9.1/') -or $entry -match '(^|/)\.\.(/|$)'){throw 'Unexpected crate archive entry'}}
$temporary=Join-Path $env:LOCALAPPDATA ('Temp/opencode/sqlx-core-origin-check-'+[Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($temporary)
try {
    & tar -xf $archive.FullName -C $temporary
    if($LASTEXITCODE -ne 0){throw 'Cannot extract original crate archive'}
    $origin=Join-Path $temporary 'sqlx-core-0.9.1'
    foreach($directory in @($origin,$vendor)){
        if(@(Get-ChildItem $directory -Force -Recurse|Where-Object {$_.Attributes -band [IO.FileAttributes]::ReparsePoint}).Count){throw 'Source tree contains a link'}
    }
    $originalFiles=@(Get-ChildItem $origin -Force -Recurse -File)
    $allowed=@($originalFiles|ForEach-Object {[IO.Path]::GetRelativePath($origin,$_.FullName)})+@('AINBOX-PATCH.md','.gitattributes')
    foreach($file in Get-ChildItem $vendor -Force -Recurse -File){
        if([IO.Path]::GetRelativePath($vendor,$file.FullName) -notin $allowed){throw 'Undocumented file in SQLx vendor tree'}
    }
    foreach($file in $originalFiles){
        $relative=[IO.Path]::GetRelativePath($origin,$file.FullName)
        $target=Join-Path $vendor $relative
        if(-not (Test-Path -LiteralPath $target -PathType Leaf)){throw 'Missing upstream file'}
        if($relative -in @('Cargo.toml','Cargo.toml.orig')){continue}
        if((Get-FileHash $target).Hash -ne (Get-FileHash $file.FullName).Hash){throw "Upstream implementation/license changed: $relative"}
    }
    $original=([IO.File]::ReadAllText((Join-Path $origin 'Cargo.toml'))).Replace("`r`n","`n")
    $wanted=$original.Replace("[dependencies.futures-intrusive]`nversion = `"0.5.0`"","[dependencies.futures-intrusive]`nversion = `"0.5.0`"`ndefault-features = false")
    foreach($feature in @('_rt-async-global-executor','_rt-async-std','_rt-smol')){
        $pattern='(?ms)^'+[regex]::Escape($feature)+' = \[\n.*?^\]'
        $match=[regex]::Match($wanted,$pattern)
        if(-not $match.Success){throw 'Upstream runtime feature shape changed'}
        $wanted=$wanted.Replace($match.Value,$match.Value.Insert($match.Value.Length-1,"    `"futures-intrusive/std`",`n"))
    }
    if($wanted -cne ([IO.File]::ReadAllText((Join-Path $vendor 'Cargo.toml'))).Replace("`r`n","`n")){throw 'Vendor manifest differs beyond documented feature patch'}
    $wanted=([IO.File]::ReadAllText((Join-Path $origin 'Cargo.toml.orig'))).Replace("`r`n","`n")
    $wanted=$wanted.Replace('futures-intrusive = "0.5.0"','futures-intrusive = { version = "0.5.0", default-features = false }')
    foreach($feature in @('_rt-async-global-executor','_rt-async-std','_rt-smol')){
        $match=[regex]::Match($wanted,'(?m)^'+[regex]::Escape($feature)+' = \[.*\]$')
        if(-not $match.Success){throw 'Original runtime feature shape changed'}
        $wanted=$wanted.Replace($match.Value,$match.Value.Insert($match.Value.Length-1,', "futures-intrusive/std"'))
    }
    if($wanted -cne ([IO.File]::ReadAllText((Join-Path $vendor 'Cargo.toml.orig'))).Replace("`r`n","`n")){throw 'Original manifest differs beyond documented feature patch'}
    $tree=@(& cargo tree --manifest-path (Join-Path $root 'Cargo.toml') --offline --locked --features legacy-postgres --prefix none --format '{p}')
    if($LASTEXITCODE -ne 0){throw 'Dependency graph failed'}
    if(@($tree|Where-Object {$_ -match '^parking_lot(_core)?\s'}).Count){throw 'Unused parking_lot branch still active; do not compile it'}
    $expectedCore='sqlx-core v0.9.1 ('+([IO.Path]::GetFullPath($vendor))+')'
    if(-not @($tree|Where-Object {$_ -eq $expectedCore -or $_ -eq ($expectedCore+' (*)')}).Count){throw 'Dependency graph is not using the verified local core'}
    Write-Host ('PASS: upstream archive SHA256 and '+($originalFiles.Count-2)+' untouched files; only manifest features changed; legacy Tokio graph has no parking_lot/core.')
}finally {
    [IO.Directory]::Delete($temporary,$true)
}
