#
# cc-uax dev installer (Windows / PowerShell) -- rebuild from source and refresh local skills.
#
# Usage:
#   .\dev-install.ps1               build + install, link skills into agent homes
#   .\dev-install.ps1 -Uninstall    remove the installed binary and skill links
#
# What it does:
#   1. cargo build -p cc-uax-cli --release --locked (incremental)
#   2. Copies target\release\cc-uax.exe into ~\.cargo\bin (override with INSTALL_DIR)
#   3. Junctions skills\cc-uax into Claude Code (~\.claude\skills\cc-uax),
#      Codex (~\.codex\skills\cc-uax), and legacy Agents (~\.agents\skills\cc-uax)
#
# Environment overrides (set before invoking):
#   $env:INSTALL_DIR         binary install location   (default: $CARGO_HOME\bin)
#   $env:CC_UAX_HOME         skill home root           (default: $env:USERPROFILE)
#   $env:NO_SKILL='1'       leave skills unchanged (install and uninstall)
#   $env:UNINSTALL='1'       remove cc-uax instead of installing
#   $env:KEEP_BOTH='1'       if a release copy exists, keep it (no prompt)
#   $env:REPLACE_OTHER='1'   if a release copy exists, remove it (no prompt)
#
# This is a local development helper. For the end-user release installer, see install.ps1.
#
param(
    [switch]$Uninstall,
    [switch]$KeepBoth,
    [switch]$ReplaceOther
)
$ErrorActionPreference = 'Stop'

function Write-Step($n, $msg) { Write-Host "`n[$n/2] $msg" -ForegroundColor Cyan }
function Write-Ok($msg)      { Write-Host "[OK] $msg" -ForegroundColor Green }
function Write-Info($msg)    { Write-Host ">> $msg" -ForegroundColor DarkGray }
function Write-WarnMsg($msg) { Write-Host "!! $msg" -ForegroundColor Yellow }
function Die($msg)           { throw $msg }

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

function Get-DefaultReleaseDir {
    if ($env:CC_UAX_RELEASE_DIR) { return $env:CC_UAX_RELEASE_DIR }
    return (Join-Path $env:LOCALAPPDATA 'Programs\cc-uax')
}

