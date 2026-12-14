# Read-only native discovery. Never inspect provider files/credentials or select
# an arbitrary latest assistant: identify this exact literal helper invocation.
function Get-ScreenshotAnchor {
    param([string]$SessionId, [string]$RequestId, [string]$HelperPath)
    $raw = & opencode api get ('/api/session/' + $SessionId + '/message?order=desc&limit=1') 2>$null
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read the exact native session. Pass a verified AnchorMessageId or restore the OpenCode connection.' }
    $page = ($raw -join "`n") | ConvertFrom-Json
    $message = @($page.data) | Select-Object -First 1
    if (-not $message -or $message.type -ne 'assistant' -or $message.time.completed -or $message.finish) {
        throw 'No current running assistant tool message. Provide its verified AnchorMessageId; no latest-result fallback is allowed.'
    }
    $expected = [IO.Path]::GetFullPath($HelperPath)
    $matches = 0
    foreach ($tool in @($message.content)) {
        if ($tool.type -ne 'tool' -or $tool.state.status -ne 'running' -or -not $tool.state.input.command) { continue }
        $tokens = $null; $errors = $null
        $ast = [Management.Automation.Language.Parser]::ParseInput([string]$tool.state.input.command,[ref]$tokens,[ref]$errors)
        if ($errors.Count -gt 0) { continue }
        foreach ($command in $ast.FindAll({param($node) $node -is [Management.Automation.Language.CommandAst]},$true)) {
            $hasHelper = $false; $request = $null; $session = $null
            $elements = @($command.CommandElements)
            for ($i=0; $i -lt $elements.Count; $i++) {
                $element = $elements[$i]
                if ($element -is [Management.Automation.Language.StringConstantExpressionAst]) {
                    try { if ([IO.Path]::IsPathRooted($element.Value) -and [IO.Path]::GetFullPath($element.Value) -ieq $expected) { $hasHelper = $true } } catch { }
                }
                if ($element -is [Management.Automation.Language.CommandParameterAst] -and $i+1 -lt $elements.Count -and $elements[$i+1] -is [Management.Automation.Language.StringConstantExpressionAst]) {
                    if ($element.ParameterName -ieq 'RequestId') { $request = $elements[$i+1].Value }
                    if ($element.ParameterName -ieq 'SessionId') { $session = $elements[$i+1].Value }
                }
            }
            if ($hasHelper -and $request -ceq $RequestId -and $session -ceq $SessionId) { $matches++ }
        }
    }
    if ($matches -ne 1 -or $message.id -notmatch '^msg_[A-Za-z0-9_-]+$') {
        throw 'Cannot uniquely identify this helper call. Use literal RequestId/SessionId arguments or pass an explicitly verified AnchorMessageId.'
    }
    [string]$message.id
}
