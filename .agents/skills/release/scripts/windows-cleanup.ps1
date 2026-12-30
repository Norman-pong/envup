param(
    [Parameter(Mandatory = $true)][string]$Root,
    [string]$ResultPath,
    [switch]$OwnsProbes
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$Root = [IO.Path]::GetFullPath($Root)
$leaf = Split-Path -Leaf $Root
if ($leaf -notmatch '^envup-release-[A-Za-z0-9._-]+$') { throw 'unexpected regression directory name' }
if ($OwnsProbes) {
    foreach ($name in @('ENVUP_CASE_PROBE', 'envup_case_probe', 'ENVUP_NOTE_PROBE')) {
        Remove-ItemProperty -Path 'HKCU:\Environment' -Name $name -ErrorAction SilentlyContinue
        [Environment]::SetEnvironmentVariable($name, $null, 'Process')
        $remaining = Get-ItemProperty -Path 'HKCU:\Environment' -Name $name -ErrorAction SilentlyContinue
        if ($null -ne $remaining) { throw "registry cleanup failed: $name" }
        if ($null -ne [Environment]::GetEnvironmentVariable($name, 'Process')) { throw "process cleanup failed: $name" }
    }
}
if (Test-Path -LiteralPath (Join-Path $env:APPDATA 'envup\config.toml')) { throw 'default envup config residue' }
if (Test-Path -LiteralPath $Root) { Remove-Item -LiteralPath $Root -Recurse -Force }
if (Test-Path -LiteralPath $Root) { throw 'regression directory cleanup failed' }
if ($ResultPath) {
    $ResultPath = [IO.Path]::GetFullPath($ResultPath)
    if (-not (Test-Path -LiteralPath $ResultPath -PathType Leaf)) { throw 'regression result is missing' }
    if (-not $OwnsProbes) { throw 'successful regression requires probe ownership' }
    $result = Get-Content -LiteralPath $ResultPath -Raw | ConvertFrom-Json
    if ($result.regression_ok -ne $true) { throw 'regression did not succeed' }
    $result.cleanup_ok = $true
    $resultJson = ConvertTo-Json -InputObject $result -Depth 4
    [IO.File]::WriteAllText($ResultPath, $resultJson + "`n", [Text.UTF8Encoding]::new($false))
}
[Console]::WriteLine('REMOTE_CLEANUP_OK')
