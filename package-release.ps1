param(
    # GitHub-hosted runners have no OpenGL 2.0, so CI skips the GUI smoke test.
    [switch]$SkipSmokeTest
)

# Builds the release executable, packages it with an update manifest, verifies the
# ZIP, runs --self-test and --smoke-test on the extracted copy, and writes the ZIP and
# SHA-256 checksum to releases/. Pass -SkipSmokeTest on machines without OpenGL 2.0.

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Push-Location $PSScriptRoot
try {
    # Prefer the project-local toolchain in .tools when it exists.
    if (Test-Path (Join-Path $PSScriptRoot '.tools\cargo\bin\cargo.exe')) {
        $env:RUSTUP_HOME = Join-Path $PSScriptRoot '.tools\rustup'
        $env:CARGO_HOME = Join-Path $PSScriptRoot '.tools\cargo'
        $env:PATH = (Join-Path $PSScriptRoot '.tools\cargo\bin') + ';' + $env:PATH
    }
    $manifestLine = Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"(\d+\.\d+\.\d+)"' | Select-Object -First 1
    if (-not $manifestLine) { throw 'Expected a three-part release version in Cargo.toml.' }
    $version = $manifestLine.Matches[0].Groups[1].Value
    $name = "EmpireModManager-$version-win-x64"
    $releaseRoot = Join-Path $PSScriptRoot 'releases'
    $work = Join-Path $releaseRoot ("build-" + [guid]::NewGuid().ToString('N'))
    $stage = Join-Path $work $name
    New-Item -ItemType Directory -Path $stage -Force | Out-Null

    & cargo test --locked --release
    if ($LASTEXITCODE -ne 0) { throw 'Tests failed.' }
    & cargo build --locked --release
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
    Copy-Item 'target\release\EmpireModManager.exe' -Destination $stage
    Copy-Item README.md, RELEASE-NOTES.md -Destination $stage

    # The updater verifies every application file and never replaces data/.
    $files = [ordered]@{}
    foreach ($file in Get-ChildItem -LiteralPath $stage -Recurse -File) {
        $relative = $file.FullName.Substring($stage.Length + 1).Replace('\', '/')
        $files[$relative] = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    @{ Version = $version; Files = $files } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $stage 'update-manifest.json') -Encoding utf8

    $candidate = Join-Path $work "$name.zip"
    Compress-Archive -LiteralPath $stage -DestinationPath $candidate -CompressionLevel Optimal
    $verifyRoot = Join-Path $work 'verification'
    Expand-Archive -LiteralPath $candidate -DestinationPath $verifyRoot
    $verified = Join-Path $verifyRoot $name
    $unexpected = @(Get-ChildItem -LiteralPath $verified -Recurse | Where-Object { $_.Name -eq 'data' -or $_.Extension -in '.pdb', '.log' -or $_.Name -match 'report|preview|test-results' })
    if ($unexpected.Count) { throw 'Unexpected personal data or diagnostic files in release.' }
    foreach ($file in Get-ChildItem -LiteralPath $stage -Recurse -File) {
        $relative = $file.FullName.Substring($stage.Length + 1)
        if ((Get-FileHash -LiteralPath $file.FullName).Hash -ne (Get-FileHash -LiteralPath (Join-Path $verified $relative)).Hash) {
            throw "Archive verification failed: $relative"
        }
    }
    # Run checks on a copy so test output never enters the package.
    $checks = Join-Path $work 'checks'
    Copy-Item -LiteralPath $verified -Destination $checks -Recurse
    $checkList = @('--self-test')
    if ($SkipSmokeTest) { Write-Host 'Skipping --smoke-test (no OpenGL on this machine).' } else { $checkList += '--smoke-test' }
    # Each check writes its own results file; show it (and any error log) on failure.
    $resultFiles = @{ '--self-test' = 'self-test-results.txt'; '--smoke-test' = 'smoke-test-results.txt' }
    foreach ($check in $checkList) {
        Write-Host "Running $check..."
        $process = Start-Process -FilePath (Join-Path $checks 'EmpireModManager.exe') -ArgumentList $check -WorkingDirectory $checks -PassThru
        if (-not $process.WaitForExit(120000)) { $process.Kill(); throw "$check timed out." }
        $results = Join-Path $checks $resultFiles[$check]
        if ($process.ExitCode -ne 0) {
            foreach ($log in @($results, (Join-Path $checks 'error.log'))) {
                if (Test-Path -LiteralPath $log) { Write-Host "--- $(Split-Path -Leaf $log)"; Write-Host (Get-Content -LiteralPath $log -Raw) }
            }
            throw "$check failed with exit code $($process.ExitCode); inspect $checks"
        }
        if (-not (Test-Path -LiteralPath $results)) { throw "$check passed but wrote no $($resultFiles[$check])." }
        Write-Host "$check passed."
    }
    $archive = Join-Path $releaseRoot "$name.zip"
    Move-Item -LiteralPath $candidate -Destination $archive -Force
    $checksum = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    "$checksum  $name.zip" | Set-Content -LiteralPath "$archive.sha256" -Encoding ascii
    Write-Host "Verified release: $archive"
    Write-Host "Check results: $checks"
} finally {
    Pop-Location
}
