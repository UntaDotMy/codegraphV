param(
    [ValidateSet('Debug','Release')][string]$Profile = 'Release',
    [string]$OutputDirectory,
    [switch]$SkipTests
)
$ErrorActionPreference = 'Stop'
$workspaceRoot = Split-Path -Parent $PSScriptRoot
Push-Location $workspaceRoot
try {
    if (-not $SkipTests) {
        cargo test --workspace
        if ($LASTEXITCODE -ne 0) { throw 'Rust workspace tests failed.' }
    }
    $buildArguments = @('build', '-p', 'codegraph-cli')
    $buildProfileDirectory = 'debug'
    if ($Profile -eq 'Release') { $buildArguments += '--release'; $buildProfileDirectory = 'release' }
    cargo @buildArguments
    if ($LASTEXITCODE -ne 0) { throw 'Native CLI build failed.' }
    if (-not $OutputDirectory) { $OutputDirectory = Join-Path $workspaceRoot 'target/native-bundle' }
    $bundleRoot = [IO.Path]::GetFullPath($OutputDirectory)
    New-Item -ItemType Directory -Force -Path $bundleRoot | Out-Null
    $binaryName = if ($IsWindows -or $env:OS -eq 'Windows_NT') { 'codegraph.exe' } else { 'codegraph' }
    Copy-Item -LiteralPath (Join-Path $workspaceRoot "target/$buildProfileDirectory/$binaryName") -Destination (Join-Path $bundleRoot $binaryName)
    Copy-Item -LiteralPath (Join-Path $workspaceRoot 'LICENSE') -Destination $bundleRoot
    $artifactFiles = @($binaryName, 'LICENSE')
    $manifestFiles = foreach ($relativePath in $artifactFiles) {
        $artifactPath = Join-Path $bundleRoot $relativePath
        if (-not (Test-Path -LiteralPath $artifactPath -PathType Leaf)) { throw "Missing release asset: $relativePath" }
        @{ path = $relativePath; sha256 = (Get-FileHash -LiteralPath $artifactPath -Algorithm SHA256).Hash.ToLowerInvariant(); size = (Get-Item -LiteralPath $artifactPath).Length }
    }
    @{ runtime = 'rust'; profile = $Profile; files = @($manifestFiles) } | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $bundleRoot 'manifest.json') -Encoding utf8
    Write-Output "Native bundle: $bundleRoot"
} finally { Pop-Location }
