# Exercise the real Windows install/copy/swap block with local downloads and injected I/O
# failures. The script's PATH/registry changes and network discovery are never executed.
$ErrorActionPreference = 'Stop'
$installScript = Join-Path $PSScriptRoot '..\install-rust.ps1'
$parseTokens = $null
$parseErrors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $installScript), [ref]$parseTokens, [ref]$parseErrors)
if ($parseErrors.Count) { throw "Installer parse errors: $parseErrors" }
$archFn = $ast.EndBlock.Statements | Where-Object { $_ -is [Management.Automation.Language.FunctionDefinitionAst] -and $_.Name -eq 'Get-ReleaseArch' } | Select-Object -First 1
if (-not $archFn) { throw 'Get-ReleaseArch not found in the installer' }
. ([scriptblock]::Create($archFn.Extent.Text))
if ((Get-ReleaseArch 'AMD64' '') -ne 'x64') { throw 'AMD64 must select the x64 archive' }
if ((Get-ReleaseArch 'ARM64' '') -ne 'arm64') { throw 'ARM64 must select the arm64 archive' }
if ((Get-ReleaseArch 'AMD64' 'ARM64') -ne 'arm64') { throw 'x64 PowerShell on arm64 Windows must select the arm64 archive' }
$archCaught = $null
try { Get-ReleaseArch 'x86' '' | Out-Null } catch { $archCaught = $_ }
if (-not $archCaught -or "$archCaught" -notlike '*Unsupported Windows CPU*') { throw "Unsupported CPU must fail closed: $archCaught" }
Write-Output 'release-arch-selection: passed'
$block = $ast.EndBlock.Statements | Where-Object { $_ -is [Management.Automation.Language.TryStatementAst] } | Select-Object -First 1
if (-not $block) { throw 'Installer copy/swap block not found' }
$installBlock = [scriptblock]::Create($block.Extent.Text)
# The install lock is released last in the finally: the marker restore and the
# staging cleanup happen under it, so a second installer cannot start mid-restore.
$finallyText = $block.Finally.Extent.Text
$lockReleaseAt = $finallyText.IndexOf('$installLockStream.Dispose()')
if ($lockReleaseAt -lt 0 -or $lockReleaseAt -lt $finallyText.IndexOf('[IO.File]::WriteAllText($marker') -or
    $lockReleaseAt -lt $finallyText.IndexOf('Remove-Item -LiteralPath $tmp')) {
    throw 'Install lock is not released last in the finally'
}
Write-Output 'lock-released-last: passed'
# ...but last must not mean "only if the restore succeeds": the restore and
# cleanup sit in a nested try whose finally releases the lock, so a throwing
# marker restore cannot leave the lock file behind to block later installs.
$nestedFinallyAt = $finallyText.IndexOf('} finally {')
if ($nestedFinallyAt -lt 0 -or $nestedFinallyAt -lt $finallyText.IndexOf('[IO.File]::WriteAllText($marker') -or
    $lockReleaseAt -lt $nestedFinallyAt) {
    throw 'Install lock release is not guaranteed by a nested finally'
}
Write-Output 'lock-release-guaranteed: passed'
# The previous version is captured from codegraphV.exe before it is moved aside:
# PowerShell cannot run the kept codegraphV.exe.prev (`.prev` is not in PATHEXT),
# so asking it afterwards would never write .prev.version on a real Windows box.
$blockText = $block.Extent.Text
if ($blockText.Contains('& $prev --version')) { throw 'Previous version is asked of the .prev file, which PowerShell cannot run' }
$captureAt = $blockText.IndexOf('& $target --version')
$moveAsideAt = $blockText.IndexOf('Move-Item -LiteralPath $target -Destination $aside')
if ($captureAt -lt 0 -or $moveAsideAt -lt 0 -or $captureAt -gt $moveAsideAt) {
    throw 'Previous version is not captured before the target is moved aside'
}
Write-Output 'prev-version-captured-before-rename: passed'
$testTempBase = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$testRoot = Join-Path $testTempBase ('codegraphV-install-test-[literal]-' + [guid]::NewGuid())
New-Item -ItemType Directory -Path $testRoot | Out-Null

