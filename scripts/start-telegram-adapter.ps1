param(
    [Parameter(Mandatory=$true)][string]$Executable,
    [Parameter(Mandatory=$true)][string]$StateDirectory
)
$ErrorActionPreference='Stop'
foreach($path in @($Executable,$StateDirectory)){
    if(-not [IO.Path]::IsPathRooted($path)){throw 'Use explicit absolute adapter paths'}
    for($current=[IO.Path]::GetFullPath($path);$current;$current=[IO.Path]::GetDirectoryName($current)){
        if((Test-Path -LiteralPath $current) -and ((Get-Item -LiteralPath $current -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Adapter launcher refuses links/junctions'}
    }
}
if(-not (Test-Path -LiteralPath $Executable -PathType Leaf) -or -not (Test-Path -LiteralPath (Join-Path $StateDirectory 'telegram-setup.sqlite3') -PathType Leaf)){throw 'Prepare the adapter explicitly before starting it'}
# Only this new launcher process is affected. No global/user environment is changed.
Get-ChildItem Env: | Where-Object {$_.Name.StartsWith('AINBOX_')} | ForEach-Object {Remove-Item -LiteralPath ('Env:'+$_.Name)}
# One native process, no restart loop/fallback, Node.js or browser lifetime dependency.
& $Executable --state-dir $StateDirectory serve
exit $LASTEXITCODE
