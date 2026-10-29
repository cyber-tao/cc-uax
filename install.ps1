#
# cc-uax one-line installer for Windows (PowerShell).
#
#   irm https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.ps1 | iex
#
# Uninstall (remove the binary, PATH entry, and skills):
#   .\install.ps1 -Uninstall
#   $env:UNINSTALL='1'; irm https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.ps1 | iex
#
# What it does:
#   1. Resolves the latest release from GitHub
#   2. Downloads the x86_64 Windows archive (also runs on Windows 11 ARM via x64 emulation)
#   3. Verifies the published SHA-256 checksum and installs cc-uax.exe
#   4. Adds the install dir to the user PATH (idempotent)
#   5. Installs the cc-uax skill into Claude Code (~\.claude\skills),
#      Codex (~\.codex\skills), and the legacy Agents path (~\.agents\skills)
#
# Environment overrides (set before invoking):
#   $env:INSTALL_DIR   binary install location   (default: ~\AppData\Local\Programs\cc-uax)
#   $env:VERSION       specific release tag      (default: latest)
#   $env:NO_SKILL='1'        skip skill configuration
#   $env:UNINSTALL='1'       remove cc-uax instead of installing
#   $env:KEEP_BOTH='1'       if a cargo/dev copy exists, keep it (no prompt)
#   $env:REPLACE_OTHER='1'   if a cargo/dev copy exists, remove it (no prompt)
#
param(
    [switch]$Uninstall,
    [switch]$KeepBoth,
    [switch]$ReplaceOther
)
$ErrorActionPreference = 'Stop'
# Invoke-WebRequest's progress bar drastically throttles downloads on Windows PowerShell 5.1.
$ProgressPreference = 'SilentlyContinue'

$Repo = 'cyber-tao/cc-uax'
$InstallDir = if ($env:INSTALL_DIR) { $env:INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\cc-uax' }
$NoSkill = ($env:NO_SKILL -eq '1')
# $Uninstall binds for `.\install.ps1 -Uninstall`; the env var covers the piped `irm | iex` path.
$DoUninstall = $Uninstall -or ($env:UNINSTALL -eq '1')

function Write-Step($n, $msg) { Write-Host "`n[$n/5] $msg" -ForegroundColor Cyan }
function Write-Ok($msg)      { Write-Host "[OK] $msg" -ForegroundColor Green }
function Write-Info($msg)    { Write-Host ">> $msg" -ForegroundColor DarkGray }
function Write-WarnMsg($msg) { Write-Host "!! $msg" -ForegroundColor Yellow }
function Die($msg)           { Write-Host "[X] $msg" -ForegroundColor Red; exit 1 }

function Resolve-InstallDirectory([string]$Path) {
    $resolved = [IO.Path]::GetFullPath($Path)
    :resolve for ($hop = 0; $hop -lt 32; $hop++) {
        $current = $resolved
        $suffix = ''
        while ($current) {
            $item = Get-Item -LiteralPath $current -Force -ErrorAction SilentlyContinue
            if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -and $item.Target) {
                $target = @($item.Target)[0]
                if (-not [IO.Path]::IsPathRooted($target)) { $target = Join-Path (Split-Path -Parent $current) $target }
                $resolved = [IO.Path]::GetFullPath((Join-Path $target $suffix))
                continue resolve
            }
            $parent = Split-Path -Parent $current
            if (-not $parent -or $parent -eq $current) { break }
            $suffix = Join-Path (Split-Path -Leaf $current) $suffix
            $current = $parent
        }
        return $resolved.TrimEnd([IO.Path]::DirectorySeparatorChar, [IO.Path]::AltDirectorySeparatorChar)
    }
    throw "install directory contains a link cycle: $Path"
}

function Test-SamePath($a, $b) {
    if (-not $a -or -not $b) { return $false }
    return [string]::Equals(
        (Resolve-InstallDirectory $a),
        (Resolve-InstallDirectory $b),
        [StringComparison]::OrdinalIgnoreCase
    )
}

function Test-PathEntry([string]$Entry, [string]$Directory) {
    if (-not $Entry) { return $false }
    try { return (Test-SamePath ([Environment]::ExpandEnvironmentVariables($Entry.Trim('"'))) $Directory) }
    catch { return $false }
}

function Get-DefaultCargoBinDir {
    if ($env:CC_UAX_DEV_BIN) { return $env:CC_UAX_DEV_BIN }
    if ($env:CARGO_HOME) { return (Join-Path $env:CARGO_HOME 'bin') }
    return (Join-Path $env:USERPROFILE '.cargo\bin')
}

