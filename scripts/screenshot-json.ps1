# JSON transport used by the screenshot helper and its local HTTP regression test.
function Invoke-ScreenshotJson {
    param([Parameter(Mandatory=$true)][hashtable]$Request)
    # Windows PowerShell 5.1 otherwise treats application/json without charset
    # as Latin-1. Read the original bytes instead of its decoded Content property.
    $response = Invoke-WebRequest -UseBasicParsing @Request
    $utf8 = New-Object System.Text.UTF8Encoding($false, $true)
    $utf8.GetString($response.RawContentStream.ToArray()) | ConvertFrom-Json
}

function ConvertTo-ScreenshotJson {
    param([Parameter(Mandatory=$true)]$Value)
    # Standard JSON escapes survive OEM/ASCII stdout without changing the value.
    # Escape UTF-16 code units, including surrogate pairs, rather than losing them.
    $json = ConvertTo-Json -InputObject $Value -Depth 6
    [regex]::Replace($json, '[^\x00-\x7F]', [System.Text.RegularExpressions.MatchEvaluator]{
        param($match)
        '\u{0:x4}' -f [int][char]$match.Value
    })
}