function Get-OtherInstallBins([string]$OurDir) {
    $found = @()
    $releaseDir = Get-DefaultReleaseDir
    if (-not (Test-SamePath $releaseDir $OurDir)) {
        foreach ($name in @('cc-uax.exe', 'cc-uax')) {
            $p = Join-Path $releaseDir $name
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

function Show-PathWinner {
    $cmd = Get-Command cc-uax -ErrorAction SilentlyContinue
    if ($cmd -and $cmd.Source) {
        Write-Host "PATH will run: $($cmd.Source)" -ForegroundColor DarkGray
    }
}

function Get-SkillHome {
    if ($env:CC_UAX_HOME) { return $env:CC_UAX_HOME }
    return $env:USERPROFILE
}

function Get-BinDir {
    if ($env:INSTALL_DIR) { return $env:INSTALL_DIR }
    if ($env:CARGO_HOME) { return (Join-Path $env:CARGO_HOME 'bin') }
    return (Join-Path $env:USERPROFILE '.cargo\bin')
}

function Get-SkillDests([string]$SkillHome) {
    @(
        (Join-Path $SkillHome '.claude\skills\cc-uax'),
        (Join-Path $SkillHome '.codex\skills\cc-uax'),
        (Join-Path $SkillHome '.agents\skills\cc-uax')
    )
}

function Get-CargoTargetDir {
    if ($env:CARGO_TARGET_DIR) { return $env:CARGO_TARGET_DIR }
    $meta = cargo metadata --format-version 1 --no-deps --offline --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml') | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or -not $meta.target_directory) {
        return (Join-Path $PSScriptRoot 'target')
    }
    return $meta.target_directory
}

# Delete a skill destination without following a junction/symlink into the repo.
function Remove-SkillDest([string]$Dest) {
    $item = Get-Item -LiteralPath $Dest -Force -ErrorAction SilentlyContinue
    if (-not $item) { return }
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        [System.IO.Directory]::Delete($Dest)
        return
    }
    Remove-Item -LiteralPath $Dest -Recurse -Force
}

function Install-SkillLink([string]$Dest, [string]$Src) {
    $parent = Split-Path -Parent $Dest
    New-Item -ItemType Directory -Force -Path $parent | Out-Null
    if (Test-Path -LiteralPath $Dest) { Remove-SkillDest $Dest }
    New-Item -ItemType Junction -Path $Dest -Target $Src | Out-Null
}

# A sidecar beside the destination participates in the same rename/rollback
# transaction. A modified or unrecognized installation is never uninstalled.
function Get-Owner([string]$Path) {
    $marker = Get-Item -LiteralPath "$Path.cc-uax-owner" -Force -ErrorAction SilentlyContinue
    if (-not $marker -or $marker.PSIsContainer -or ($marker.Attributes -band [IO.FileAttributes]::ReparsePoint)) { return '' }
    return [IO.File]::ReadAllText($marker.FullName).TrimEnd()
}

function Set-Owner([string]$Path, [string]$Owner) {
    $marker = "$Path.cc-uax-owner"
    if ((Get-Item -LiteralPath $marker -Force -ErrorAction SilentlyContinue) -and
        (Get-Owner $Path) -notmatch '^(dev|(dev|release) [0-9A-Fa-f]{64}( path .+)?)$') {
        throw "refusing to replace unrecognized owner file: $marker"
    }
    Backup-InstallPath $marker
    [IO.File]::WriteAllText($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($marker), $Owner)
}

function Get-BinaryOwner([string]$Path, [string]$Channel) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if (-not $item -or $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { return '' }
    $state = Get-Owner $Path
    if ($state -notmatch "^$Channel [0-9A-Fa-f]{64}( path .+)?$") { return '' }
    $hash = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    if ($state.Split(' ')[1] -ne $hash) { return '' }
    # A copied executable and marker cannot grant ownership of a different PATH entry.
    if ($state -match ' path (.+)$' -and (Test-SamePath $Matches[1] (Split-Path -Parent $item.FullName))) {
        return "$Channel $hash path"
    }
    return "$Channel $hash"
}

# Remove just one literal entry we originally prepended. Equivalent paths
# added by the user later (including aliases) are not ours.
function Remove-OwnedPath([string]$Value, [string]$Directory) {
    $removed = $false
    $remaining = foreach ($entry in $Value.Split(';')) {
        if (-not $removed -and ($entry.Replace('/', '\') -eq $Directory.Replace('/', '\'))) {
            $removed = $true
        } else { $entry }
    }
    return ($remaining -join ';')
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

$DoUninstall = $Uninstall -or ($env:UNINSTALL -eq '1')
$NoSkill = ($env:NO_SKILL -eq '1')
$SkillHome = Get-SkillHome
$BinDir = Get-BinDir
$SkillSrc = Join-Path $PSScriptRoot 'skills\cc-uax'
$CliDir = Join-Path $PSScriptRoot 'crates\cc-uax-cli'

# == uninstall ===============================================================
if ($DoUninstall) {
    $bin = Join-Path $BinDir 'cc-uax.exe'
    $owner = Get-BinaryOwner $bin 'dev'
    if ($owner) {
        Remove-Item -LiteralPath $bin -Force
        Remove-Item -LiteralPath "$bin.cc-uax-owner" -Force
        Write-Ok "removed $bin"
    } elseif (Test-Path -LiteralPath $bin) {
        Write-WarnMsg "keeping unowned or modified binary: $bin"
    }
    if (-not $NoSkill) {
        foreach ($dir in (Get-SkillDests $SkillHome)) {
            $item = Get-Item -LiteralPath $dir -Force -ErrorAction SilentlyContinue
            if (-not $item) { continue }
            $state = Get-Owner $dir
            $owned = $state -eq 'dev' -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -and (Test-SamePath $dir $SkillSrc)
            if ($owned) {
                Remove-SkillDest $dir
                Remove-Item -LiteralPath "$dir.cc-uax-owner" -Force
                Write-Ok "removed $dir"
            } else { Write-WarnMsg "keeping unowned or modified skill: $dir" }
        }
    }
    return
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Die 'cargo not found on PATH -- install Rust first'
}
if (-not $NoSkill -and -not (Test-Path -LiteralPath (Join-Path $SkillSrc 'SKILL.md'))) {
    Die "skill source not found: $SkillSrc"
}
if (-not (Test-Path -LiteralPath (Join-Path $CliDir 'Cargo.toml'))) {
    Die "CLI package not found: $CliDir\Cargo.toml"
}

if (-not $NoSkill) { $SkillSrc = (Resolve-Path -LiteralPath $SkillSrc).Path }

$removeOther = $false
$otherBins = @(Get-OtherInstallBins $BinDir)
if ($otherBins.Count -gt 0) {
    $consequence = @"
PATH order determines whether cc-uax runs the release or the checkout build.
Replacement removes only a verified release binary and the PATH entry it added.
"@
    if (Confirm-RemoveOther $otherBins $consequence) {
        $removeOther = $true
    } else {
        Write-WarnMsg "keeping both -- check cc-uax --version after install."
    }
}

# == [1/2] build + install binary =============================================
Write-Step 1 'Build and install cc-uax'
Write-Info "cargo build -p cc-uax-cli --release --locked"
# $ErrorActionPreference = 'Stop' does not cover native-exe exit codes -- check explicitly.
cargo build -p cc-uax-cli --release --locked --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { Die "cargo build failed (exit $LASTEXITCODE)" }
$built = Join-Path (Get-CargoTargetDir) 'release\cc-uax.exe'
if (-not (Test-Path -LiteralPath $built)) { Die "built binary not found: $built" }
Test-Candidate $built
$transaction = [Collections.Generic.List[object]]::new()
$savedUserPath = [Environment]::GetEnvironmentVariable('PATH', 'User')
$savedProcessPath = $env:PATH
$pathChanged = $false
try {
    New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
    Backup-InstallPath (Join-Path $BinDir 'cc-uax.exe')
    Copy-Item -LiteralPath $built -Destination (Join-Path $BinDir 'cc-uax.exe') -Force
    Write-Ok "cc-uax -> $(Join-Path $BinDir 'cc-uax.exe')"

    # == [2/2] link skills ========================================================
    Write-Step 2 'Link agent skills'
    if (-not $NoSkill) {
        foreach ($dir in (Get-SkillDests $SkillHome)) {
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $dir) | Out-Null
            Backup-InstallPath $dir
            Install-SkillLink $dir $SkillSrc
            Set-Owner $dir 'dev'
            Write-Ok "skill -> $dir"
        }
    }
    Test-Candidate (Join-Path $BinDir 'cc-uax.exe')
    $installed = Join-Path $BinDir 'cc-uax.exe'
    Set-Owner $installed "dev $((Get-FileHash -LiteralPath $installed -Algorithm SHA256).Hash)"
    if ($removeOther) {
        $removePath = $false
        foreach ($bin in $otherBins) {
            $owner = Get-BinaryOwner $bin 'release'
            if (-not $owner) { Write-WarnMsg "keeping unowned or modified binary: $bin"; continue }
            if ($owner.EndsWith(' path')) { $removePath = $true }
            Backup-InstallPath $bin
            Backup-InstallPath "$bin.cc-uax-owner"
        }
        $releaseDir = Get-DefaultReleaseDir
        if ($removePath -and $savedUserPath) {
            $pathChanged = $true
            $kept = Remove-OwnedPath $savedUserPath $releaseDir
            [Environment]::SetEnvironmentVariable('PATH', $kept, 'User')
            $env:PATH = Remove-OwnedPath $env:PATH $releaseDir
        }
    }
    Test-Candidate (Join-Path $BinDir 'cc-uax.exe')
} catch {
    Undo-Install
    throw
}
Complete-Install

# == summary ==================================================================
Write-Host ''
Write-Host 'cc-uax dev install complete.' -ForegroundColor Green
Show-PathWinner
Write-Host 'Verify:  cc-uax --version' -ForegroundColor DarkGray
Write-Host ''