function Get-OtherInstallBins([string]$OurDir) {
    $found = @()
    $cargoBin = Get-DefaultCargoBinDir
    if (-not (Test-SamePath $cargoBin $OurDir)) {
        foreach ($name in @('cc-uax.exe', 'cc-uax')) {
            $p = Join-Path $cargoBin $name
            if (Test-Path -LiteralPath $p) { $found += (Resolve-Path -LiteralPath $p).Path }
        }
    }
    return $found | Select-Object -Unique
}

function Confirm-RemoveOther([string[]]$Others, [string]$Consequence) {
    $doReplace = $ReplaceOther -or ($env:REPLACE_OTHER -eq '1')
    $doKeep = $KeepBoth -or ($env:KEEP_BOTH -eq '1')
    if ($doReplace) { return $true }
    if ($doKeep) { return $false }
    Write-Host ''
    Write-WarnMsg 'Another cc-uax install is present:'
    foreach ($p in $Others) { Write-Host "    $p" }
    Write-Host $Consequence
    $redirected = $false
    try { $redirected = [Console]::IsInputRedirected } catch { $redirected = $true }
    if ($redirected) {
        Write-WarnMsg 'stdin is not a TTY; keeping both. Re-run with -ReplaceOther (or $env:REPLACE_OTHER=1) to remove the other copy.'
        return $false
    }
    $ans = Read-Host 'Uninstall the other copy? [y/N]'
    return ($ans -match '^[yY]([eE][sS])?$')
}

# Delete a skill destination without following a junction/symlink into whatever
# it points at. dev-install.ps1 links ~/.claude/skills/cc-uax to the checkout, and
# on Windows PowerShell 5.1 `Remove-Item -Recurse` on such a link deletes the
# *target's* contents -- the repository's skills/cc-uax/. The reparse point itself
# is removed with Directory.Delete, which never descends.
function Remove-SkillDest([string]$Dest) {
    $item = Get-Item -LiteralPath $Dest -Force -ErrorAction SilentlyContinue
    if (-not $item) { return }
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        [System.IO.Directory]::Delete($Dest)
        return
    }
    Remove-Item -LiteralPath $Dest -Recurse -Force
}

function Show-PathWinner {
    $cmd = Get-Command cc-uax -ErrorAction SilentlyContinue
    if ($cmd -and $cmd.Source) {
        Write-Host "PATH will run: $($cmd.Source)" -ForegroundColor DarkGray
    }
}

function Test-Candidate([string]$Path) {
    $versionText = & $Path --version
    if ($LASTEXITCODE -ne 0 -or "$versionText" -notmatch '^cc-uax\s+\S+') {
        throw "candidate self-check failed: $Path"
    }
}

# Rename backups beside their destinations so links retain their identity and
# a failed copy never destroys the previous installation. Cargo's shared
# registry is outside this file transaction; channel switches only own binaries.
function Backup-InstallPath([string]$Path) {
    $backup = "$Path.cc-uax-backup-$([Guid]::NewGuid().ToString('N'))"
    $exists = $null -ne (Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue)
    $transaction.Add(@{ Path = $Path; Backup = $backup; Existed = $exists })
    if ($exists) { Move-Item -LiteralPath $Path -Destination $backup }
}

