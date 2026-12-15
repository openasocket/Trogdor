#Requires -Version 5.1
<#
.SYNOPSIS
    Uninstall Trogdor from Windows cleanly, preserving user data unless -PurgeData is passed.

.DESCRIPTION
    Invokes 'trogdor.exe uninstall --yes' (if present, non-fatal) to revert shims, Maestro
    hooks, and background monitor state, then removes installed Trogdor binaries, the Start Menu
    shortcut, User PATH entry, and HKCU Uninstall registry key.
    User data in %LOCALAPPDATA%\Trogdor\Trogdor and %APPDATA%\Trogdor\Trogdor is preserved
    unless -PurgeData is explicitly specified.
#>

[CmdletBinding()]
param(
    [string]$InstallDir = '',
    [switch]$NoPath,
    [switch]$PurgeData
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Assert-SafeDirectoryPath {
    param(
        [Parameter(Mandatory = $true)][string]$PathValue,
        [Parameter(Mandatory = $true)][string]$Label
    )
    if ([string]::IsNullOrWhiteSpace($PathValue)) {
        throw "$Label must not be empty."
    }
    if ($PathValue.IndexOfAny(@([char]0, [char]10, [char]13, [char]34, [char]59, [char]44)) -ge 0) {
        throw "$Label contains disallowed characters (control chars, quotes, ';', or ',')."
    }
    foreach ($ch in $PathValue.ToCharArray()) {
        if ([char]::IsControl($ch)) {
            throw "$Label contains disallowed control characters."
        }
    }
    foreach ($segment in $PathValue.Split(@('\', '/'))) {
        if ($segment -eq '..') {
            throw "$Label must not contain parent-directory traversal (..): $PathValue"
        }
    }
    if (-not [System.IO.Path]::IsPathRooted($PathValue)) {
        throw "$Label must be an absolute path: $PathValue"
    }
    $full = [System.IO.Path]::GetFullPath($PathValue).TrimEnd('\', '/')
    $root = [System.IO.Path]::GetPathRoot($full).TrimEnd('\', '/')
    if ($full -ieq $root) {
        throw "Refusing to use drive root as ${Label}: $full"
    }
    return $full
}

if (-not ('TrogdorWin32Reparse' -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.IO;
using System.Runtime.InteropServices;

public static class TrogdorWin32Reparse {
    private const uint FILE_ATTRIBUTE_REPARSE_POINT = 0x00000400;
    private const uint IO_REPARSE_TAG_MOUNT_POINT   = 0xA0000003;
    private const uint IO_REPARSE_TAG_SYMLINK       = 0xA000000C;
    private const int  ERROR_FILE_NOT_FOUND         = 2;
    private const int  ERROR_PATH_NOT_FOUND         = 3;
    private static readonly IntPtr INVALID_HANDLE_VALUE = new IntPtr(-1);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct WIN32_FIND_DATAW {
        public uint dwFileAttributes;
        public System.Runtime.InteropServices.ComTypes.FILETIME ftCreationTime;
        public System.Runtime.InteropServices.ComTypes.FILETIME ftLastAccessTime;
        public System.Runtime.InteropServices.ComTypes.FILETIME ftLastWriteTime;
        public uint nFileSizeHigh;
        public uint nFileSizeLow;
        public uint dwReserved0;
        public uint dwReserved1;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)]
        public string cFileName;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 14)]
        public string cAlternateFileName;
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr FindFirstFileW(string lpFileName, out WIN32_FIND_DATAW lpFindFileData);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool FindClose(IntPtr hFindFile);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr SendMessageTimeoutW(
        IntPtr hWnd,
        uint Msg,
        UIntPtr wParam,
        string lParam,
        uint fuFlags,
        uint uTimeout,
        out UIntPtr lpdwResult
    );

    public static bool TryGetReparseTag(string path, out bool isReparse, out uint reparseTag) {
        isReparse = false;
        reparseTag = 0;
        if (string.IsNullOrWhiteSpace(path)) {
            return false;
        }
        string trimmed = path.TrimEnd('\\', '/');
        if (trimmed.Length == 2 && trimmed[1] == ':') {
            return true;
        }
        WIN32_FIND_DATAW data;
        IntPtr handle = FindFirstFileW(trimmed, out data);
        if (handle == INVALID_HANDLE_VALUE) {
            int err = Marshal.GetLastWin32Error();
            if (err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND) {
                return true;
            }
            return false;
        }
        try {
            if ((data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0) {
                isReparse = true;
                reparseTag = data.dwReserved0;
            }
            return true;
        } finally {
            FindClose(handle);
        }
    }

    public static bool IsDangerousLinkTag(uint reparseTag) {
        return reparseTag == IO_REPARSE_TAG_SYMLINK || reparseTag == IO_REPARSE_TAG_MOUNT_POINT;
    }

    public static void BroadcastEnvironmentChange() {
        UIntPtr result;
        SendMessageTimeoutW(new IntPtr(0xffff), 0x001A, UIntPtr.Zero, "Environment", 0x0002, 5000, out result);
    }
}
"@
}

function Test-IsReparsePoint {
    param([Parameter(Mandatory = $true)][string]$PathValue)
    $isReparse = $false
    $reparseTag = [uint32]0
    if ([TrogdorWin32Reparse]::TryGetReparseTag($PathValue, [ref]$isReparse, [ref]$reparseTag)) {
        if (-not $isReparse) {
            return $false
        }
        # Reject only POSIX/NTFS symlinks (IO_REPARSE_TAG_SYMLINK = 0xA000000C) and
        # NTFS junctions / mount points (IO_REPARSE_TAG_MOUNT_POINT = 0xA0000003).
        # Permit OneDrive Known Folder Move / Cloud Files reparse tags (0x9000*01A, 0x80000018, 0x8000001B, etc.).
        return [TrogdorWin32Reparse]::IsDangerousLinkTag($reparseTag)
    }
    try {
        $item = Get-Item -LiteralPath $PathValue -Force -ErrorAction Stop
        if (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -eq 0) {
            return $false
        }
        $linkType = $item.PSObject.Properties['LinkType']
        if ($null -ne $linkType -and -not [string]::IsNullOrEmpty([string]$linkType.Value)) {
            return ($linkType.Value -in @('SymbolicLink', 'Junction'))
        }
        return $true
    } catch [System.IO.FileNotFoundException] {
        return $false
    } catch [System.IO.DirectoryNotFoundException] {
        return $false
    } catch [System.Management.Automation.ItemNotFoundException] {
        return $false
    }
}

function Assert-NoSymlinkChain {
    param([Parameter(Mandatory = $true)][string]$PathValue)
    $full = [System.IO.Path]::GetFullPath($PathValue)
    $root = [System.IO.Path]::GetPathRoot($full)
    $rel = $full.Substring($root.Length)
    $parts = $rel.Split(@('\', '/'), [System.StringSplitOptions]::RemoveEmptyEntries)
    $current = $root
    foreach ($part in $parts) {
        $current = Join-Path $current $part
        if (Test-IsReparsePoint -PathValue $current) {
            throw "Refusing to follow symbolic link or NTFS mount point at $current"
        }
    }
}

function Remove-TreeNoFollow {
    param(
        [Parameter(Mandatory = $true)][string]$PathValue,
        [int]$Depth = 0,
        [int]$MaxDepth = 32
    )
    if ($Depth -gt $MaxDepth) {
        throw "Directory nesting exceeded maximum safe depth ($MaxDepth) at $PathValue"
    }
    if (Test-IsReparsePoint -PathValue $PathValue) {
        $attrs = [System.IO.File]::GetAttributes($PathValue)
        if (($attrs -band [System.IO.FileAttributes]::Directory) -ne 0) {
            [System.IO.Directory]::Delete($PathValue, $false)
        } else {
            [System.IO.File]::Delete($PathValue)
        }
        return
    }
    if (-not [System.IO.Directory]::Exists($PathValue)) {
        if ([System.IO.File]::Exists($PathValue)) {
            [System.IO.File]::Delete($PathValue)
        }
        return
    }
    foreach ($entry in [System.IO.Directory]::EnumerateFileSystemEntries($PathValue)) {
        if (Test-IsReparsePoint -PathValue $entry) {
            $childAttrs = [System.IO.File]::GetAttributes($entry)
            if (($childAttrs -band [System.IO.FileAttributes]::Directory) -ne 0) {
                [System.IO.Directory]::Delete($entry, $false)
            } else {
                [System.IO.File]::Delete($entry)
            }
        } elseif ([System.IO.Directory]::Exists($entry)) {
            Remove-TreeNoFollow -PathValue $entry -Depth ($Depth + 1) -MaxDepth $MaxDepth
        } else {
            $fileAttrs = [System.IO.File]::GetAttributes($entry)
            if (($fileAttrs -band [System.IO.FileAttributes]::ReadOnly) -ne 0) {
                [System.IO.File]::SetAttributes($entry, ($fileAttrs -band (-bnot [System.IO.FileAttributes]::ReadOnly)))
            }
            [System.IO.File]::Delete($entry)
        }
    }
    [System.IO.Directory]::Delete($PathValue, $false)
}

function Remove-SafeFile {
    param([Parameter(Mandatory = $true)][string]$PathValue)
    if (Test-IsReparsePoint -PathValue $PathValue) {
        throw "Refusing to follow symbolic link or reparse point at $PathValue"
    }
    if (-not (Test-Path -LiteralPath $PathValue)) {
        return
    }
    Assert-NoSymlinkChain -PathValue $PathValue
    if (-not (Test-Path -LiteralPath $PathValue -PathType Leaf)) {
        throw "Refusing to remove non-file at $PathValue"
    }
    try {
        Remove-Item -LiteralPath $PathValue -Force
    } catch {
        throw "Could not remove $PathValue. Close Trogdor if it is running and re-run uninstall.ps1. Details: $($_.Exception.Message)"
    }
}

function Remove-SafeDataDirectory {
    param([Parameter(Mandatory = $true)][string]$PathValue)
    if (Test-IsReparsePoint -PathValue $PathValue) {
        throw "Refusing to purge symbolic link or reparse point at $PathValue"
    }
    if (-not (Test-Path -LiteralPath $PathValue)) {
        return
    }
    $safe = Assert-SafeDirectoryPath -PathValue $PathValue -Label 'DataDir'
    Assert-NoSymlinkChain -PathValue $safe
    if (-not (Test-Path -LiteralPath $safe -PathType Container)) {
        throw "Refusing to purge non-directory at $safe"
    }
    Remove-TreeNoFollow -PathValue $safe
    Write-Output "  Purged data directory: $safe"
}

function Remove-FromUserPath {
    param([Parameter(Mandatory = $true)][string]$Directory)
    $normalizedTarget = $Directory.Trim().TrimEnd('\')
    $envKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    if ($null -eq $envKey) {
        return $false
    }
    try {
        $rawExisting = $envKey.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        $existing = if ($null -eq $rawExisting) { '' } else { [string]$rawExisting }
        if ([string]::IsNullOrEmpty($existing)) {
            return $false
        }
        $kept = New-Object System.Collections.Generic.List[string]
        $removed = $false
        foreach ($entry in $existing.Split(';')) {
            $trimmed = $entry.Trim()
            if ([string]::IsNullOrEmpty($trimmed)) {
                continue
            }
            $expanded = [Environment]::ExpandEnvironmentVariables($trimmed).Trim().TrimEnd('\')
            if (($trimmed.TrimEnd('\') -ieq $normalizedTarget) -or ($expanded -ieq $normalizedTarget)) {
                $removed = $true
                continue
            }
            $kept.Add($trimmed)
        }
        if ($removed) {
            $newPath = ($kept.ToArray() -join ';')
            $envKey.SetValue('Path', $newPath, [Microsoft.Win32.RegistryValueKind]::ExpandString)
            [TrogdorWin32Reparse]::BroadcastEnvironmentChange()
        }
        return $removed
    } finally {
        $envKey.Dispose()
    }
}

$regPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Trogdor'
if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    if (Test-Path -LiteralPath $regPath) {
        try {
            $regProps = Get-ItemProperty -LiteralPath $regPath -Name 'InstallLocation' -ErrorAction SilentlyContinue
            if ($null -ne $regProps -and -not [string]::IsNullOrWhiteSpace($regProps.InstallLocation)) {
                $InstallDir = $regProps.InstallLocation.ToString()
            }
        } catch {
            # Fall through to default LOCALAPPDATA location.
        }
    }
    if ([string]::IsNullOrWhiteSpace($InstallDir)) {
        if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
            throw 'LOCALAPPDATA is not set; pass -InstallDir explicitly.'
        }
        $InstallDir = Join-Path $env:LOCALAPPDATA 'Trogdor'
    }
}

$InstallDir = Assert-SafeDirectoryPath -PathValue $InstallDir -Label 'InstallDir'
Assert-NoSymlinkChain -PathValue $InstallDir

# Step 1: Run trogdor.exe uninstall --yes if present (non-fatal) to revert shims/Maestro/monitor.
$cliPath = Join-Path $InstallDir 'trogdor.exe'
if ((Test-Path -LiteralPath $cliPath -PathType Leaf) -and -not (Test-IsReparsePoint -PathValue $cliPath)) {
    try {
        Write-Output "Running clean-revert via $cliPath uninstall --yes..."
        & $cliPath uninstall --yes
        if ($LASTEXITCODE -ne 0) {
            Write-Warning "trogdor.exe uninstall exited with code $LASTEXITCODE; continuing uninstall."
        }
    } catch {
        Write-Warning "trogdor.exe uninstall could not run ($($_.Exception.Message)); continuing uninstall."
    }
}

# Step 2: Remove installed Trogdor files BEFORE deleting HKCU Uninstall metadata, so a locked running
# trogdor-desktop.exe never leaves the install orphaned from Windows Settings > Apps.
# Preserves %LOCALAPPDATA%\Trogdor\Trogdor user data (directories_next::ProjectDirs data_local_dir).
if (Test-Path -LiteralPath $InstallDir -PathType Container) {
    foreach ($fileName in @('trogdor-desktop.exe', 'trogdor.exe', 'Trogdor.ico', 'install.ps1', 'uninstall.ps1')) {
        $target = Join-Path $InstallDir $fileName
        if ((Test-IsReparsePoint -PathValue $target) -or (Test-Path -LiteralPath $target)) {
            Remove-SafeFile -PathValue $target
        }
    }
}

# Step 3: Remove Start Menu shortcut.
$programsDir = [Environment]::GetFolderPath('Programs')
if (-not [string]::IsNullOrWhiteSpace($programsDir)) {
    $shortcutPath = Join-Path $programsDir 'Trogdor.lnk'
    if ((Test-IsReparsePoint -PathValue $shortcutPath) -or (Test-Path -LiteralPath $shortcutPath)) {
        Remove-SafeFile -PathValue $shortcutPath
    }
}

# Step 4: Remove InstallDir from User PATH.
$pathRemoved = $false
if (-not $NoPath) {
    $pathRemoved = Remove-FromUserPath -Directory $InstallDir
}

# Step 5: Remove HKCU Uninstall registry key after binaries are removed.
if (Test-Path -LiteralPath $regPath) {
    Remove-Item -LiteralPath $regPath -Recurse -Force
}

# Step 6: Purge user data ONLY when -PurgeData is explicitly passed.
if ($PurgeData) {
    if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        $localDataDir = Join-Path (Join-Path $env:LOCALAPPDATA 'Trogdor') 'Trogdor'
        Remove-SafeDataDirectory -PathValue $localDataDir
    }
    if (-not [string]::IsNullOrWhiteSpace($env:APPDATA)) {
        $roamingParent = Join-Path $env:APPDATA 'Trogdor'
        $roamingDataDir = Join-Path $roamingParent 'Trogdor'
        Remove-SafeDataDirectory -PathValue $roamingDataDir
        if ((Test-Path -LiteralPath $roamingParent -PathType Container) -and -not (Test-IsReparsePoint -PathValue $roamingParent)) {
            if (@(Get-ChildItem -LiteralPath $roamingParent -Force).Count -eq 0) {
                try {
                    Remove-Item -LiteralPath $roamingParent -Force
                } catch {
                    Write-Warning "Could not remove empty directory ${roamingParent}: $($_.Exception.Message)"
                }
            }
        }
    }
}

# Remove InstallDir only if empty so user data subdirectories remain intact when -PurgeData is not set.
if ((Test-Path -LiteralPath $InstallDir -PathType Container) -and -not (Test-IsReparsePoint -PathValue $InstallDir)) {
    if (@(Get-ChildItem -LiteralPath $InstallDir -Force).Count -eq 0) {
        try {
            Remove-Item -LiteralPath $InstallDir -Force
        } catch {
            Write-Warning "Could not remove empty directory $InstallDir (it may be in use as your current directory): $($_.Exception.Message)"
        }
    }
}

Write-Output "Uninstalled Trogdor from $InstallDir"
if ($pathRemoved) {
    Write-Output "  Removed $InstallDir from your User PATH."
}
if ($PurgeData) {
    Write-Output '  Purged local and roaming Trogdor data directories.'
} else {
    Write-Output '  User data and credentials were preserved (%LOCALAPPDATA%\Trogdor\Trogdor).'
    Write-Output '  Re-run with -PurgeData to delete local Trogdor data directories.'
}
