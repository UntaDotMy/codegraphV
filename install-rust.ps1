# Install codegraphV (the Rust rewrite of codegraph) from a GitHub Release (Windows x64 and arm64).
#
#   irm https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.ps1 | iex
#
# Options (environment variables, so the one-liner above can use them too):
#   CODEGRAPHV_VERSION      release tag to install, for example v0.0.2 (default: latest)
#   CODEGRAPHV_INSTALL_DIR  where codegraphV.exe goes (default: %LOCALAPPDATA%\codegraphV\bin)
# The download is checked against the release's SHA256SUMS, and the temporary files are
# deleted afterwards. The install folder is added to your user PATH.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$repo = 'UntaDotMy/codegraphV'

# "latest" comes from the releases/latest web redirect first: the unauthenticated API is
# limited to 60 requests an hour per IP.
function Get-LatestTag {
    try {
        $r = Invoke-WebRequest "https://github.com/$repo/releases/latest" -Method Head -UseBasicParsing
        $uri = if ($r.BaseResponse.ResponseUri) { $r.BaseResponse.ResponseUri } else { $r.BaseResponse.RequestMessage.RequestUri }
        if ("$uri" -match '/releases/tag/([^/]+)$') { return $Matches[1] }
    } catch {}
    # Both lookups can fail (a 403 once the API's hourly limit is spent): the caller then stops with
    # its own message instead of the raw HTTP error.
    try {
        (Invoke-RestMethod "https://api.github.com/repos/$repo/releases/latest" -Headers @{ 'User-Agent' = 'codegraphV-install' }).tag_name
    } catch {}
}
# The native architecture, never the emulated one: an x64 PowerShell on arm64 Windows
# reports PROCESSOR_ARCHITECTURE=AMD64 with PROCESSOR_ARCHITEW6432=ARM64, and must get
# the arm64 archive. Anything else fails closed instead of downloading a wrong binary.
function Get-ReleaseArch {
    param(
        [string]$Architecture = $env:PROCESSOR_ARCHITECTURE,
        [string]$Wow64Architecture = $env:PROCESSOR_ARCHITEW6432
    )
    $native = if ($Wow64Architecture) { $Wow64Architecture } else { $Architecture }
    switch ("$native".ToUpperInvariant()) {
        'AMD64' { return 'x64' }
        'ARM64' { return 'arm64' }
        default { throw "Unsupported Windows CPU '$native'; nothing was installed." }
    }
}
# `codegraph upgrade` of codegraph v0.0.1 (before the rename) runs this script with the old
# variable names. It gets codegraphV in codegraphV's own folder, then a migrate of its setup.
$legacy = $env:CODEGRAPH_INSTALL_DIR -and -not $env:CODEGRAPHV_INSTALL_DIR
$version = $env:CODEGRAPHV_VERSION
if (-not $version -and $legacy) { $version = $env:CODEGRAPH_VERSION }
if (-not $version) { $version = Get-LatestTag }
if (-not $version) { throw 'Could not find the latest release; set CODEGRAPHV_VERSION (for example v0.0.2).' }
if ($version -notlike 'v*') { $version = "v$version" }
$dir = $env:CODEGRAPHV_INSTALL_DIR
if (-not $dir) { $dir = Join-Path $env:LOCALAPPDATA 'codegraphV\bin' }