function Remove-InstallPath([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if (-not $item) { return }
    if ($item.PSIsContainer) { Remove-SkillDest $Path }
    else { Remove-Item -LiteralPath $Path -Force }
}

function Undo-Install {
    for ($i = $transaction.Count - 1; $i -ge 0; $i--) {
        $entry = $transaction[$i]
        if ($entry.Existed -and -not (Get-Item -LiteralPath $entry.Backup -Force -ErrorAction SilentlyContinue)) { continue }
        try {
            Remove-InstallPath $entry.Path
            if ($entry.Existed) { Move-Item -LiteralPath $entry.Backup -Destination $entry.Path }
        } catch { Write-WarnMsg "rollback failed for $($entry.Path); backup: $($entry.Backup): $_" }
    }
    if ($pathChanged) {
        [Environment]::SetEnvironmentVariable('PATH', $savedUserPath, 'User')
        $env:PATH = $savedProcessPath
    }
}

function Complete-Install {
    foreach ($entry in $transaction) {
        if ($entry.Existed) {
            try { Remove-InstallPath $entry.Backup }
            catch { Write-WarnMsg "installed successfully; remove leftover backup $($entry.Backup): $_" }
        }
    }
}

# == uninstall ===============================================================
if ($DoUninstall) {
    Write-Host "`ncc-uax uninstall" -ForegroundColor Cyan
    $removed = $false

    $bin = Join-Path $InstallDir 'cc-uax.exe'
    if (Test-Path $bin) {
        Remove-Item $bin -Force
        Write-Ok "removed $bin"
        $removed = $true
        # Drop the install dir only if it is now empty.
        if ((Test-Path $InstallDir) -and -not (Get-ChildItem -Force $InstallDir)) {
            Remove-Item $InstallDir -Force
            Write-Ok "removed empty dir $InstallDir"
        }
    } else {
        Write-WarnMsg "binary not found: $bin"
    }

    # Reverse the install-time user PATH edit, but only when our dir is actually
    # present -- and keep unrelated (including empty) segments untouched.
    $userPath = [System.Environment]::GetEnvironmentVariable('PATH', 'User')
    if ($userPath -and ($userPath.Split(';') | Where-Object { Test-PathEntry $_ $InstallDir })) {
        $kept = $userPath.Split(';') | Where-Object { -not (Test-PathEntry $_ $InstallDir) }
        [System.Environment]::SetEnvironmentVariable('PATH', ($kept -join ';'), 'User')
        Write-Ok "removed $InstallDir from user PATH"
        $removed = $true
    }

    if ($NoSkill) {
        Write-WarnMsg 'NO_SKILL=1 -- leaving skills in place'
    } else {
        foreach ($dir in @(
                (Join-Path $env:USERPROFILE '.claude\skills\cc-uax'),
                (Join-Path $env:USERPROFILE '.codex\skills\cc-uax'),
                (Join-Path $env:USERPROFILE '.agents\skills\cc-uax')
            )) {
            if (Test-Path $dir) {
                Remove-SkillDest $dir
                Write-Ok "removed $dir"
                $removed = $true
            }
        }
    }

    Write-Host ''
    if ($removed) { Write-Host 'cc-uax uninstalled.' -ForegroundColor Green }
    else { Write-Host 'nothing to uninstall.' -ForegroundColor Yellow }
    Write-Host ''
    exit 0
}

$removeOther = $false
$otherBins = @(Get-OtherInstallBins $InstallDir)
if ($otherBins.Count -gt 0) {
    $consequence = @"
This installer prepends $InstallDir to User PATH, so the new release
binary will run instead of the cargo/dev copy. Keeping both leaves an
unused binary in ~/.cargo/bin. Uninstalling removes that binary;
this installer then refreshes skills.
"@
    if (Confirm-RemoveOther $otherBins $consequence) {
        $removeOther = $true
    } else {
        Write-WarnMsg 'keeping both -- the release copy will win on PATH after install.'
    }
}

# == [1/5] detect platform ===================================================
Write-Step 1 'Detecting platform'
# Windows release is x86_64-pc-windows-msvc; Windows 11 ARM runs it via x64 emulation.
$Target = 'x86_64-pc-windows-msvc'
$arch = $env:PROCESSOR_ARCHITECTURE
if ($arch -eq 'ARM64') {
    Write-WarnMsg "ARM64 Windows detected -- using x86_64 build via emulation."
} elseif ($arch -ne 'AMD64') {
    Die "unsupported arch: $arch (expected AMD64 or ARM64)"
}
Write-Ok "target=$Target  arch=$arch"

# == [2/5] resolve version ===================================================
Write-Step 2 'Resolving latest version'
if ($env:VERSION) {
    $Tag = if ($env:VERSION.StartsWith('v')) { $env:VERSION } else { "v$($env:VERSION)" }
} else {
    $apiUrl = "https://api.github.com/repos/$Repo/releases/latest"
    try {
        $release = Invoke-RestMethod -Uri $apiUrl -UseBasicParsing
        $Tag = $release.tag_name
    } catch {
        Die "cannot resolve latest release (network error or rate limited): $($_.Exception.Message)"
    }
}
if (-not $Tag) { Die 'empty release tag' }
$Version = $Tag.TrimStart('v')
Write-Ok "version=$Version ($Tag)"

# == [3/5] download ==========================================================
Write-Step 3 'Downloading'
$Archive = "cc-uax-${Target}-${Version}.zip"
$Url = "https://github.com/$Repo/releases/download/$Tag/$Archive"
$ChecksumUrl = "https://github.com/$Repo/releases/download/$Tag/SHA256SUMS"
Write-Info $Url
$Tmp = New-Item -ItemType Directory -Path (Join-Path $env:TEMP "cc-uax-install-$(Get-Random)") -Force
try {
    $ArchivePath = Join-Path $Tmp.FullName $Archive
    $ChecksumPath = Join-Path $Tmp.FullName 'SHA256SUMS'
    try {
        Invoke-WebRequest -Uri $Url -OutFile $ArchivePath -UseBasicParsing
        Invoke-WebRequest -Uri $ChecksumUrl -OutFile $ChecksumPath -UseBasicParsing
    } catch {
        Die "download or checksum fetch failed: $($_.Exception.Message)"
    }
    if (-not (Test-Path $ArchivePath)) { Die "archive not downloaded: $Archive" }
    $ChecksumText = Get-Content -Raw -LiteralPath $ChecksumPath
    $ArchivePattern = [regex]::Escape($Archive)
    $ChecksumMatch = [regex]::Match(
        [string]$ChecksumText,
        "(?m)^([0-9a-fA-F]{64})\s+\*?$ArchivePattern`r?$"
    )
    if (-not $ChecksumMatch.Success) { Die "checksum missing or invalid for $Archive" }
    $ExpectedHash = $ChecksumMatch.Groups[1].Value.ToLowerInvariant()
    $ActualHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $ArchivePath).Hash.ToLowerInvariant()
    if ($ActualHash -ne $ExpectedHash) { Die "checksum mismatch for $Archive" }
    Write-Ok "downloaded and verified $Archive"

    # == [4/5] install binary ====================================================
    Write-Step 4 'Installing binary'
    $Extract = Join-Path $Tmp.FullName 'extract'
    Expand-Archive -Path $ArchivePath -DestinationPath $Extract -Force
    $StagedExe = Join-Path $Extract "cc-uax-${Target}-${Version}\cc-uax.exe"
    if (-not (Test-Path $StagedExe)) { Die "cc-uax.exe not found in archive" }
    $StagedLicense = Join-Path $Extract "cc-uax-${Target}-${Version}\LICENSE"
    if (-not (Test-Path $StagedLicense)) { Die "LICENSE missing in archive" }

    $SkillSrc = Join-Path $Extract "cc-uax-${Target}-${Version}\skills\cc-uax"
    if (-not $NoSkill -and -not (Test-Path (Join-Path $SkillSrc 'SKILL.md'))) { Die 'SKILL.md missing in archive' }
    Test-Candidate $StagedExe

    $transaction = [Collections.Generic.List[object]]::new()
    $savedUserPath = [Environment]::GetEnvironmentVariable('PATH', 'User')
    $savedProcessPath = $env:PATH
    $pathChanged = $false
    try {
        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
        Backup-InstallPath (Join-Path $InstallDir 'cc-uax.exe')
        Copy-Item -LiteralPath $StagedExe -Destination (Join-Path $InstallDir 'cc-uax.exe') -Force
        Write-Ok "binary -> $InstallDir\cc-uax.exe"

        # Add to user PATH (idempotent)
        $userPath = [System.Environment]::GetEnvironmentVariable('PATH', 'User')
        if ($userPath -and ($userPath.Split(';') | Where-Object { Test-PathEntry $_ $InstallDir })) {
            Write-Ok "$InstallDir already on user PATH"
        } else {
            $newPath = if ($userPath) { "$InstallDir;$userPath" } else { $InstallDir }
            # Guard against the historical 2048-char limit for the User env var.
            if ($newPath.Length -gt 2048) {
                Write-WarnMsg "User PATH is too long to auto-modify; add $InstallDir manually."
            } else {
                $pathChanged = $true
                [System.Environment]::SetEnvironmentVariable('PATH', $newPath, 'User')
                # Reflect in the current process so `cc-uax` works in this session.
                $env:PATH = "$InstallDir;$env:PATH"
                Write-Ok "added $InstallDir to user PATH"
            }
        }

        # == [5/5] configure skills ==================================================
        Write-Step 5 'Configuring agent skills'
        if ($NoSkill) {
            Write-WarnMsg 'NO_SKILL=1 -- skipping skill configuration'
        } else {
            foreach ($dir in @(
                    (Join-Path $env:USERPROFILE '.claude\skills\cc-uax'),
                    (Join-Path $env:USERPROFILE '.codex\skills\cc-uax'),
                    (Join-Path $env:USERPROFILE '.agents\skills\cc-uax')
                )) {
                New-Item -ItemType Directory -Force -Path (Split-Path -Parent $dir) | Out-Null
                Backup-InstallPath $dir
                Copy-Item -LiteralPath $SkillSrc -Destination $dir -Recurse -Force
                Write-Ok "skill -> $dir"
            }
        }

        Test-Candidate (Join-Path $InstallDir 'cc-uax.exe')
        if ($removeOther) {
            foreach ($bin in $otherBins) { Backup-InstallPath $bin }
        }
        Test-Candidate (Join-Path $InstallDir 'cc-uax.exe')
    } catch {
        Undo-Install
        throw
    }
    Complete-Install

} finally {
    Remove-Item -LiteralPath $Tmp.FullName -Recurse -Force -ErrorAction SilentlyContinue
}
# == summary =================================================================
Write-Host ""
Write-Host "cc-uax $Version installed." -ForegroundColor Green
Show-PathWinner
Write-Host "Open a NEW terminal, then run:  cc-uax --version" -ForegroundColor DarkGray
Write-Host ""
