#Requires -Version 5.1
<#
.SYNOPSIS
    Install Trogdor (desktop app, CLI, icon, Start Menu shortcut, User PATH, and Add/Remove Programs entry) on Windows.

.DESCRIPTION
    Copies trogdor-desktop.exe, trogdor.exe (if present), Trogdor.ico, and uninstall.ps1
    into %LOCALAPPDATA%\Trogdor, idempotently adds the install directory to the User PATH,
    creates a Start Menu shortcut (Trogdor.lnk), and registers HKCU Uninstall metadata.
#>

[CmdletBinding()]
param(
    [string]$InstallDir = '',
    [string]$SourceDir = $PSScriptRoot,
    [string]$DisplayVersion = '',
    [switch]$NoPath,
    [switch]$NoStartMenu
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

function Copy-SafeFile {
    param(
        [Parameter(Mandatory = $true)][string]$Source,
        [Parameter(Mandatory = $true)][string]$Destination
    )
    Assert-NoSymlinkChain -PathValue $Source
    if (-not (Test-Path -LiteralPath $Source -PathType Leaf)) {
        throw "Source file is missing or not a regular file: $Source"
    }
    Assert-NoSymlinkChain -PathValue $Destination
    if ([System.IO.Path]::GetFullPath($Source) -ieq [System.IO.Path]::GetFullPath($Destination)) {
        return
    }
    if ((Test-Path -LiteralPath $Destination) -and -not (Test-Path -LiteralPath $Destination -PathType Leaf)) {
        throw "Refusing to overwrite non-file at $Destination"
    }
    Copy-Item -LiteralPath $Source -Destination $Destination -Force
}

function Resolve-DisplayVersion {
    param(
        [string]$RequestedVersion,
        [string]$DesktopPath,
        [string]$CliPath
    )
    if (-not [string]::IsNullOrWhiteSpace($RequestedVersion)) {
        return $RequestedVersion.Trim()
    }
    try {
        $info = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($DesktopPath)
        if (-not [string]::IsNullOrWhiteSpace($info.ProductVersion)) {
            return $info.ProductVersion.Trim()
        }
        if (-not [string]::IsNullOrWhiteSpace($info.FileVersion)) {
            return $info.FileVersion.Trim()
        }
    } catch {
        # Fall through to CLI version probe.
    }
    if ((-not [string]::IsNullOrWhiteSpace($CliPath)) -and (Test-Path -LiteralPath $CliPath -PathType Leaf) -and -not (Test-IsReparsePoint -PathValue $CliPath)) {
        try {
            $output = & $CliPath --version 2>$null
            if ($LASTEXITCODE -eq 0 -and $output) {
                $firstLine = ($output | Select-Object -First 1).ToString().Trim()
                if ($firstLine -match '([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)') {
                    return $Matches[1]
                }
            }
        } catch {
            # Fall back to default version string below.
        }
    }
    return '0.1.0'
}

function Add-ToUserPath {
    param([Parameter(Mandatory = $true)][string]$Directory)
    $normalizedTarget = $Directory.Trim().TrimEnd('\')
    $envKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    if ($null -eq $envKey) {
        $envKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    }
    $alreadyPresent = $false
    try {
        $rawExisting = $envKey.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        $existing = if ($null -eq $rawExisting) { '' } else { [string]$rawExisting }
        $entries = New-Object System.Collections.Generic.List[string]
        if (-not [string]::IsNullOrEmpty($existing)) {
            foreach ($entry in $existing.Split(';')) {
                $trimmed = $entry.Trim()
                if ([string]::IsNullOrEmpty($trimmed)) {
                    continue
                }
                $entries.Add($trimmed)
                $expanded = [Environment]::ExpandEnvironmentVariables($trimmed).Trim().TrimEnd('\')
                if (($trimmed.TrimEnd('\') -ieq $normalizedTarget) -or ($expanded -ieq $normalizedTarget)) {
                    $alreadyPresent = $true
                }
            }
        }
        if (-not $alreadyPresent) {
            $entries.Add($Directory)
            $newPath = ($entries.ToArray() -join ';')
            $envKey.SetValue('Path', $newPath, [Microsoft.Win32.RegistryValueKind]::ExpandString)
            [TrogdorWin32Reparse]::BroadcastEnvironmentChange()
        }
    } finally {
        if ($null -ne $envKey) {
            $envKey.Dispose()
        }
    }
    # Refresh current session PATH idempotently.
    $processEntries = @()
    if (-not [string]::IsNullOrEmpty($env:Path)) {
        $processEntries = $env:Path.Split(';') | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    }
    $inProcess = $false
    foreach ($entry in $processEntries) {
        if ($entry.Trim().TrimEnd('\') -ieq $normalizedTarget) {
            $inProcess = $true
            break
        }
    }
    if (-not $inProcess) {
        if ([string]::IsNullOrEmpty($env:Path)) {
            $env:Path = $Directory
        } else {
            $env:Path = "$Directory;$env:Path"
        }
    }
    return (-not $alreadyPresent)
}

if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        throw 'LOCALAPPDATA is not set; pass -InstallDir explicitly.'
    }
    $InstallDir = Join-Path $env:LOCALAPPDATA 'Trogdor'
}

$InstallDir = Assert-SafeDirectoryPath -PathValue $InstallDir -Label 'InstallDir'
$SourceDir = Assert-SafeDirectoryPath -PathValue $SourceDir -Label 'SourceDir'

Assert-NoSymlinkChain -PathValue $SourceDir
if (-not (Test-Path -LiteralPath $SourceDir -PathType Container)) {
    throw "Source directory does not exist: $SourceDir"
}

$desktopSrc = Join-Path $SourceDir 'trogdor-desktop.exe'
if (-not (Test-Path -LiteralPath $desktopSrc -PathType Leaf)) {
    throw "Required binary not found: $desktopSrc"
}

Assert-NoSymlinkChain -PathValue $InstallDir
if ((Test-Path -LiteralPath $InstallDir) -and -not (Test-Path -LiteralPath $InstallDir -PathType Container)) {
    throw "InstallDir exists and is not a directory: $InstallDir"
}
if (-not (Test-Path -LiteralPath $InstallDir)) {
    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
}
if (Test-IsReparsePoint -PathValue $InstallDir) {
    throw "Refusing to install into symbolic link or reparse point: $InstallDir"
}

$desktopDest = Join-Path $InstallDir 'trogdor-desktop.exe'
Copy-SafeFile -Source $desktopSrc -Destination $desktopDest

$cliSrc = Join-Path $SourceDir 'trogdor.exe'
$cliDest = Join-Path $InstallDir 'trogdor.exe'
$cliInstalled = $false
if ((Test-IsReparsePoint -PathValue $cliSrc) -or (Test-Path -LiteralPath $cliSrc)) {
    Copy-SafeFile -Source $cliSrc -Destination $cliDest
    $cliInstalled = $true
}

$icoSrc = Join-Path $SourceDir 'Trogdor.ico'
$icoDest = Join-Path $InstallDir 'Trogdor.ico'
$icoInstalled = $false
if ((Test-IsReparsePoint -PathValue $icoSrc) -or (Test-Path -LiteralPath $icoSrc)) {
    Copy-SafeFile -Source $icoSrc -Destination $icoDest
    $icoInstalled = $true
}

$uninstallSrc = Join-Path $SourceDir 'uninstall.ps1'
if (-not (Test-Path -LiteralPath $uninstallSrc -PathType Leaf)) {
    $fallbackUninstall = Join-Path $SourceDir 'uninstall-windows.ps1'
    if (Test-Path -LiteralPath $fallbackUninstall -PathType Leaf) {
        $uninstallSrc = $fallbackUninstall
    } elseif (-not [string]::IsNullOrWhiteSpace($PSScriptRoot)) {
        $scriptDirUninstall = Join-Path $PSScriptRoot 'uninstall-windows.ps1'
        if (Test-Path -LiteralPath $scriptDirUninstall -PathType Leaf) {
            $uninstallSrc = $scriptDirUninstall
        }
    }
}
$uninstallDest = Join-Path $InstallDir 'uninstall.ps1'
if ((Test-IsReparsePoint -PathValue $uninstallSrc) -or (Test-Path -LiteralPath $uninstallSrc -PathType Leaf)) {
    Copy-SafeFile -Source $uninstallSrc -Destination $uninstallDest
}

$pathAdded = $false
if (-not $NoPath) {
    $pathAdded = Add-ToUserPath -Directory $InstallDir
}

$shortcutCreated = $false
$shortcutPath = ''
if (-not $NoStartMenu) {
    $programsDir = [Environment]::GetFolderPath('Programs')
    if (-not [string]::IsNullOrWhiteSpace($programsDir)) {
        Assert-NoSymlinkChain -PathValue $programsDir
        $shortcutPath = Join-Path $programsDir 'Trogdor.lnk'
        Assert-NoSymlinkChain -PathValue $shortcutPath
        $shell = $null
        $shortcut = $null
        try {
            $shell = New-Object -ComObject WScript.Shell
            $shortcut = $shell.CreateShortcut($shortcutPath)
            $shortcut.TargetPath = $desktopDest
            $shortcut.WorkingDirectory = $InstallDir
            $shortcut.Description = 'Trogdor - AI Account Control'
            if ($icoInstalled) {
                $shortcut.IconLocation = "$icoDest,0"
            } else {
                $shortcut.IconLocation = "$desktopDest,0"
            }
            $shortcut.Save()
            $shortcutCreated = $true
        } finally {
            if ($null -ne $shortcut) {
                [void][System.Runtime.InteropServices.Marshal]::FinalReleaseComObject($shortcut)
            }
            if ($null -ne $shell) {
                [void][System.Runtime.InteropServices.Marshal]::FinalReleaseComObject($shell)
            }
        }
    }
}

$resolvedVersion = Resolve-DisplayVersion -RequestedVersion $DisplayVersion -DesktopPath $desktopDest -CliPath ($(if ($cliInstalled) { $cliDest } else { '' }))
$regPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Trogdor'
New-Item -Path $regPath -Force | Out-Null

$displayIcon = if ($icoInstalled) { $icoDest } else { $desktopDest }
$uninstallString = 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "' + $uninstallDest + '" -InstallDir "' + $InstallDir + '"'

New-ItemProperty -Path $regPath -Name 'DisplayName' -Value 'Trogdor' -PropertyType String -Force | Out-Null
New-ItemProperty -Path $regPath -Name 'DisplayVersion' -Value $resolvedVersion -PropertyType String -Force | Out-Null
New-ItemProperty -Path $regPath -Name 'Publisher' -Value 'Trogdor' -PropertyType String -Force | Out-Null
New-ItemProperty -Path $regPath -Name 'DisplayIcon' -Value $displayIcon -PropertyType String -Force | Out-Null
New-ItemProperty -Path $regPath -Name 'InstallLocation' -Value $InstallDir -PropertyType String -Force | Out-Null
New-ItemProperty -Path $regPath -Name 'UninstallString' -Value $uninstallString -PropertyType String -Force | Out-Null
New-ItemProperty -Path $regPath -Name 'NoModify' -Value 1 -PropertyType DWord -Force | Out-Null
New-ItemProperty -Path $regPath -Name 'NoRepair' -Value 1 -PropertyType DWord -Force | Out-Null

Write-Output "Installed Trogdor $resolvedVersion into $InstallDir"
Write-Output "  Desktop app: $desktopDest"
if ($cliInstalled) {
    Write-Output "  CLI binary:  $cliDest"
}
if ($shortcutCreated) {
    Write-Output "  Start Menu:  $shortcutPath"
}
if ($pathAdded) {
    Write-Output "  Added $InstallDir to your User PATH. Open a new terminal to use 'trogdor' on PATH."
}
Write-Output ''
Write-Output 'Next steps:'
Write-Output '  1. Launch Trogdor from the Start Menu or run trogdor-desktop.exe.'
Write-Output '  2. First launch opens the guided Setup Wizard to link your AI tools and accounts.'
Write-Output "  3. To uninstall later, use Windows Settings > Apps or run: $uninstallDest"
