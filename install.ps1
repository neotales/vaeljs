<#
.SYNOPSIS
  Install vjs and/or vjs-lite from GitHub Releases.
.DESCRIPTION
  Downloads the Windows zip over HTTPS (TLS 1.2 or newer), verifies it against
  SHA256SUMS.txt, calls Unblock-File on the verified archive, then installs the
  binary and calls Unblock-File on that executable. Does not use Expand-Archive.
  Refuses reparse points under the install directory. User Path is updated in
  HKCU\Environment without expanding or rewriting %VAR% entries. A successful
  Path write broadcasts WM_SETTINGCHANGE so Explorer and new terminals see it
  without a logoff. That broadcast is best-effort and cannot fail the install.
#>
[CmdletBinding()]
param(
  [string]$Version,
  [ValidateSet('vjs', 'vjs-lite', 'all')]
  [string]$Bin = 'vjs',
  [string]$InstallDir,
  [switch]$Lite,
  [switch]$All,
  [switch]$NoModifyPath,
  [switch]$Help
)

$savedErrorActionPreference = $ErrorActionPreference
$savedProgressPreference = $ProgressPreference
$savedNativeCommandPreference = $null
$hasNativeCommandPreference = $null -ne (Get-Variable -Name PSNativeCommandUseErrorActionPreference -ErrorAction SilentlyContinue)
if ($hasNativeCommandPreference) {
  $savedNativeCommandPreference = $PSNativeCommandUseErrorActionPreference
}