# @param Uri - download URL the installer asked for.
# @param OutFile - local file the stand-in writes.
function Invoke-WebRequest {
    param([string]$Uri, [string]$OutFile)
    if ($Uri.EndsWith('/SHA256SUMS')) {
        if ($scenario -eq 'checksum-missing') {
            [IO.File]::WriteAllText($OutFile, "$('0' * 64)  codegraphV-$version-windows-arm64.zip`n")
        } else {
            $hash = (Get-FileHash -LiteralPath (Join-Path $tmp "$name.zip") -Algorithm SHA256).Hash.ToLower()
            [IO.File]::WriteAllText($OutFile, "$hash  $name.zip`n")
        }
    } else {
        [IO.File]::WriteAllText($OutFile, 'local archive payload')
    }
}
function Expand-Archive {
    param([string]$LiteralPath, [string]$DestinationPath)
    $package = Join-Path $DestinationPath $name
    New-Item -ItemType Directory -Path $package | Out-Null
    [IO.File]::WriteAllText((Join-Path $package 'codegraphV.exe'), 'replacement binary')
}
function Copy-Item {
    [CmdletBinding()]
    param([string]$LiteralPath, [string]$Destination)
    if ($scenario -eq 'copy-fails') { throw 'injected copy failure' }
    Microsoft.PowerShell.Management\Copy-Item @PSBoundParameters
}
function Move-Item {
    [CmdletBinding()]
    param([string]$LiteralPath, [string]$Destination, [switch]$Force)
    if ($scenario -like 'swap-fails*' -and $LiteralPath -eq $staged) { throw 'injected swap failure' }
    if ($scenario -eq 'rename-fails' -and $LiteralPath -eq $target) { throw 'injected rename failure' }
    Microsoft.PowerShell.Management\Move-Item @PSBoundParameters
}
$ghStub = Join-Path $testRoot 'gh-stub.cmd'
[IO.File]::WriteAllText($ghStub, "@echo %* >> `"%CODEGRAPHV_TEST_GH_LOG%`"`r`n@exit /b %CODEGRAPHV_TEST_GH_EXIT%`r`n")
$env:CODEGRAPHV_TEST_GH_LOG = Join-Path $testRoot 'gh.log'
try {
    foreach ($scenario in @('copy-fails', 'rename-fails', 'swap-fails', 'swap-fails-keeps-marker', 'lock-held', 'stale-lock', 'prev-version', 'attestation-fails', 'gh-missing', 'checksum-missing', 'attestation-verified', 'success')) {
        $env:CODEGRAPHV_GH = $ghStub
        $env:CODEGRAPHV_TEST_GH_EXIT = '0'
        Remove-Item Env:CODEGRAPHV_VERIFY_ATTESTATION -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $env:CODEGRAPHV_TEST_GH_LOG -ErrorAction SilentlyContinue
        if ($scenario -eq 'attestation-fails') { $env:CODEGRAPHV_TEST_GH_EXIT = '1' }
        if ($scenario -in @('attestation-fails', 'attestation-verified', 'gh-missing')) { $env:CODEGRAPHV_VERIFY_ATTESTATION = '1' }
        if ($scenario -eq 'gh-missing') { $env:CODEGRAPHV_GH = Join-Path $testRoot 'no-such-gh.exe' }
        $dir = Join-Path $testRoot $scenario
        $tmp = Join-Path $dir 'download'
        if (-not [IO.Path]::GetFullPath($tmp).StartsWith(
            ([IO.Path]::GetFullPath($testRoot) + [IO.Path]::DirectorySeparatorChar),
            [StringComparison]::OrdinalIgnoreCase)) { throw 'Download staging escaped the test root' }
        New-Item -ItemType Directory -Path $tmp -Force | Out-Null
        $target = Join-Path $dir 'codegraphV.exe'
        [IO.File]::WriteAllText($target, 'working original')
        $markerPath = Join-Path $dir 'codegraphV.sha256'
        if ($scenario -eq 'swap-fails-keeps-marker' -or $scenario -eq 'prev-version') { [IO.File]::WriteAllText($markerPath, "previous marker`n") }
        $lockPath = Join-Path $dir '.codegraphV.install.lock'
        if ($scenario -eq 'lock-held' -or $scenario -eq 'stale-lock') {
            [IO.File]::WriteAllText($lockPath, "other installer`n")
            if ($scenario -eq 'stale-lock') {
                (Get-Item -LiteralPath $lockPath).LastWriteTimeUtc = [DateTime]::UtcNow.AddMinutes(-11)
            }
        }
        # A real executable that answers --version, so the kept previous binary's
        # recorded version can be checked for content, not just existence.
        $usedCurl = $false
        if ($scenario -eq 'prev-version') {
            $curlExe = Join-Path $env:SystemRoot 'System32\curl.exe'
            if (Test-Path -LiteralPath $curlExe) {
                Copy-Item -LiteralPath $curlExe -Destination $target
                $usedCurl = $true
            }
        }
        $staged = $null
        $version = 'v9.8.7'
        $name = "codegraphV-$version-windows-x64"
        $base = 'https://example.invalid/local-only'
        $caught = $null
        try { . $installBlock } catch { $caught = $_ }
        if ($scenario -in @('success', 'stale-lock', 'prev-version', 'attestation-verified')) {
            if ($caught) { throw $caught }
            $expected = 'replacement binary'
        } elseif ($scenario -eq 'attestation-fails') {
            if (-not $caught -or "$caught" -notlike '*Attestation verification failed*') { throw "Wrong failure for ${scenario}: $caught" }
            $expected = 'working original'
        } elseif ($scenario -eq 'checksum-missing') {
            if (-not $caught -or "$caught" -notlike '*no single checksum entry*') { throw "Wrong failure for ${scenario}: $caught" }
            $expected = 'working original'
        } elseif ($scenario -eq 'gh-missing') {
            if (-not $caught -or "$caught" -notlike '*needs the GitHub CLI*') { throw "Wrong failure for ${scenario}: $caught" }
            $expected = 'working original'
        } elseif ($scenario -eq 'lock-held') {
            if (-not $caught -or "$caught" -notlike '*Another codegraphV install is in progress*') { throw "Wrong failure for ${scenario}: $caught" }
            $expected = 'working original'
        } else {
            if (-not $caught -or "$caught" -notlike '*injected*failure*') { throw "Wrong failure for ${scenario}: $caught" }
            $expected = 'working original'
        }
        if ([IO.File]::ReadAllText($target) -ne $expected) { throw "Executable not preserved for $scenario" }
        if (Test-Path -LiteralPath $tmp) { throw "Download staging leaked for $scenario" }
        # The marker names the binary in place after a success, and is what it was before a failure.
        $expectedMarker = switch ($scenario) {
            { $_ -in @('success', 'stale-lock', 'prev-version', 'attestation-verified') } { (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash.ToLower() + "`n" }
            'swap-fails-keeps-marker' { "previous marker`n" }
            default { $null }
        }
        $actualMarker = if (Test-Path -LiteralPath $markerPath) { [IO.File]::ReadAllText($markerPath) } else { $null }
        if ($actualMarker -ne $expectedMarker) { throw "Verified-install marker wrong for ${scenario}: $actualMarker" }
        # The install lock is released on success and on failure; a fresh lock held by
        # another installer is left exactly as it was, and a stale one is taken over
        # and then released, so no failure deadlocks later installs.
        if ($scenario -eq 'lock-held') {
            if (-not (Test-Path -LiteralPath $lockPath)) { throw "Another installer's lock was removed for $scenario" }
            Remove-Item -LiteralPath $lockPath -Force
        } elseif (Test-Path -LiteralPath $lockPath) {
            throw "Install lock leaked for $scenario"
        }
        # The kept previous binary and its records: content, not just names.
        $prevPath = Join-Path $dir 'codegraphV.exe.prev'
        $prevVersionPath = Join-Path $dir 'codegraphV.exe.prev.version'
        $prevShaPath = Join-Path $dir 'codegraphV.exe.prev.sha256'
        if ($scenario -in @('success', 'stale-lock', 'attestation-verified')) {
            if ([IO.File]::ReadAllText($prevPath) -ne 'working original') { throw "Previous binary not kept for $scenario" }
            # The text stand-in cannot run, so no version is recorded for it, and with
            # no previous marker there is no previous sha record either.
            if (Test-Path -LiteralPath $prevVersionPath) { throw "Previous version recorded for a binary that cannot run ($scenario)" }
            if (Test-Path -LiteralPath $prevShaPath) { throw "Previous sha recorded without a previous marker ($scenario)" }
        }
        if ($scenario -eq 'prev-version') {
            if (-not (Test-Path -LiteralPath $prevPath)) { throw 'Previous binary not kept for prev-version' }
            if ([IO.File]::ReadAllText($prevShaPath) -ne "previous marker`n") { throw 'Previous sha record wrong for prev-version' }
            if ($usedCurl) {
                $prevVersionBytes = [IO.File]::ReadAllBytes($prevVersionPath)
                $prevVersionText = [IO.File]::ReadAllText($prevVersionPath)
                if (-not $prevVersionText.StartsWith('curl ')) { throw "Previous version content wrong: $prevVersionText" }
                if ($prevVersionBytes.Length -ge 3 -and $prevVersionBytes[0] -eq 0xEF -and $prevVersionBytes[1] -eq 0xBB -and $prevVersionBytes[2] -eq 0xBF) { throw 'Previous version has a BOM' }
                if (-not $prevVersionText.EndsWith("`n")) { throw 'Previous version has no trailing newline' }
            }
        }
        if (Get-ChildItem -LiteralPath $dir -Force | Where-Object { $_.Name -ne 'codegraphV.exe' -and $_.Name -ne 'codegraphV.sha256' -and $_.Name -ne 'codegraphV.exe.prev' -and $_.Name -ne 'codegraphV.exe.prev.version' -and $_.Name -ne 'codegraphV.exe.prev.sha256' }) {
            throw "Swap staging or backup leaked for $scenario"
        }
        $ghLog = if (Test-Path -LiteralPath $env:CODEGRAPHV_TEST_GH_LOG) { [IO.File]::ReadAllText($env:CODEGRAPHV_TEST_GH_LOG) } else { '' }
        if ($scenario -in @('attestation-fails', 'attestation-verified')) {
            if ($ghLog -notlike '*attestation verify *codegraphV-v9.8.7-windows-x64.zip* -R UntaDotMy/codegraphV --signer-workflow UntaDotMy/codegraphV/.github/workflows/rust-release.yml*') {
                throw "Attestation verify arguments wrong for ${scenario}: $ghLog"
            }
        } elseif ($ghLog) {
            throw "The GitHub CLI ran without being asked for in ${scenario}: $ghLog"
        }
        Write-Output "${scenario}: passed"
    }
} finally {
    # This is the only recursive cleanup; verify the resolved path is our generated temp root.
    $resolved = [IO.Path]::GetFullPath($testRoot)
    if (-not $resolved.StartsWith($testTempBase, [StringComparison]::OrdinalIgnoreCase) -or
        [IO.Path]::GetFileName($resolved) -notlike 'codegraphV-install-test-*') {
        throw "Refusing cleanup outside the test temp directory: $resolved"
    }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
