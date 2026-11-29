param(
    # The pushed tag, passed as data (for example from $env:RELEASE_TAG).
    [Parameter(Mandatory = $true)][AllowEmptyString()][string]$Tag
)

# Validates a release tag before anything is packaged: it must be v<version> or
# <version>, where <version> is the three-part version in Cargo.toml.

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$manifest = Join-Path $PSScriptRoot '..\Cargo.toml'
$line = Select-String -LiteralPath $manifest -Pattern '^version\s*=\s*"(\d+\.\d+\.\d+)"' | Select-Object -First 1
if (-not $line) { throw 'Expected a three-part release version in Cargo.toml.' }
$version = $line.Matches[0].Groups[1].Value

if ($Tag -notmatch '^v?(\d+\.\d+\.\d+)$') {
    throw "Release tag '$Tag' must be v<major>.<minor>.<patch>."
}
if ($Matches[1] -ne $version) {
    throw "Release tag '$Tag' does not match Cargo.toml version $version."
}
Write-Host "Release tag $Tag matches version $version."