try {
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
if ($hasNativeCommandPreference) {
  $PSNativeCommandUseErrorActionPreference = $true
}

$ReleaseBase = 'https://github.com/neotales/vaeljs/releases/download'
$LatestUrls = @(
  'https://raw.githubusercontent.com/neotales/vaeljs/dev/latest.txt',
  'https://vaeljs.com/latest.txt'
)
$MaxTagLen = 80
$MaxLatestBytes = 128
$MaxSumsBytes = 1048576
$MaxArchiveBytes = 209715200
$MaxEntries = 2000
$MaxEntryBytes = 256MB
$MaxExpandBytes = 512MB
$OnWindows = $false
$script:IwrSslProtocol = $null

function Write-Usage {
  Write-Host @'
Usage: install.ps1 [options]

Install vjs, vjs-lite, or both from GitHub Releases into <InstallDir>\bin.
Downloads use HTTPS and TLS 1.2 or newer. Each zip is verified against
SHA256SUMS.txt before Unblock-File and before extraction.

Options:
  -Version <tag>            Release tag (v0.0.0-alpha.11 or 0.0.0-alpha.11)
  -Bin <vjs|vjs-lite|all>   Which binary to install (default: vjs)
  -Lite                     Same as -Bin vjs-lite
  -All                      Same as -Bin all
  -InstallDir <dir>         Install prefix (default: $HOME\.vael)
  -NoModifyPath             Do not change the user Path
  -Help                     Show this help and return

Environment:
  VAEL_VERSION, VAEL_BIN, VAEL_INSTALL_DIR, VAEL_NO_MODIFY_PATH=1

Examples:
  irm https://vaeljs.com/install.ps1 | iex
  & ([scriptblock]::Create((irm https://vaeljs.com/install.ps1))) -Lite
  & ([scriptblock]::Create((irm https://vaeljs.com/install.ps1))) -All -Version v0.0.0-alpha.11

Linux / macOS:
  curl -fsSL https://vaeljs.com/install.sh | bash
'@
}

function Test-OnWindows {
  if ($env:OS -eq 'Windows_NT') { return $true }
  if ($PSVersionTable.PSEdition -eq 'Desktop') { return $true }
  $isWindowsVar = Get-Variable -Name IsWindows -ErrorAction SilentlyContinue
  if ($null -ne $isWindowsVar -and $isWindowsVar.Value) { return $true }
  return $false
}

function Enable-Tls12 {
  $protocols = [Net.SecurityProtocolType]::Tls12
  foreach ($name in [enum]::GetNames([Net.SecurityProtocolType])) {
    if ($name -eq 'Tls13') {
      $protocols = $protocols -bor [Net.SecurityProtocolType]::Tls13
    }
  }
  [Net.ServicePointManager]::SecurityProtocol = $protocols

  # PowerShell 7+ Invoke-WebRequest uses HttpClient and ignores ServicePointManager.
  $script:IwrSslProtocol = $null
  $iwr = Get-Command Invoke-WebRequest
  if ($iwr.Parameters.ContainsKey('SslProtocol')) {
    $paramType = $iwr.Parameters['SslProtocol'].ParameterType
    if ($paramType.IsGenericType -and $paramType.GetGenericTypeDefinition().FullName -eq 'System.Nullable`1') {
      $paramType = $paramType.GetGenericArguments()[0]
    }
    $names = @([enum]::GetNames($paramType))
    $selected = $null
    foreach ($name in @('Tls12', 'Tls13')) {
      if ($names -contains $name) {
        $flag = [enum]::Parse($paramType, $name)
        if ($null -eq $selected) {
          $selected = $flag
        } else {
          $selected = $selected -bor $flag
        }
      }
    }
    if ($null -eq $selected) {
      throw 'Invoke-WebRequest cannot require TLS 1.2 or newer'
    }
    $script:IwrSslProtocol = $selected
  }
}

function ConvertTo-ReleaseTag {
  param([Parameter(Mandatory = $true)][string]$Value)
  if ([string]::IsNullOrWhiteSpace($Value) -or $Value.Length -gt $MaxTagLen) {
    throw 'invalid version tag'
  }
  foreach ($ch in $Value.ToCharArray()) {
    $code = [int]$ch
    if ($code -lt 32 -or $code -eq 127) {
      throw 'invalid version tag'
    }
  }
  $tag = $Value
  if (-not $tag.StartsWith('v')) {
    $tag = 'v' + $tag
  }
  $re = [regex]'^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'
  if (-not $re.IsMatch($tag) -or $tag.Contains('..')) {
    throw 'invalid version tag'
  }
  return $tag
}

function Save-HttpsFile {
  param(
    [Parameter(Mandatory = $true)][string]$Url,
    [Parameter(Mandatory = $true)][string]$Destination,
    [Parameter(Mandatory = $true)][long]$MaxBytes
  )
  $uri = $null
  if (-not [Uri]::TryCreate($Url, [UriKind]::Absolute, [ref]$uri)) {
    throw 'invalid download URL'
  }
  if ($uri.Scheme -ne 'https') {
    throw 'refusing non-HTTPS URL'
  }
  $hostOk = $false
  foreach ($allowed in @('raw.githubusercontent.com', 'github.com', 'vaeljs.com')) {
    if ([string]::Equals($uri.Host, $allowed, [StringComparison]::OrdinalIgnoreCase)) {
      $hostOk = $true
      break
    }
  }
  if (-not $hostOk) {
    throw 'refusing unexpected download host'
  }
  if (Test-Path -LiteralPath $Destination) {
    Remove-Item -LiteralPath $Destination -Force
  }
  try {
    if ($null -ne $script:IwrSslProtocol) {
      Invoke-WebRequest -Uri $Url -OutFile $Destination -UseBasicParsing -MaximumRedirection 5 -SslProtocol $script:IwrSslProtocol | Out-Null
    } else {
      Invoke-WebRequest -Uri $Url -OutFile $Destination -UseBasicParsing -MaximumRedirection 5 | Out-Null
    }
  } catch {
    if (Test-Path -LiteralPath $Destination) {
      Remove-Item -LiteralPath $Destination -Force
    }
    throw
  }
  $length = (Get-Item -LiteralPath $Destination).Length
  if ($length -le 0 -or $length -gt $MaxBytes) {
    Remove-Item -LiteralPath $Destination -Force
    throw 'download size is outside the allowed range'
  }
}

function Read-VersionFile {
  param([Parameter(Mandatory = $true)][string]$Path)
  $bytes = [IO.File]::ReadAllBytes($Path)
  if ($bytes.Length -lt 1 -or $bytes.Length -gt $MaxLatestBytes) {
    throw 'version pointer is an unexpected size'
  }
  foreach ($b in $bytes) {
    if ($b -eq 0) { throw 'version pointer contains NUL' }
  }
  $text = [Text.Encoding]::UTF8.GetString($bytes)
  $count = 0
  $candidate = $null
  foreach ($raw in ($text -split "`n")) {
    $line = $raw.TrimEnd("`r")
    if ($line.Length -eq 0) { continue }
    $count++
    if ($count -gt 1) { throw 'version pointer must be a single line' }
    $candidate = $line
  }
  if ($count -ne 1) { throw 'version pointer is empty' }
  return (ConvertTo-ReleaseTag $candidate)
}

function Get-LatestTag {
  param([string]$TempRoot, [string]$ScriptDir)
  foreach ($url in $LatestUrls) {
    $dest = Join-Path $TempRoot ('latest-' + [guid]::NewGuid().ToString('n') + '.txt')
    try {
      Save-HttpsFile -Url $url -Destination $dest -MaxBytes $MaxLatestBytes
      return (Read-VersionFile -Path $dest)
    } catch {
      Write-Host "vaeljs: version pointer unavailable: $url"
    } finally {
      if (Test-Path -LiteralPath $dest) {
        Remove-Item -LiteralPath $dest -Force
      }
    }
  }
  if (-not [string]::IsNullOrEmpty($ScriptDir)) {
    $local = Join-Path $ScriptDir 'latest.txt'
    if (Test-Path -LiteralPath $local -PathType Leaf) {
      Write-Host "vaeljs: remote version pointers unavailable; using $local"
      return (Read-VersionFile -Path $local)
    }
  }
  throw 'could not resolve a release version; pass -Version'
}

function Get-WindowsArch {
  $riType = [Type]::GetType('System.Runtime.InteropServices.RuntimeInformation')
  if ($null -ne $riType) {
    $name = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
    if ($name -eq 'X64') { return 'amd64' }
    if ($name -eq 'Arm64') { return 'arm64' }
    throw "unsupported architecture: $name. Supported: windows-amd64, windows-arm64."
  }
  $pa = $env:PROCESSOR_ARCHITECTURE
  if (-not [string]::IsNullOrEmpty($env:PROCESSOR_ARCHITEW6432)) {
    $pa = $env:PROCESSOR_ARCHITEW6432
  }
  if ($pa -eq 'AMD64') { return 'amd64' }
  if ($pa -eq 'ARM64') { return 'arm64' }
  throw "unsupported architecture: $pa. Supported: windows-amd64, windows-arm64."
}

function Get-ExpectedHash {
  param(
    [Parameter(Mandatory = $true)][string]$SumsPath,
    [Parameter(Mandatory = $true)][string]$ArchiveName
  )
  $bytes = [IO.File]::ReadAllBytes($SumsPath)
  if ($bytes.Length -lt 1 -or $bytes.Length -gt $MaxSumsBytes) {
    throw 'SHA256SUMS.txt is an unexpected size'
  }
  foreach ($b in $bytes) {
    if ($b -eq 0) { throw 'SHA256SUMS.txt contains NUL' }
  }
  $hits = New-Object System.Collections.Generic.List[string]
  $re = [regex]'^([0-9a-fA-F]{64})  (\S+)$'
  foreach ($raw in [IO.File]::ReadAllLines($SumsPath)) {
    $line = $raw.TrimEnd("`r")
    if ($line.Length -eq 0) { continue }
    $match = $re.Match($line)
    if (-not $match.Success) { continue }
    if ($match.Groups[2].Value -eq $ArchiveName) {
      [void]$hits.Add($match.Groups[1].Value.ToLowerInvariant())
    }
  }
  if ($hits.Count -ne 1) {
    throw "expected exactly one checksum for $ArchiveName, found $($hits.Count)"
  }
  return $hits[0]
}

function Unblock-VerifiedFile {
  param([Parameter(Mandatory = $true)][string]$LiteralPath)
  if (-not $OnWindows) {
    return
  }
  Unblock-File -LiteralPath $LiteralPath -ErrorAction Stop
}

function Test-ExpectedZipEntry {
  param(
    [Parameter(Mandatory = $true)][string]$EntryName,
    [Parameter(Mandatory = $true)][string]$BinName
  )
  $name = $EntryName.Replace('\', '/').TrimEnd('/')
  if ($name -eq ($BinName + '.exe') -or $name -eq 'LICENSE.md') { return }
  if ($name -eq 'types' -or $name.StartsWith('types/')) { return }
  $safe = [regex]::Replace($name, '[^A-Za-z0-9._/-]', '')
  throw "unexpected zip entry: $safe"
}

function Get-SafeExtractPath {
  param(
    [Parameter(Mandatory = $true)][string]$ExtractRoot,
    [Parameter(Mandatory = $true)][string]$EntryName
  )
  $name = $EntryName.Replace('\', '/')
  if ($name.Length -eq 0 -or $name.StartsWith('/') -or $name.StartsWith('./')) {
    throw 'refusing rooted or dot-relative zip entry'
  }
  if ($name.IndexOf(':') -ge 0) { throw 'refusing drive-qualified zip entry' }
  $trimmed = $name.TrimEnd('/')
  if ($trimmed.Length -eq 0) { throw 'refusing empty zip entry' }
  foreach ($part in $trimmed.Split('/')) {
    if ($part.Length -eq 0 -or $part -eq '.' -or $part -eq '..') {
      throw 'refusing unsafe zip entry'
    }
  }
  $relative = $trimmed.Replace('/', [IO.Path]::DirectorySeparatorChar)
  $rootFull = [IO.Path]::GetFullPath($ExtractRoot)
  $sep = [IO.Path]::DirectorySeparatorChar
  if (-not $rootFull.EndsWith([string]$sep)) {
    $rootFull = $rootFull + $sep
  }
  $dest = [IO.Path]::GetFullPath((Join-Path $ExtractRoot $relative))
  if (-not $dest.StartsWith($rootFull, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'zip entry escapes the extract directory'
  }
  return $dest
}

function Expand-VerifiedZip {
  param(
    [Parameter(Mandatory = $true)][string]$ArchivePath,
    [Parameter(Mandatory = $true)][string]$ExtractDir,
    [Parameter(Mandatory = $true)][string]$BinName
  )
  Add-Type -AssemblyName System.IO.Compression.FileSystem
  New-Item -ItemType Directory -Force -Path $ExtractDir | Out-Null
  $zip = [System.IO.Compression.ZipFile]::OpenRead($ArchivePath)
  $total = [int64]0
  $count = 0
  $sawBin = 0
  $sawLicense = 0
  $sawTypes = 0
  try {
    foreach ($entry in $zip.Entries) {
      $count++
      if ($count -gt $MaxEntries -or $entry.FullName.Length -gt 256) {
        throw 'refusing zip: too many entries or an overlong name'
      }
      Test-ExpectedZipEntry -EntryName $entry.FullName -BinName $BinName
      $dest = Get-SafeExtractPath -ExtractRoot $ExtractDir -EntryName $entry.FullName
      $normalized = $entry.FullName.Replace('\', '/').TrimEnd('/')
      $isDir = $entry.FullName.EndsWith('/') -or $entry.FullName.EndsWith('\') -or [string]::IsNullOrEmpty($entry.Name)
      if ($isDir) {
        New-Item -ItemType Directory -Force -Path $dest | Out-Null
        if ($normalized -eq 'types' -or $normalized.StartsWith('types/')) { $sawTypes = 1 }
        continue
      }
      if ($entry.Length -lt 0 -or $entry.Length -gt $MaxEntryBytes) {
        throw 'zip entry exceeds the size limit'
      }
      $total += [int64]$entry.Length
      if ($total -gt $MaxExpandBytes) { throw 'zip expands beyond the size limit' }
      $parent = Split-Path -Parent $dest
      if (-not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
      }
      [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dest, $false)
      if ($normalized -eq ($BinName + '.exe')) { $sawBin = 1 }
      elseif ($normalized -eq 'LICENSE.md') { $sawLicense = 1 }
      elseif ($normalized -eq 'types' -or $normalized.StartsWith('types/')) { $sawTypes = 1 }
    }
  } finally {
    $zip.Dispose()
  }
  if ($sawBin -ne 1 -or $sawLicense -ne 1 -or $sawTypes -ne 1) {
    throw 'archive is missing the binary, LICENSE.md, or types/'
  }
}

function Assert-NotReparsePoint {
  param([Parameter(Mandatory = $true)][string]$LiteralPath)
  if (-not (Test-Path -LiteralPath $LiteralPath)) { return }
  $item = Get-Item -LiteralPath $LiteralPath -Force
  if (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
    throw 'refusing to follow a reparse point'
  }
}

function Assert-AncestorChainSafe {
  param([Parameter(Mandatory = $true)][string]$LiteralPath)
  $full = [IO.Path]::GetFullPath($LiteralPath)
  $root = [IO.Path]::GetPathRoot($full)
  if ([string]::IsNullOrEmpty($root)) { throw 'refusing a relative install path' }
  $rest = ''
  if ($full.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) {
    $rest = $full.Substring($root.Length)
  }
  $built = $root
  foreach ($part in @($rest -split '[\\/]+' | Where-Object { -not [string]::IsNullOrEmpty($_) })) {
    $built = Join-Path $built $part
    if (-not (Test-Path -LiteralPath $built)) { return }
    Assert-NotReparsePoint -LiteralPath $built
  }
}

function Assert-TreeHasNoReparsePoint {
  param([Parameter(Mandatory = $true)][string]$LiteralPath)
  if (-not (Test-Path -LiteralPath $LiteralPath)) { return }
  Assert-NotReparsePoint -LiteralPath $LiteralPath
  $item = Get-Item -LiteralPath $LiteralPath -Force
  if (-not $item.PSIsContainer) { return }
  # Do not use -Recurse: Windows PowerShell 5.1 follows junctions.
  foreach ($child in @(Get-ChildItem -LiteralPath $item.FullName -Force)) {
    Assert-TreeHasNoReparsePoint -LiteralPath $child.FullName
  }
}

function Copy-TreeSafe {
  param(
    [Parameter(Mandatory = $true)][string]$Source,
    [Parameter(Mandatory = $true)][string]$Destination
  )
  Assert-AncestorChainSafe -LiteralPath $Source
  Assert-AncestorChainSafe -LiteralPath $Destination
  Assert-NotReparsePoint -LiteralPath $Source
  if (Test-Path -LiteralPath $Destination) {
    Assert-TreeHasNoReparsePoint -LiteralPath $Destination
  }
  New-Item -ItemType Directory -Force -Path $Destination | Out-Null
  foreach ($child in @(Get-ChildItem -LiteralPath $Source -Force)) {
    if (($child.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
      throw 'refusing to follow a reparse point'
    }
    $target = Join-Path $Destination $child.Name
    if (Test-Path -LiteralPath $target) {
      Assert-NotReparsePoint -LiteralPath $target
    }
    if ($child.PSIsContainer) {
      Copy-TreeSafe -Source $child.FullName -Destination $target
    } else {
      Copy-Item -LiteralPath $child.FullName -Destination $target -Force
    }
  }
}

function Install-ExtractedTree {
  param(
    [Parameter(Mandatory = $true)][string]$ExtractDir,
    [Parameter(Mandatory = $true)][string]$BinName,
    [Parameter(Mandatory = $true)][string]$DestinationRoot
  )
  $rootFull = [IO.Path]::GetFullPath($ExtractDir)
  $sep = [IO.Path]::DirectorySeparatorChar
  if (-not $rootFull.EndsWith([string]$sep)) { $rootFull = $rootFull + $sep }
  foreach ($child in @(Get-ChildItem -LiteralPath $ExtractDir -Recurse -Force)) {
    $full = [IO.Path]::GetFullPath($child.FullName)
    if (-not $full.StartsWith($rootFull, [StringComparison]::OrdinalIgnoreCase)) {
      throw 'extracted path escapes the destination'
    }
    if (($child.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
      throw 'refusing a reparse point in the archive'
    }
  }
  Assert-AncestorChainSafe -LiteralPath $DestinationRoot
  $exeName = $BinName + '.exe'
  $srcExe = Join-Path $ExtractDir $exeName
  $srcItem = Get-Item -LiteralPath $srcExe -Force
  if ($srcItem.PSIsContainer -or $srcItem.Length -le 0) {
    throw 'archive binary is not a regular file'
  }
  $binDir = Join-Path $DestinationRoot 'bin'
  Assert-AncestorChainSafe -LiteralPath $binDir
  New-Item -ItemType Directory -Force -Path $binDir | Out-Null
  $destExe = Join-Path $binDir $exeName
  Assert-AncestorChainSafe -LiteralPath $destExe
  if (Test-Path -LiteralPath $destExe) {
    $existing = Get-Item -LiteralPath $destExe -Force
    $reparse = ($existing.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0
    if ($existing.PSIsContainer -or $reparse) {
      throw 'refusing to replace a non-file at the install path'
    }
  }
  $tmpExe = Join-Path $binDir ('.' + $BinName + '.new.' + [guid]::NewGuid().ToString('n') + '.exe')
  try {
    Copy-Item -LiteralPath $srcExe -Destination $tmpExe -Force
    Move-Item -LiteralPath $tmpExe -Destination $destExe -Force
  } catch {
    if (Test-Path -LiteralPath $tmpExe) { Remove-Item -LiteralPath $tmpExe -Force }
    throw
  }
  Unblock-VerifiedFile -LiteralPath $destExe

  $typesSrc = Join-Path $ExtractDir 'types'
  if (-not (Test-Path -LiteralPath $typesSrc -PathType Container)) {
    throw 'types/ is missing'
  }
  $typesRoot = Join-Path $DestinationRoot 'types'
  Assert-AncestorChainSafe -LiteralPath $typesRoot
  New-Item -ItemType Directory -Force -Path $typesRoot | Out-Null
  $typesDest = Join-Path $typesRoot $BinName
  Assert-AncestorChainSafe -LiteralPath $typesDest
  if (Test-Path -LiteralPath $typesDest) {
    Assert-TreeHasNoReparsePoint -LiteralPath $typesDest
    Remove-Item -LiteralPath $typesDest -Recurse -Force
  }
  Copy-TreeSafe -Source $typesSrc -Destination $typesDest

  $licenseSrc = Join-Path $ExtractDir 'LICENSE.md'
  if (-not (Test-Path -LiteralPath $licenseSrc -PathType Leaf)) {
    throw 'LICENSE.md is missing'
  }
  $licenseDest = Join-Path $DestinationRoot 'LICENSE.md'
  Assert-AncestorChainSafe -LiteralPath $licenseDest
  if (Test-Path -LiteralPath $licenseDest) {
    Assert-NotReparsePoint -LiteralPath $licenseDest
  }
  $licenseTmp = Join-Path $DestinationRoot ('.LICENSE.md.new.' + [guid]::NewGuid().ToString('n'))
  try {
    Copy-Item -LiteralPath $licenseSrc -Destination $licenseTmp -Force
    Move-Item -LiteralPath $licenseTmp -Destination $licenseDest -Force
  } catch {
    if (Test-Path -LiteralPath $licenseTmp) { Remove-Item -LiteralPath $licenseTmp -Force }
    throw
  }
  return $destExe
}

function Test-SamePathEntry {
  param(
    [Parameter(Mandatory = $true)][AllowEmptyString()][string]$Segment,
    [Parameter(Mandatory = $true)][string]$Needle
  )
  $seg = $Segment.Trim()
  if ($seg.Length -eq 0) { return $false }
  $rawNorm = $seg.TrimEnd('\')
  $expandedNorm = [Environment]::ExpandEnvironmentVariables($seg).TrimEnd('\')
  if ([string]::Equals($rawNorm, $Needle, [StringComparison]::OrdinalIgnoreCase)) { return $true }
  if ([string]::Equals($expandedNorm, $Needle, [StringComparison]::OrdinalIgnoreCase)) { return $true }
  return $false
}

function Send-UserEnvironmentChange {
  # Same-session re-entry must not throw "type already exists".
  $known = ('VaelInstaller.NativeMethods' -as [type])
  if (-not $known) {
    $known = ([System.Management.Automation.PSTypeName]'VaelInstaller.NativeMethods').Type
  }
  if (-not $known) {
    # Add-Type already imports System.Runtime.InteropServices. A second using is CS0105.
    $native = '[DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)] public static extern IntPtr SendMessageTimeoutW(IntPtr hWnd, uint Msg, UIntPtr wParam, string lParam, uint fuFlags, uint uTimeout, out UIntPtr lpdwResult);'
    Add-Type -Namespace 'VaelInstaller' -Name 'NativeMethods' -MemberDefinition $native
  }
  # HWND_BROADCAST = 0xffff, WM_SETTINGCHANGE = 0x001A, SMTO_ABORTIFHUNG = 0x0002.
  $result = [UIntPtr]::Zero
  [void][VaelInstaller.NativeMethods]::SendMessageTimeoutW([IntPtr]0xffff, [uint32]0x001A, [UIntPtr]::Zero, 'Environment', [uint32]0x0002, [uint32]5000, [ref]$result)
}

function Add-UserPathEntry {
  param([Parameter(Mandatory = $true)][string]$Entry)
  # [Environment]::SetEnvironmentVariable expands REG_EXPAND_SZ and writes REG_SZ.
  # Read and write HKCU\Environment so existing %VAR% entries are never rewritten.
  $needle = $Entry.TrimEnd('\')
  $key = $null
  $wrotePath = $false
  try {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    if ($null -eq $key) {
      $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    }
    if ($null -eq $key) { throw 'cannot open HKCU\Environment' }
    $raw = $key.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    if ($null -ne $raw) {
      $kind = $key.GetValueKind('Path')
      if ($kind -ne [Microsoft.Win32.RegistryValueKind]::String -and $kind -ne [Microsoft.Win32.RegistryValueKind]::ExpandString) {
        throw 'user Path is not a string value; refusing to rewrite it'
      }
      $current = [string]$raw
    } else {
      $kind = [Microsoft.Win32.RegistryValueKind]::ExpandString
      $current = ''
    }
    $found = $false
    foreach ($part in $current.Split([char[]]@(';'), [StringSplitOptions]::None)) {
      if (Test-SamePathEntry -Segment $part -Needle $needle) {
        $found = $true
        break
      }
    }
    if (-not $found) {
      if ($current.Length -eq 0) {
        $newPath = $Entry
      } elseif ($current.EndsWith(';')) {
        $newPath = $current + $Entry
      } else {
        $newPath = $current + ';' + $Entry
      }
      $key.SetValue('Path', $newPath, $kind)
      $wrotePath = $true
    }
  } finally {
    if ($null -ne $key) {
      try { $key.Dispose() } catch { }
    }
  }
  # After the write, and after the key is closed, so a window handling
  # WM_SETTINGCHANGE can re-read Path. Best-effort: headless/WinPE must not abort.
  if ($wrotePath) {
    try {
      Send-UserEnvironmentChange
    } catch {
    }
  }
  $session = $env:Path
  if ($null -eq $session) { $session = '' }
  $inSession = $false
  foreach ($part in $session.Split([char[]]@(';'), [StringSplitOptions]::None)) {
    if (Test-SamePathEntry -Segment $part -Needle $needle) {
      $inSession = $true
      break
    }
  }
  if (-not $inSession) {
    if ($session.Length -eq 0) {
      $env:Path = $Entry
    } elseif ($session.EndsWith(';')) {
      $env:Path = $session + $Entry
    } else {
      $env:Path = $session + ';' + $Entry
    }
  }
}

function Resolve-SelectedBin {
  $binExplicit = $PSBoundParameters.ContainsKey('Bin')
  if ($Lite -and $All) { throw 'pass only one of -Lite or -All' }
  if ($Lite -and $binExplicit) { throw 'pass only one of -Bin or -Lite' }
  if ($All -and $binExplicit) { throw 'pass only one of -Bin or -All' }
  if ($All) { return 'all' }
  if ($Lite) { return 'vjs-lite' }
  if (-not $binExplicit -and -not [string]::IsNullOrWhiteSpace($env:VAEL_BIN)) {
    if ($env:VAEL_BIN -ne 'vjs' -and $env:VAEL_BIN -ne 'vjs-lite' -and $env:VAEL_BIN -ne 'all') {
      throw 'VAEL_BIN must be vjs, vjs-lite, or all'
    }
    return $env:VAEL_BIN
  }
  return $Bin
}

function Resolve-InstallRoot {
  $destRoot = $null
  if ($PSBoundParameters.ContainsKey('InstallDir') -and -not [string]::IsNullOrWhiteSpace($InstallDir)) {
    $destRoot = $InstallDir
  } elseif (-not [string]::IsNullOrWhiteSpace($env:VAEL_INSTALL_DIR)) {
    $destRoot = $env:VAEL_INSTALL_DIR
  } else {
    if ([string]::IsNullOrWhiteSpace($HOME)) { throw 'HOME is not set; pass -InstallDir' }
    $destRoot = Join-Path $HOME '.vael'
  }
  if ($destRoot -match '[\x00-\x1F]') { throw 'install dir contains control characters' }
  if (-not [IO.Path]::IsPathRooted($destRoot)) {
    $destRoot = Join-Path (Get-Location).Path $destRoot
  }
  $full = [IO.Path]::GetFullPath($destRoot)
  $root = [IO.Path]::GetPathRoot($full)
  if ($full.TrimEnd('\') -eq $root.TrimEnd('\')) {
    throw "refusing to install into drive root $full"
  }
  Assert-AncestorChainSafe -LiteralPath $full
  $binDir = Join-Path $full 'bin'
  $typesDir = Join-Path $full 'types'
  Assert-AncestorChainSafe -LiteralPath $binDir
  Assert-AncestorChainSafe -LiteralPath $typesDir
  New-Item -ItemType Directory -Force -Path $binDir | Out-Null
  New-Item -ItemType Directory -Force -Path $typesDir | Out-Null
  return $full
}

if ($PSVersionTable.PSVersion.Major -lt 5 -or ($PSVersionTable.PSVersion.Major -eq 5 -and $PSVersionTable.PSVersion.Minor -lt 1)) {
  throw 'PowerShell 5.1 or newer is required'
}

if ($Help) {
  Write-Usage
  return
}

$selectedBin = Resolve-SelectedBin
$explicitTag = $null
if ($PSBoundParameters.ContainsKey('Version')) {
  if ([string]::IsNullOrWhiteSpace($Version)) { throw 'version is empty' }
  $explicitTag = ConvertTo-ReleaseTag $Version
} elseif (-not [string]::IsNullOrWhiteSpace($env:VAEL_VERSION)) {
  $explicitTag = ConvertTo-ReleaseTag $env:VAEL_VERSION
}

$OnWindows = Test-OnWindows
if (-not $OnWindows) {
  throw 'install.ps1 targets Windows. On Linux or macOS: curl -fsSL https://vaeljs.com/install.sh | bash'
}

$skipPath = $false
if ($NoModifyPath -or $env:VAEL_NO_MODIFY_PATH -eq '1') { $skipPath = $true }

Enable-Tls12
$installRoot = Resolve-InstallRoot
$arch = Get-WindowsArch
$tempRoot = $null
try {
  $tempRoot = Join-Path ([IO.Path]::GetTempPath()) ('vaeljs-install-' + [guid]::NewGuid().ToString('n'))
  New-Item -ItemType Directory -Path $tempRoot | Out-Null

  $scriptDir = ''
  if (-not [string]::IsNullOrEmpty($PSCommandPath)) {
    $scriptDir = Split-Path -Parent $PSCommandPath
  }
  $tag = $explicitTag
  if ([string]::IsNullOrEmpty($tag)) {
    $tag = Get-LatestTag -TempRoot $tempRoot -ScriptDir $scriptDir
  }
  Write-Host "vaeljs: installing $selectedBin $tag (windows-$arch) into $installRoot"

  $sumsPath = Join-Path $tempRoot 'SHA256SUMS.txt'
  $sumsUrl = '{0}/{1}/SHA256SUMS.txt' -f $ReleaseBase, $tag
  Write-Host 'vaeljs: downloading SHA256SUMS.txt'
  Save-HttpsFile -Url $sumsUrl -Destination $sumsPath -MaxBytes $MaxSumsBytes

  $names = @()
  if ($selectedBin -eq 'all') {
    $names = @('vjs', 'vjs-lite')
  } else {
    $names = @($selectedBin)
  }
  $installed = @()
  foreach ($binName in $names) {
    $archiveName = '{0}-{1}-windows-{2}.zip' -f $binName, $tag, $arch
    $archivePath = Join-Path $tempRoot $archiveName
    $archiveUrl = '{0}/{1}/{2}' -f $ReleaseBase, $tag, $archiveName
    Write-Host "vaeljs: downloading $archiveName"
    Save-HttpsFile -Url $archiveUrl -Destination $archivePath -MaxBytes $MaxArchiveBytes
    $expected = Get-ExpectedHash -SumsPath $sumsPath -ArchiveName $archiveName
    $actual = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($expected.Length -ne 64 -or $actual.Length -ne 64 -or -not [string]::Equals($actual, $expected, [StringComparison]::Ordinal)) {
      throw "SHA-256 mismatch for $archiveName"
    }
    # Checksum matched. Clear Mark-of-the-Web before extraction.
    Unblock-VerifiedFile -LiteralPath $archivePath
    $extractDir = Join-Path $tempRoot ('extract-' + $binName)
    Expand-VerifiedZip -ArchivePath $archivePath -ExtractDir $extractDir -BinName $binName
    $exe = Install-ExtractedTree -ExtractDir $extractDir -BinName $binName -DestinationRoot $installRoot
    $installed += $exe
  }

  $bare = $tag.Substring(1)
  foreach ($exe in $installed) {
    $output = & $exe --version
    if ($LASTEXITCODE -ne 0) {
      throw "$(Split-Path -Leaf $exe) --version failed with exit $LASTEXITCODE"
    }
    $text = (@($output) -join "`n").Trim()
    $leaf = [IO.Path]::GetFileNameWithoutExtension($exe)
    if ($text -ne "$leaf $bare") {
      throw "$leaf --version returned unexpected output"
    }
    Write-Host $text
  }
  Write-Host "license: $(Join-Path $installRoot 'LICENSE.md')"

  $binDir = Join-Path $installRoot 'bin'
  if ($skipPath) {
    Write-Host "vaeljs: -NoModifyPath set. Add this directory to Path if it is missing: $binDir"
  } else {
    Add-UserPathEntry -Entry $binDir
    Write-Host "vaeljs: user Path includes $binDir"
  }
} finally {
  if (-not [string]::IsNullOrEmpty($tempRoot) -and (Test-Path -LiteralPath $tempRoot)) {
    Remove-Item -LiteralPath $tempRoot -Recurse -Force
  }
}
} finally {
  $ErrorActionPreference = $savedErrorActionPreference
  $ProgressPreference = $savedProgressPreference
  if ($hasNativeCommandPreference) {
    $PSNativeCommandUseErrorActionPreference = $savedNativeCommandPreference
  }
}
