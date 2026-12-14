$ErrorActionPreference = 'Stop'

function Get-AInboxDatabaseProfile {
    $directory = Join-Path $env:LOCALAPPDATA 'AInbox'
    $settingsPath = Join-Path $directory 'database.json'
    $credentialPath = Join-Path $directory 'database.credential.clixml'
    if (-not (Test-Path -LiteralPath $settingsPath) -or -not (Test-Path -LiteralPath $credentialPath)) {
        throw 'The local AInbox PostgreSQL profile is not configured.'
    }
    $settings = Get-Content -LiteralPath $settingsPath -Raw | ConvertFrom-Json
    if ($settings.status -ne 'Ready' -or $settings.host -ne '127.0.0.1' -or $settings.port -ne 5433 -or
        $settings.database -ne 'ainbox' -or $settings.testDatabase -ne 'ainbox_test' -or $settings.role -ne 'ainbox_app') {
        throw 'The local AInbox PostgreSQL profile does not match this installation.'
    }
    $credential = Import-Clixml -LiteralPath $credentialPath
    if ($credential -isnot [System.Management.Automation.PSCredential] -or $credential.UserName -ne $settings.role) {
        throw 'The AInbox credential cannot be loaded for this Windows user.'
    }
    [pscustomobject]@{ Settings = $settings; Credential = $credential }
}

function Get-AInboxDatabaseConnection {
    param([switch]$TestDatabase)
    $profile = Get-AInboxDatabaseProfile
    $database = if ($TestDatabase) { $profile.Settings.testDatabase } else { $profile.Settings.database }
    $password = $profile.Credential.GetNetworkCredential().Password
    try {
        'postgresql://{0}:{1}@127.0.0.1:5433/{2}?sslmode=prefer' -f `
            [Uri]::EscapeDataString($profile.Settings.role), [Uri]::EscapeDataString($password), [Uri]::EscapeDataString($database)
    } finally { $password = $null }
}