$name = "codegraphV-$version-windows-$(Get-ReleaseArch)"
$base = "https://github.com/$repo/releases/download/$version"
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("codegraphV-install-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force $tmp | Out-Null
$staged = $null
try {
    # The verified-install marker's state, for putting it back if the swap fails.
    $marker = $null
    $markerWritten = $false
    $swapped = $false
    $previousMarker = $null
    $installLock = $null
    $installLockStream = $null
    # One installer at a time, as install-rust.sh's mkdir lock: the lock file is
    # created with CreateNew, so exactly one installer wins it, and the stream is held
    # open for the whole install. A crashed run leaves the file; take it over after
    # ten minutes, so a failure never deadlocks later installs. The finally below
    # releases only a lock this run actually took.
    New-Item -ItemType Directory -Force $dir | Out-Null
    $resolvedDir = (Resolve-Path -LiteralPath $dir).ProviderPath
    $installLock = Join-Path $resolvedDir '.codegraphV.install.lock'
    try {
        $installLockStream = [IO.File]::Open($installLock, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    } catch [IO.IOException] {
        $lockItem = Get-Item -LiteralPath $installLock -ErrorAction SilentlyContinue
        if (-not $lockItem) { throw }
        if ($lockItem.LastWriteTimeUtc -lt [DateTime]::UtcNow.AddMinutes(-10)) {
            Remove-Item -LiteralPath $installLock -Force -ErrorAction SilentlyContinue
            try {
                $installLockStream = [IO.File]::Open($installLock, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
            } catch [IO.IOException] {
                throw "Another codegraphV install is in progress ($installLock). Retry when it finishes."
            }
        } else {
            throw "Another codegraphV install is in progress ($installLock). Retry when it finishes."
        }
    }
    $lockBytes = [Text.Encoding]::UTF8.GetBytes("$PID`n")
    $installLockStream.Write($lockBytes, 0, $lockBytes.Length)
    $installLockStream.Flush()
    Write-Host "Downloading codegraphV $version..."
    Invoke-WebRequest "$base/$name.zip" -OutFile "$tmp\$name.zip"
    Invoke-WebRequest "$base/SHA256SUMS" -OutFile "$tmp\SHA256SUMS"
    $checksumEntries = @(Get-Content -LiteralPath "$tmp\SHA256SUMS" | Where-Object { $_ -match "\s\*?$name\.zip$" })
    if ($checksumEntries.Count -ne 1) { throw "SHA256SUMS has no single checksum entry for $name.zip; nothing was installed." }
    $expected = $checksumEntries[0] -replace '\s.*$', ''
    if ($expected -notmatch '^[0-9a-fA-F]{64}$') { throw "SHA256SUMS entry for $name.zip is not a SHA-256 hash; nothing was installed." }
    $actual = (Get-FileHash -LiteralPath "$tmp\$name.zip" -Algorithm SHA256).Hash.ToLower()
    if (-not $expected -or $expected.ToLower() -ne $actual) { throw "Checksum mismatch for $name.zip; nothing was installed." }
    if ($env:CODEGRAPHV_SKIP_ATTESTATION -eq '1') {
        Write-Warning "CODEGRAPHV_SKIP_ATTESTATION=1 set; provenance NOT verified for $name.zip (checksum only)."
    } else {
        $ghExe = if ($env:CODEGRAPHV_GH) { $env:CODEGRAPHV_GH } else { 'gh' }
        $ghCommand = Get-Command $ghExe -ErrorAction SilentlyContinue
        if (-not $ghCommand) {
            throw "GitHub CLI (gh) is required to verify the release attestation; nothing was installed. Install gh (https://cli.github.com), or set CODEGRAPHV_SKIP_ATTESTATION=1 to skip provenance verification explicitly."
        }
        & $ghCommand.Source attestation verify "$tmp\$name.zip" -R 'UntaDotMy/codegraphV' --signer-workflow 'UntaDotMy/codegraphV/.github/workflows/rust-release.yml'
        if ($LASTEXITCODE -ne 0) { throw "Attestation verification failed for $name.zip; nothing was installed." }
    }
    Expand-Archive -LiteralPath "$tmp\$name.zip" -DestinationPath $tmp

    $target = Join-Path $dir 'codegraphV.exe'
    # Copies earlier upgrades moved aside, and stage files a failed run left behind.
    Get-ChildItem -LiteralPath $dir -Filter 'codegraphV.exe.old*' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
    Get-ChildItem -LiteralPath $dir -Filter '.codegraphV-*.new.exe' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
    Get-ChildItem -LiteralPath $dir -Filter '.codegraphV-*.sha256' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
    # Finish the potentially failing copy while the current executable is still in place.
    # The staged file is on the destination filesystem, so the final swap is a rename.
    $staged = Join-Path $dir (".codegraphV-" + [guid]::NewGuid() + '.new.exe')
    Copy-Item -LiteralPath "$tmp\$name\codegraphV.exe" -Destination $staged
    # Name the checked binary beside the install before it goes in place: a running MCP daemon
    # hands its sessions only to the binary whose sha256 this names (codegraphV.sha256).
    # [IO.File] resolves a relative path against the process directory, not $PWD: use the full one.
    # Its UTF-8 has no BOM, which the daemon's reader needs (Set-Content's utf8 in 5.1 adds one).
    $markerDir = $resolvedDir
    $marker = Join-Path $markerDir 'codegraphV.sha256'
    if (Test-Path -LiteralPath $marker) { $previousMarker = [IO.File]::ReadAllText($marker) }
    $markerTemp = Join-Path $markerDir (".codegraphV-" + [guid]::NewGuid() + '.sha256')
    [IO.File]::WriteAllText($markerTemp, (Get-FileHash -LiteralPath $staged -Algorithm SHA256).Hash.ToLower() + "`n")
    Move-Item -LiteralPath $markerTemp -Destination $marker -Force
    $markerWritten = $true
    # Ask the current binary its version while it is still named codegraphV.exe: once it
    # is kept as codegraphV.exe.prev, PowerShell cannot run it at all (`.prev` is not a
    # PATHEXT extension), so the version record below could never be written. A binary
    # that cannot run records nothing, exactly as before.
    $previousVersion = $null
    if (Test-Path -LiteralPath $target) {
        try { $previousVersion = (& $target --version) } catch {}
    }
    # A running codegraphV (an MCP server) locks its exe; Windows still lets it be renamed.
    $aside = "$target.old"
    if (Test-Path -LiteralPath $aside) { $aside = "$target.old-$([DateTime]::UtcNow.Ticks)" }
    if (Test-Path -LiteralPath $target) { Move-Item -LiteralPath $target -Destination $aside -Force }
    try {
        Move-Item -LiteralPath $staged -Destination $target -Force
        $swapped = $true
    } catch {
        if ((Test-Path -LiteralPath $aside) -and -not (Test-Path -LiteralPath $target)) {
            Move-Item -LiteralPath $aside -Destination $target -Force
        }
        throw
    }
    # Keep the previous binary for rollback: a bad upgrade can be reverted by renaming it back
    # (`codegraphV upgrade --rollback`, which also stops auto-upgrade reinstalling the bad
    # version). The previous marker names the old binary's sha256, and the version is recorded
    # beside it: after a rollback those records, with the restored marker, prove the rolled-back
    # state so running sessions can hand back to the previous binary when it supports that.
    # Replacing them here is also what ends that exception after a successful upgrade.
    # Clear the stale kept binary and its markers first (as install-rust.sh does): if
    # keeping this upgrade's previous binary fails, no stale one survives for rollback
    # to restore a superseded version.
    Remove-Item -LiteralPath (Join-Path $dir 'codegraphV.exe.prev') -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath (Join-Path $dir 'codegraphV.exe.prev.version') -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath (Join-Path $dir 'codegraphV.exe.prev.sha256') -Force -ErrorAction SilentlyContinue
    $prev = Join-Path $dir 'codegraphV.exe.prev'
    if (Test-Path -LiteralPath $aside) {
        Move-Item -LiteralPath $aside -Destination $prev -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $prev) {
            if ($previousVersion) { [IO.File]::WriteAllText((Join-Path $markerDir 'codegraphV.exe.prev.version'), "$previousVersion`n") }
            if ($null -ne $previousMarker) { [IO.File]::WriteAllText((Join-Path $markerDir 'codegraphV.exe.prev.sha256'), $previousMarker) }
        }
    }
} finally {
    # The binary did not go in place: the marker goes back to what it named before.
    # This restore (and the cleanup below) still happens under the install lock: the
    # lock is released last, so no second installer can start while the marker is
    # mid-restore and then have this run overwrite the marker it just wrote. The
    # nested finally guarantees that release even if the restore itself throws
    # (marker replaced by a directory, read-only, locked): without it the lock
    # file would survive and block later installs until the stale takeover.
    try {
        if ($markerWritten -and -not $swapped) {
            if ($null -ne $previousMarker) { [IO.File]::WriteAllText($marker, $previousMarker) }
            else { Remove-Item -LiteralPath $marker -Force -ErrorAction SilentlyContinue }
        }
        if ($staged) { Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue }
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    } finally {
        # Release the install lock this run took, success or failure alike, last of all.
        if ($installLockStream) {
            $installLockStream.Dispose()
            Remove-Item -LiteralPath $installLock -Force -ErrorAction SilentlyContinue
        }
    }
}

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (-not (($userPath -split ';') -contains $dir)) {
    [Environment]::SetEnvironmentVariable('Path', ($userPath.TrimEnd(';') + ";$dir").TrimStart(';'), 'User')
    Write-Host "Added $dir to your user PATH (open a new terminal to use it)."
}
$env:Path = "$dir;$env:Path"
Write-Host "Installed $(& $target --version) to $target"
if ($legacy) {
    Write-Host "codegraph is now called codegraphV. Moving your agents and indexes over (codegraphV migrate)..."
    & $target migrate --yes
    Write-Host "From now on run 'codegraphV' (in a new terminal). The old 'codegraph upgrade' may now report that codegraph.exe does not report $version; that is expected, because codegraphV.exe replaced it."
} elseif (Get-Command codegraph -ErrorAction SilentlyContinue) {
    # The original codegraph (npm @colbymchenry/codegraph, or codegraph v0.0.1 of this fork).
    Write-Host "Found the original codegraph. Next: run 'codegraphV migrate' to move your agents and indexes over."
} else {
    Write-Host "Next: run 'codegraphV install' to connect Claude Code, Cursor, Codex or opencode."
}
