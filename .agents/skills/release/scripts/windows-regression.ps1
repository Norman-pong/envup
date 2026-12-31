param(
    [Parameter(Mandatory = $true)][string]$ArtifactPath,
    [Parameter(Mandatory = $true)][string]$ExpectedSha256,
    [Parameter(Mandatory = $true)][string]$ExpectedVersion,
    [Parameter(Mandatory = $true)][string]$SourceSha,
    [Parameter(Mandatory = $true)][string]$ResultPath
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$binary = (Resolve-Path -LiteralPath $ArtifactPath).Path
$nativeBinary = Join-Path $PSScriptRoot 'envup-native.exe'
$ResultPath = [IO.Path]::GetFullPath($ResultPath)
$scriptRoot = [IO.Path]::GetFullPath($PSScriptRoot).TrimEnd('\')
if ($SourceSha -notmatch '^[0-9a-fA-F]{40}$') { throw 'invalid source commit' }
if ($ExpectedSha256 -notmatch '^[0-9a-fA-F]{64}$') { throw 'invalid artifact hash' }
if (-not $binary.StartsWith($scriptRoot + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'artifact must be inside the regression directory' }
if ($ResultPath.StartsWith($scriptRoot + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'result path must be outside the regression directory' }
if (Test-Path -LiteralPath $nativeBinary) { throw 'native artifact destination already exists' }
$actualSha256 = (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash
if ($actualSha256 -ine $ExpectedSha256) { throw 'artifact hash mismatch' }
Move-Item -LiteralPath $binary -Destination $nativeBinary
[IO.File]::WriteAllText((Join-Path $PSScriptRoot 'envup.cmd'), "@echo off`r`n`"%~dp0envup-native.exe`" %*`r`n", [Text.Encoding]::ASCII)
$env:ENVUP_CONFIG_DIR = Join-Path $PSScriptRoot 'config'
$env:PATH = $PSScriptRoot + [IO.Path]::PathSeparator + $env:PATH
$probeNames = @('ENVUP_CASE_PROBE', 'envup_case_probe', 'ENVUP_NOTE_PROBE')
$defaultConfigPath = Join-Path $env:APPDATA 'envup\config.toml'
$failure = $null
$ownsProbes = $false

function Assert-Condition([bool]$condition, [string]$message) {
    if (-not $condition) {
        throw $message
    }
}

function Assert-Exit([string]$message) {
    if ($LASTEXITCODE -ne 0) {
        throw "$message with exit code $LASTEXITCODE"
    }
}

function Read-Config {
    return [IO.File]::ReadAllText((Join-Path $env:ENVUP_CONFIG_DIR 'config.toml'))
}

function Read-Probe([string]$name) {
    return Get-ItemPropertyValue -Path 'HKCU:\Environment' -Name $name
}

try {
    Assert-Condition (-not (Test-Path -LiteralPath $defaultConfigPath)) 'default envup config exists before isolated regression'
    foreach ($name in $probeNames) {
        $existing = Get-ItemProperty -Path 'HKCU:\Environment' -Name $name -ErrorAction SilentlyContinue
        Assert-Condition ($null -eq $existing) "probe already exists in registry: $name"
        Assert-Condition ($null -eq [Environment]::GetEnvironmentVariable($name, 'Process')) "probe already exists in process: $name"
    }

    $version = & envup --version
    Assert-Exit 'version failed'
    Assert-Condition ($version -eq "envup $ExpectedVersion") "unexpected artifact version: $version"
    $subcommandVersion = & envup version
    Assert-Exit 'version subcommand failed'
    Assert-Condition ($subcommandVersion -eq $version) 'version subcommand output differs'
    $shortVersion = & envup -V
    Assert-Exit 'short version flag failed'
    Assert-Condition ($shortVersion -eq $version) 'short version flag output differs'
    $statusHelp = & envup status --help | Out-String
    Assert-Exit 'status help failed'
    Assert-Condition ($statusHelp.Contains('[KEY]')) 'status help omitted optional key'
    Assert-Condition ($statusHelp.Contains('--json')) 'status help omitted JSON option'

    $statusConfig = Join-Path $PSScriptRoot 'status-empty'
    $previousConfig = $env:ENVUP_CONFIG_DIR
    try {
        $env:ENVUP_CONFIG_DIR = $statusConfig
        $emptyStatusOutput = & envup status --json | Out-String
        $emptyStatusExit = $LASTEXITCODE
    } finally {
        $env:ENVUP_CONFIG_DIR = $previousConfig
    }
    Assert-Condition ($emptyStatusExit -eq 0) "empty status failed with exit code $emptyStatusExit"
    $emptyStatus = $emptyStatusOutput | ConvertFrom-Json
    Assert-Condition ($emptyStatus.schema -eq 1) 'empty status schema differs'
    Assert-Condition ($emptyStatus.variables.Count -eq 0) 'empty status returned variables'
    Assert-Condition (-not $emptyStatus.issues) 'empty status reported issues'
    Assert-Condition (-not (Test-Path -LiteralPath $statusConfig)) 'status created a config directory'
    Assert-Condition (-not (Test-Path -LiteralPath (Join-Path $statusConfig '.lock'))) 'status created a lock file'

    $integration = & envup init powershell | Out-String
    Assert-Exit 'PowerShell initialization failed'
    $nativeCompletionPath = $nativeBinary.Replace('\', '\\')
    $completionShim = Join-Path $PSScriptRoot 'envup.cmd'
    $shimCompletionPath = $completionShim.Replace('\', '\\')
    Assert-Condition ($integration.Contains($nativeCompletionPath)) 'PowerShell completion registration did not contain the native artifact path'
    $integration = $integration.Replace($nativeCompletionPath, $shimCompletionPath)
    Invoke-Expression $integration
    [Console]::WriteLine('WINDOWS_COMPLETION_CMD_ADAPTER')

    $ownsProbes = $true
    envup set ENVUP_CASE_PROBE before
    Assert-Exit 'initial case set failed'
    Assert-Condition ([Environment]::GetEnvironmentVariable('ENVUP_CASE_PROBE', 'Process') -eq 'before') 'initial process value differs'
    Assert-Condition ((Read-Probe 'ENVUP_CASE_PROBE') -eq 'before') 'initial registry value differs'

    $importPath = Join-Path $PSScriptRoot 'replace.toml'
    [IO.File]::WriteAllText($importPath, "version = 1`n`n[variables]`nenvup_case_probe = `"after`"`n", [Text.UTF8Encoding]::new($false))
    $conflict = & envup import toml $importPath --dry-run --json
    Assert-Condition ($LASTEXITCODE -ne 0) 'default import overwrote a case-insensitive conflict'
    Assert-Condition (($conflict | Out-String).Contains('import_conflict')) 'default import conflict missing'
    Assert-Condition ((Read-Probe 'ENVUP_CASE_PROBE') -eq 'before') 'preview changed the registry'
    & envup import toml $importPath --replace
    Assert-Exit 'TOML replace failed'
    envup sync
    Assert-Exit 'case sync failed'
    Assert-Condition ([Environment]::GetEnvironmentVariable('ENVUP_CASE_PROBE', 'Process') -eq 'after') 'case sync removed the process value'
    Assert-Condition ((Read-Probe 'ENVUP_CASE_PROBE') -eq 'after') 'case sync removed the registry value'
    $config = Read-Config
    Assert-Condition ($config.Contains('envup_case_probe = "after"')) 'case import spelling differs'
    Assert-Condition (-not $config.Contains('ENVUP_CASE_PROBE')) 'old case spelling remains in config'
    envup sync
    Assert-Exit 'idempotent sync failed'
    Assert-Condition ((Read-Probe 'ENVUP_CASE_PROBE') -eq 'after') 'idempotent sync changed the value'

    $caseStatusOutput = & envup status ENVUP_CASE_PROBE --json | Out-String
    Assert-Exit 'case status failed'
    $caseStatus = $caseStatusOutput | ConvertFrom-Json
    Assert-Condition ($caseStatus.variables.Count -eq 1) 'case status did not select one variable'
    Assert-Condition ($caseStatus.variables[0].key -eq 'envup_case_probe') 'case status did not preserve config casing'
    Assert-Condition ($caseStatus.variables[0].process -eq 'ok') 'case status process differs'
    Assert-Condition ($caseStatus.variables[0].session -eq 'ok') 'case status session differs'
    Assert-Condition (-not $caseStatus.variables[0].pending) 'case status reported pending deletion'
    Assert-Condition (-not $caseStatus.issues) 'case status reported issues'
    Assert-Condition (-not $caseStatusOutput.Contains('after')) 'case status exposed the value'
    Assert-Condition (-not $caseStatusOutput.Contains('before')) 'case status exposed an old value'

    envup set ENVUP_NOTE_PROBE initial
    Assert-Exit 'initial note value set failed'
    envup set ENVUP_NOTE_PROBE --note=Primary
    Assert-Exit 'inline note update failed'
    Assert-Condition ([Environment]::GetEnvironmentVariable('ENVUP_NOTE_PROBE', 'Process') -eq 'initial') 'inline note changed the process value'
    Assert-Condition ((Read-Probe 'ENVUP_NOTE_PROBE') -eq 'initial') 'inline note changed the registry value'
    Assert-Condition ((Read-Config).Contains('ENVUP_NOTE_PROBE = "Primary"')) 'inline note was not saved'

    envup set ENVUP_NOTE_PROBE --note=
    Assert-Exit 'inline empty note failed'
    Assert-Condition (-not (Read-Config).Contains('Primary')) 'inline empty note did not clear'
    Assert-Condition ((Read-Probe 'ENVUP_NOTE_PROBE') -eq 'initial') 'inline empty note changed the value'

    envup set ENVUP_NOTE_PROBE --note Separate
    Assert-Exit 'separate note update failed'
    Assert-Condition ((Read-Config).Contains('Separate')) 'separate note was not saved'
    Assert-Condition ((Read-Probe 'ENVUP_NOTE_PROBE') -eq 'initial') 'separate note changed the value'

    envup set ENVUP_NOTE_PROBE --note
    Assert-Condition ($LASTEXITCODE -ne 0) 'missing note text unexpectedly succeeded'
    Assert-Condition ((Read-Probe 'ENVUP_NOTE_PROBE') -eq 'initial') 'missing note text changed the value'

    envup set ENVUP_NOTE_PROBE '' --note EmptyValue
    Assert-Exit 'empty value with note failed'
    Assert-Condition ((Read-Probe 'ENVUP_NOTE_PROBE') -eq '') 'empty registry value differs'
    Assert-Condition ((Read-Config).Contains('ENVUP_NOTE_PROBE = "EmptyValue"')) 'empty value note was not saved'
    envup set ENVUP_NOTE_PROBE final
    Assert-Exit 'ordinary value update failed'
    Assert-Condition ([Environment]::GetEnvironmentVariable('ENVUP_NOTE_PROBE', 'Process') -eq 'final') 'ordinary update did not reach the process'
    Assert-Condition ((Read-Config).Contains('EmptyValue')) 'ordinary update did not preserve the note'

    $noteStatusOutput = & envup status ENVUP_NOTE_PROBE --json | Out-String
    Assert-Exit 'note status failed'
    $noteStatus = $noteStatusOutput | ConvertFrom-Json
    Assert-Condition ($noteStatus.variables.Count -eq 1) 'note status did not select one variable'
    Assert-Condition ($noteStatus.variables[0].key -eq 'ENVUP_NOTE_PROBE') 'note status selected the wrong variable'
    Assert-Condition (-not $noteStatus.issues) 'note status reported unrelated issues'
    Assert-Condition (-not $noteStatusOutput.Contains('final')) 'note status exposed the value'
    Assert-Condition (-not $noteStatusOutput.Contains('EmptyValue')) 'note status exposed the note'
    $allStatusOutput = & envup status --json | Out-String
    Assert-Exit 'full status failed'
    $allStatus = $allStatusOutput | ConvertFrom-Json
    Assert-Condition ($allStatus.variables.Count -eq 2) 'full status did not return both variables'
    Assert-Condition (-not $allStatus.issues) 'full status reported issues'
    Assert-Condition (-not $allStatus.recovery_pending) 'full status reported recovery pending'
    Assert-Condition (-not $allStatusOutput.Contains('after')) 'full status exposed the case value'
    Assert-Condition (-not $allStatusOutput.Contains('final')) 'full status exposed the note value'
    Assert-Condition (-not $allStatusOutput.Contains('EmptyValue')) 'full status exposed a note'

    $completionLine = 'envup get ENVUP_N'
    $completionResult = TabExpansion2 -inputScript $completionLine -cursorColumn $completionLine.Length
    $completionValues = @($completionResult.CompletionMatches | ForEach-Object { $_.CompletionText })
    $completionText = $completionValues -join ' '
    Assert-Condition ($completionValues -contains 'ENVUP_NOTE_PROBE') 'PowerShell get completion omitted the matching key'
    Assert-Condition (-not ($completionValues -contains 'envup_case_probe')) 'PowerShell get completion included a nonmatching key'
    Assert-Condition (-not $completionText.Contains('final')) 'PowerShell get completion exposed the value'
    Assert-Condition (-not $completionText.Contains('EmptyValue')) 'PowerShell get completion exposed the note'

    $export = & envup export
    Assert-Exit 'TOML export failed'
    $backupPath = Join-Path $PSScriptRoot 'backup.toml'
    [IO.File]::WriteAllText($backupPath, ($export -join "`n") + "`n", [Text.UTF8Encoding]::new($false))
    & envup import toml $backupPath
    Assert-Exit 'TOML round-trip import failed'
    envup sync
    Assert-Exit 'TOML round-trip sync failed'
    Assert-Condition ((Read-Probe 'ENVUP_CASE_PROBE') -eq 'after') 'round-trip changed the case value'
    Assert-Condition ((Read-Probe 'ENVUP_NOTE_PROBE') -eq 'final') 'round-trip changed the note value'

    $mergePath = Join-Path $PSScriptRoot 'merge.toml'
    [IO.File]::WriteAllText($mergePath, "version = 1`n`n[variables]`nenvup_case_probe = `"fiction-merge-secret`"`n", [Text.UTF8Encoding]::new($false))
    $mergeOutput = & envup import toml --merge --dry-run --json $mergePath
    Assert-Condition ($LASTEXITCODE -ne 0) 'merge conflict unexpectedly succeeded'
    Assert-Condition (($mergeOutput | Out-String).Contains('import_conflict')) 'merge conflict code missing'
    Assert-Condition (-not ($mergeOutput | Out-String).Contains('fiction-merge-secret')) 'merge dry-run echoed the value'

    $invalidPath = Join-Path $PSScriptRoot 'invalid.toml'
    $errorPath = Join-Path $PSScriptRoot 'invalid-error.txt'
    [IO.File]::WriteAllText($invalidPath, "version = 1`n[variables]`nAPI_TOKEN = 12345`n", [Text.UTF8Encoding]::new($false))
    $ErrorActionPreference = 'Continue'
    $invalidOutput = & envup import toml --dry-run --json $invalidPath 2> $errorPath
    $invalidStatus = $LASTEXITCODE
    $ErrorActionPreference = 'Stop'
    Assert-Condition ($invalidStatus -ne 0) 'invalid TOML unexpectedly succeeded'
    $invalidError = [IO.File]::ReadAllText($errorPath)
    Assert-Condition ($invalidError.Contains('invalid_import_config')) 'invalid TOML code missing'
    Assert-Condition (-not $invalidError.Contains('12345')) 'invalid TOML error echoed the scalar'
    Assert-Condition (-not ($invalidOutput | Out-String).Contains('12345')) 'invalid TOML stdout echoed the scalar'

    $list = & envup list
    Assert-Exit 'list failed'
    $listText = $list | Out-String
    Assert-Condition (-not $listText.Contains('SHELL')) 'healthy list expanded shell status'
    Assert-Condition (-not $listText.Contains('SESSION')) 'healthy list expanded session status'
    Assert-Condition ($listText.Contains('NOTE')) 'healthy list omitted notes'
    Assert-Condition (-not (Test-Path -LiteralPath $defaultConfigPath)) 'PowerShell wrapper wrote the default envup config'
} catch {
    $failure = $_
} finally {
    if ($ownsProbes) {
        if (Get-Command envup -CommandType Function -ErrorAction SilentlyContinue) {
            $ErrorActionPreference = 'Continue'
            envup unset ENVUP_CASE_PROBE 2>$null
            $caseCleanupStatus = $LASTEXITCODE
            envup unset ENVUP_NOTE_PROBE 2>$null
            $noteCleanupStatus = $LASTEXITCODE
            $ErrorActionPreference = 'Stop'
            if (($caseCleanupStatus -ne 0 -or $noteCleanupStatus -ne 0) -and $null -eq $failure) {
                $failure = [Exception]::new('envup cleanup failed')
            }
        }
        foreach ($name in $probeNames) {
            Remove-ItemProperty -Path 'HKCU:\Environment' -Name $name -ErrorAction SilentlyContinue
            [Environment]::SetEnvironmentVariable($name, $null, 'Process')
            $remaining = Get-ItemProperty -Path 'HKCU:\Environment' -Name $name -ErrorAction SilentlyContinue
            if ($null -ne $remaining -and $null -eq $failure) {
                $failure = [Exception]::new("registry cleanup failed: $name")
            }
        }
    }
}

if ($null -ne $failure) {
    throw $failure
}

$result = [ordered]@{
    schema = 1
    platform = 'windows'
    version = $ExpectedVersion
    source_sha = $SourceSha.ToLowerInvariant()
    artifact_sha256 = $actualSha256.ToLowerInvariant()
    regression_ok = $true
    cleanup_ok = $false
    process_adapter = 'temporary_cmd_forwarder'
    powershell_version = $PSVersionTable.PSVersion.ToString()
    coverage = @(
        'version_commands',
        'status_zero_write_and_value_free',
        'powershell_wrapper_and_completion',
        'case_insensitive_sync',
        'notes_and_empty_values',
        'toml_round_trip',
        'redaction',
        'list_and_idempotent_sync',
        'registry_process_and_default_config_cleanup'
    )
    gaps = @('full_logout_login', 'desktop_shellexecute_gui')
}
$resultJson = ConvertTo-Json -InputObject $result -Depth 4
[IO.File]::WriteAllText($ResultPath, $resultJson + "`n", [Text.UTF8Encoding]::new($false))
[Console]::WriteLine('WINDOWS_REGRESSION_OK')
