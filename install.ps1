<#
.SYNOPSIS
  Install vjs and/or vjs-lite from GitHub Releases.
.DESCRIPTION
  Windows (PowerShell 5.1 and PowerShell 7+) downloads the zip over HTTPS
  (TLS 1.2 or newer), verifies it against SHA256SUMS.txt, calls Unblock-File
  on the verified archive, then installs the binary and calls Unblock-File on
  that executable. Linux and macOS (PowerShell 7+) download the .tar.gz the
  same way and do not call Unblock-File or edit shell profiles. Does not use
  Expand-Archive. Zip expansion and the bytes written to disk share one 256 MiB
  cap. Refuses reparse points and symlinks under the extract directory before
  install. On Windows, user Path is updated in HKCU\Environment without expanding or
  rewriting %VAR% entries. A successful Path write broadcasts WM_SETTINGCHANGE
  so Explorer and new terminals see it without a logoff. That broadcast is
  best-effort and cannot fail the install.
#>
[CmdletBinding()]
param(
  [string]$Version,
  [ValidateSet('vjs', 'vjs-lite', 'all')]
  [string]$Bin = 'vjs',
  [string]$InstallDir,
  [ValidateSet('glibc', 'gnu', 'musl', '')]
  [string]$Libc = '',
  [switch]$Lite,
  [switch]$All,
  [switch]$Check,
  [switch]$SelfTest,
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

$ReleaseBase = 'https://github.com/vaelworks/vaeljs/releases/download'
$LatestUrls = @(
  'https://raw.githubusercontent.com/vaelworks/vaeljs/dev/latest.txt',
  'https://vaeljs.com/latest.txt'
)
$MaxTagLen = 80
$MaxLatestBytes = 128
$MaxSumsBytes = 1048576
$MaxArchiveBytes = 209715200
$MaxEntries = 2000
# 256 MiB. Declared zip sizes and bytes written to disk share this cap.
$MaxExtractedBytes = 268435456
# Overall wall-clock deadline for one download (redirect hops + body stream
# copy), enforced with a Stopwatch in Save-HttpsFile. Per-read inactivity
# timeouts alone would let a slow-drip response hold the installer open
# indefinitely. 300s matches the Bash installer's default max_time.
$MaxDownloadSeconds = 300
$OnWindows = $false
$script:IwrSslProtocol = $null
$script:NoticesInstalled = $false

function Write-Usage {
  Write-Host @'
Usage: install.ps1 [options]

Install vjs, vjs-lite, or both from GitHub Releases into the shared user bin
directory (never $HOME\.vael\bin).
Windows: PowerShell 5.1 and PowerShell 7+. Linux and macOS: PowerShell 7+.
Downloads use HTTPS and TLS 1.2 or newer. Each archive is verified against
SHA256SUMS.txt before extraction. On Windows, Unblock-File runs only after
that match. On Linux and macOS, shell profiles are never modified.

Binary directory precedence (first match wins):
  1. -InstallDir / VAEL_INSTALL_DIR: binary goes directly into this directory
  2. XDG_BIN_HOME (honoured on Linux, macOS, and Windows)
  3. Platform default: $HOME/.local/bin (Linux/macOS),
     %LOCALAPPDATA%\Programs\bin (Windows)
Supporting files (types\, LICENSE.md, and THIRD_PARTY_NOTICES.md when the
archive includes it) go under
${XDG_DATA_HOME:-<platform data default>}\vaeljs, never into the bin dir.
Older release tags omit THIRD_PARTY_NOTICES.md; that absence is not an error.

Options:
  -Version <tag>            Release tag (v0.0.0-alpha.19 or 0.0.0-alpha.19)
  -Bin <vjs|vjs-lite|all>   Which binary to install (default: vjs)
  -Lite                     Same as -Bin vjs-lite
  -All                      Same as -Bin all
  -InstallDir <dir>         Directory that receives the binary (beats XDG_BIN_HOME)
  -Libc <glibc|musl>        Linux libc flavour (PowerShell 7+; default: auto-detect)
  -Check                    Print archive, bin dir, data dir, version; exit 0.
                            No download, no install. Unpinned version prints <latest>.
  -SelfTest                 Offline SHA-256 + archive-traversal checks; exit 0.
                            No network.
  -NoModifyPath             Do not change the user Path
  -Help                     Show this help and return

Environment:
  VAEL_VERSION, VAEL_BIN, VAEL_INSTALL_DIR, VAEL_NO_MODIFY_PATH=1
  VAEL_LIBC                 Same as -Libc (glibc or musl)
  ARCH > VAEL_ARCH          CPU override (x86_64/amd64/x64 -> amd64,
                            aarch64/arm64 -> arm64), else host detection
  XDG_BIN_HOME              Shared user bin directory (see precedence above)
  XDG_DATA_HOME             Base for supporting files (<XDG_DATA_HOME>\vaeljs)

Linux archives are named linux-<arch>-glibc or linux-<arch>-musl (auto-detected
from ldd / /lib/ld-musl-*.so.1). Tags <= v0.0.0-alpha.18 used the legacy
glibc-only linux-<arch> slug; pinning such a tag on glibc falls back to it
only when the suffixed archive is absent from SHA256SUMS.txt. Musl hosts
never use the legacy slug: musl binaries require v0.0.0-alpha.19 or later.

Examples:
  irm https://vaeljs.com/install.ps1 | iex
  & ([scriptblock]::Create((irm https://vaeljs.com/install.ps1))) -Lite
  & ([scriptblock]::Create((irm https://vaeljs.com/install.ps1))) -All -Version v0.0.0-alpha.19

Linux / macOS shell (also Windows Git Bash):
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

# Resolve a redirect Location against the current Uri. Returns the absolute
# Uri, or throws unless the result is https://. Relative references resolve
# against the current https origin.
function Resolve-HttpsRedirect {
  param(
    [Parameter(Mandatory = $true)][Uri]$Current,
    [Parameter(Mandatory = $true)][AllowEmptyString()][string]$Location
  )
  $loc = ($Location -replace '\s+$', '').Trim()
  if ($loc.Length -eq 0) { throw 'refusing redirect without a Location' }
  $resolved = $null
  try {
    $resolved = New-Object Uri($Current, $loc)
  } catch {
    throw 'refusing malformed redirect Location'
  }
  if ($resolved.Scheme -ne 'https') {
    throw 'refusing non-HTTPS redirect'
  }
  return $resolved
}

# Throw when $Watch has run past $MaxSeconds. Called at every redirect hop,
# after every body read, and on EOF, so the deadline bounds the WHOLE
# download, not just individual reads; blocking GetResponse()/Read() calls
# are additionally bounded by the remaining budget (see Save-HttpsFile).
function Assert-DownloadWithinDeadline {
  param(
    [Parameter(Mandatory = $true)][System.Diagnostics.Stopwatch]$Watch,
    [Parameter(Mandatory = $true)][long]$MaxSeconds
  )
  if ($Watch.Elapsed.TotalSeconds -gt $MaxSeconds) {
    throw 'download exceeded the overall time limit'
  }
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
  # Manual redirect loop on HttpWebRequest with auto-redirect OFF. This is
  # load-bearing on Windows PowerShell 5.1 (.NET Framework), whose
  # auto-redirect accepts HTTPS -> HTTP downgrades; validating every 3xx
  # Location here (max 5 hops) closes that path on every edition. The body
  # is streamed with the byte limit enforced DURING the download, not only
  # after the file is fully written.
  Enable-Tls12
  $current = $uri
  $hops = 0
  $downloadWatch = [System.Diagnostics.Stopwatch]::StartNew()
  try {
    while ($true) {
      Assert-DownloadWithinDeadline -Watch $downloadWatch -MaxSeconds $MaxDownloadSeconds
      $request = [Net.HttpWebRequest]::Create($current)
      $request.AllowAutoRedirect = $false
      $request.Method = 'GET'
      # Bound the BLOCKING GetResponse() by the REMAINING overall budget,
      # not a fixed timeout: a server that stalls during connect/headers
      # must not be able to park the download past the deadline.
      $remainingMs = [int][Math]::Floor(($MaxDownloadSeconds * 1000) - $downloadWatch.ElapsedMilliseconds)
      if ($remainingMs -le 0) { throw 'download exceeded the overall time limit' }
      $request.Timeout = $remainingMs
      $request.ReadWriteTimeout = $remainingMs
      $request.UserAgent = 'vaeljs-installer'
      $response = $request.GetResponse()
      try {
        $statusCode = [int]$response.StatusCode
        if ($statusCode -ge 300 -and $statusCode -lt 400) {
          if ($hops -ge 5) { throw 'refusing redirect chain longer than 5 hops' }
          $location = $response.Headers['Location']
          $current = Resolve-HttpsRedirect -Current $current -Location $location
          $hops++
          continue
        }
        if ($statusCode -ne 200) {
          throw "download failed with HTTP $statusCode"
        }
        $input = $response.GetResponseStream()
        $output = [IO.File]::Create($Destination)
        try {
          $buffer = New-Object byte[] 65536
          $total = [int64]0
          while ($true) {
            # Bound each BLOCKING Read() by the remaining budget too, and
            # re-check the deadline even on EOF (below): a late EOF must
            # never report success past the overall deadline.
            $remainingMs = [int][Math]::Floor(($MaxDownloadSeconds * 1000) - $downloadWatch.ElapsedMilliseconds)
            if ($remainingMs -le 0) { throw 'download exceeded the overall time limit' }
            if ($input.CanTimeout) { $input.ReadTimeout = $remainingMs }
            $read = $input.Read($buffer, 0, $buffer.Length)
            if ($read -le 0) {
              Assert-DownloadWithinDeadline -Watch $downloadWatch -MaxSeconds $MaxDownloadSeconds
              break
            }
            Assert-DownloadWithinDeadline -Watch $downloadWatch -MaxSeconds $MaxDownloadSeconds
            $total += $read
            if ($total -gt $MaxBytes) {
              throw 'download size is outside the allowed range'
            }
            $output.Write($buffer, 0, $read)
          }
        } finally {
          $output.Dispose()
          $input.Dispose()
        }
        if ($total -le 0) { throw 'download size is outside the allowed range' }
        return
      } finally {
        $response.Dispose()
      }
    }
  } catch {
    if (Test-Path -LiteralPath $Destination) {
      Remove-Item -LiteralPath $Destination -Force
    }
    throw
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
  # Older .NET Framework builds lack RuntimeInformation. A missing type falls
  # through to the process environment, which sees WOW64 via ARCHITEW6432.
  $name = $null
  try {
    $riType = [Type]::GetType('System.Runtime.InteropServices.RuntimeInformation')
    if ($null -ne $riType) {
      $name = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
    }
  } catch {
    $name = $null
  }
  if ($name -eq 'X64') { return 'amd64' }
  if ($name -eq 'Arm64') { return 'arm64' }
  if (-not [string]::IsNullOrEmpty($name) -and $name -ne 'X86' -and $name -ne 'Arm') {
    throw "unsupported architecture: $name. Supported: windows-amd64, windows-arm64."
  }
  $pa = $env:PROCESSOR_ARCHITECTURE
  if (-not [string]::IsNullOrEmpty($env:PROCESSOR_ARCHITEW6432)) {
    $pa = $env:PROCESSOR_ARCHITEW6432
  }
  if ($pa -eq 'AMD64' -or $pa -eq 'x86_64') { return 'amd64' }
  if ($pa -eq 'ARM64' -or $pa -eq 'aarch64') { return 'arm64' }
  throw "unsupported architecture: $pa. Supported: windows-amd64, windows-arm64."
}

function Get-NativeCommand {
  param([Parameter(Mandatory = $true)][string]$Name)
  $cmd = @(Get-Command -CommandType Application -Name $Name -ErrorAction SilentlyContinue) | Select-Object -First 1
  if ($null -eq $cmd) { return $null }
  return $cmd
}

function Invoke-NativeTool {
  param(
    [Parameter(Mandatory = $true)][string]$Name,
    [Parameter(Mandatory = $true)][string[]]$ArgumentList
  )
  $cmd = Get-NativeCommand -Name $Name
  if ($null -eq $cmd) { throw "$Name is required" }
  & $cmd.Source @ArgumentList
  if ($LASTEXITCODE -ne 0) {
    throw "$Name failed with exit $LASTEXITCODE"
  }
}

function Get-UnixOsSlug {
  # Never read $IsLinux / $IsMacOS bare: they do not exist in Windows PowerShell 5.1.
  $isLinuxVar = Get-Variable -Name IsLinux -ErrorAction SilentlyContinue
  if ($null -ne $isLinuxVar -and $isLinuxVar.Value) { return 'linux' }
  $isMacVar = Get-Variable -Name IsMacOS -ErrorAction SilentlyContinue
  if ($null -ne $isMacVar -and $isMacVar.Value) { return 'macos' }
  $unameS = ''
  $unameCmd = Get-NativeCommand -Name 'uname'
  if ($null -ne $unameCmd) {
    try {
      $unameS = (& $unameCmd.Source -s | Out-String).Trim()
    } catch {
      $unameS = ''
    }
  }
  if ($unameS -eq 'Linux') { return 'linux' }
  if ($unameS -eq 'Darwin') { return 'macos' }
  throw 'unsupported operating system. Supported: Windows, Linux, and macOS.'
}

function Get-UnixArch {
  param([Parameter(Mandatory = $true)][string]$OsSlug)
  $arch = $null
  try {
    $riType = [Type]::GetType('System.Runtime.InteropServices.RuntimeInformation')
    if ($null -ne $riType) {
      $name = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
      if ($name -eq 'X64') { $arch = 'amd64' }
      elseif ($name -eq 'Arm64') { $arch = 'arm64' }
    }
  } catch {
    $arch = $null
  }
  if ([string]::IsNullOrEmpty($arch)) {
    $unameCmd = Get-NativeCommand -Name 'uname'
    if ($null -eq $unameCmd) {
      throw 'unsupported architecture. Supported: amd64, arm64.'
    }
    $unameM = (& $unameCmd.Source -m | Out-String).Trim()
    if ($unameM -eq 'x86_64' -or $unameM -eq 'amd64') {
      $arch = 'amd64'
    } elseif ($unameM -eq 'aarch64' -or $unameM -eq 'arm64') {
      $arch = 'arm64'
    }
  }
  if ([string]::IsNullOrEmpty($arch)) {
    throw 'unsupported architecture. Supported: amd64, arm64.'
  }
  if ($OsSlug -eq 'macos' -and $arch -eq 'amd64') {
    $translated = '0'
    $sysctl = Get-NativeCommand -Name 'sysctl'
    if ($null -ne $sysctl) {
      try {
        $translated = (& $sysctl.Source -n 'sysctl.proc_translated' | Out-String).Trim()
      } catch {
        $translated = '0'
      }
    }
    if ($translated -eq '1') { $arch = 'arm64' }
  }
  return $arch
}

function ConvertTo-ArchSlug {
  param([Parameter(Mandatory = $true)][string]$Value)
  $lower = $Value.ToLowerInvariant()
  if ($lower -eq 'x86_64' -or $lower -eq 'amd64' -or $lower -eq 'x64') { return 'amd64' }
  if ($lower -eq 'aarch64' -or $lower -eq 'arm64') { return 'arm64' }
  throw "unsupported architecture: $Value. Supported: amd64, arm64 (aliases x86_64/amd64/x64, aarch64/arm64)."
}

function ConvertTo-LibcSlug {
  param([Parameter(Mandatory = $true)][string]$Value)
  $lower = $Value.ToLowerInvariant()
  if ($lower -eq 'glibc' -or $lower -eq 'gnu') { return 'glibc' }
  if ($lower -eq 'musl') { return 'musl' }
  throw '--libc must be glibc or musl'
}

function Get-HostArchSlug {
  param([Parameter(Mandatory = $true)][string]$OsSlug)
  # CPU selection: ARCH > VAEL_ARCH > host detection.
  if (-not [string]::IsNullOrWhiteSpace($env:ARCH)) {
    return (ConvertTo-ArchSlug $env:ARCH)
  }
  if (-not [string]::IsNullOrWhiteSpace($env:VAEL_ARCH)) {
    return (ConvertTo-ArchSlug $env:VAEL_ARCH)
  }
  if ($OsSlug -eq 'windows') { return (Get-WindowsArch) }
  return (Get-UnixArch -OsSlug $OsSlug)
}

function Get-LibcSlug {
  param(
    [Parameter(Mandatory = $true)][string]$OsSlug,
    [string]$ExplicitLibc
  )
  $raw = $null
  if (-not [string]::IsNullOrWhiteSpace($ExplicitLibc)) {
    $raw = $ExplicitLibc
  } elseif (-not [string]::IsNullOrWhiteSpace($env:VAEL_LIBC)) {
    $raw = $env:VAEL_LIBC
  }
  if ($OsSlug -ne 'linux') {
    if (-not [string]::IsNullOrWhiteSpace($raw)) {
      throw '-Libc only applies to Linux targets'
    }
    return ''
  }
  if (-not [string]::IsNullOrWhiteSpace($raw)) {
    return (ConvertTo-LibcSlug $raw)
  }
  # Auto-detect: musl ldd output wins; a glibc loader breaks ties.
  $lddCmd = Get-NativeCommand -Name 'ldd'
  if ($null -ne $lddCmd) {
    $lddOut = ''
    try { $lddOut = (& $lddCmd.Source --version 2>&1 | Out-String) } catch { $lddOut = '' }
    if ($lddOut -match '(?i)musl') { return 'musl' }
  }
  foreach ($glibcLoader in @('/lib64/ld-linux-x86-64.so.2', '/lib/ld-linux.so.2', '/lib64/ld-linux-aarch64.so.1', '/lib/ld-linux-aarch64.so.1')) {
    if (Test-Path -LiteralPath $glibcLoader) { return 'glibc' }
  }
  foreach ($muslLoader in @('/lib/ld-musl-x86_64.so.1', '/lib/ld-musl-aarch64.so.1', '/lib/ld-musl-arm.so.1')) {
    if (Test-Path -LiteralPath $muslLoader) { return 'musl' }
  }
  return 'glibc'
}

function Test-LegacyLinuxSlugTag {
  param([Parameter(Mandatory = $true)][string]$Tag)
  # Tags up to v0.0.0-alpha.18 shipped linux-<arch> without a libc suffix.
  # Overflow-free and octal-safe: strip leading zeros ("018" is decimal 18),
  # then decide by digit count ("18" is the largest legacy value, so any
  # 3+ digit canonical suffix is newer) and an ordinal string compare for
  # the two-digit case. No [int] cast on the raw suffix, so oversized
  # suffixes (alpha.99999999999999999999) cannot throw or wrap.
  $m = [regex]::Match($Tag, '^v0\.0\.0-alpha\.([0-9]+)$')
  if (-not $m.Success) { return $false }
  $n = $m.Groups[1].Value.TrimStart('0')
  if ($n.Length -eq 0) { return $true }
  if ($n.Length -gt 2) { return $false }
  if ($n.Length -eq 1) { return $true }
  return ([string]::CompareOrdinal($n, '18') -le 0)
}

function Get-LegacyLinuxTarget {
  param([Parameter(Mandatory = $true)][string]$Target)
  if ($Target -cmatch '^linux-(amd64|arm64)-(glibc|musl)$') {
    return ($Target -replace '-(glibc|musl)$', '')
  }
  return $null
}

function Get-PlatformDataBase {
  param([Parameter(Mandatory = $true)][string]$OsSlug)
  if (-not [string]::IsNullOrWhiteSpace($env:XDG_DATA_HOME)) {
    return $env:XDG_DATA_HOME
  }
  if ($OsSlug -eq 'windows') {
    if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) { return $env:LOCALAPPDATA }
    if ([string]::IsNullOrWhiteSpace($HOME)) { throw 'HOME is not set; pass -InstallDir or set XDG_DATA_HOME' }
    return (Join-Path $HOME 'AppData\Local')
  }
  if ([string]::IsNullOrWhiteSpace($HOME)) { throw 'HOME is not set; pass -InstallDir or set XDG_DATA_HOME' }
  if ($OsSlug -eq 'macos') { return (Join-Path $HOME 'Library\Application Support') }
  return (Join-Path $HOME '.local\share')
}

# Resolves BinDir/DataDir. -Create:$false is print-only (--check): no mkdir.
function Resolve-InstallDirs {
  param([switch]$Create)
  $isWin = $false
  try { $isWin = Test-OnWindows } catch { $isWin = $false }
  $binDir = $null
  if (-not [string]::IsNullOrWhiteSpace($InstallDir)) {
    $binDir = $InstallDir
  } elseif (-not [string]::IsNullOrWhiteSpace($env:VAEL_INSTALL_DIR)) {
    $binDir = $env:VAEL_INSTALL_DIR
  } elseif (-not [string]::IsNullOrWhiteSpace($env:XDG_BIN_HOME)) {
    $binDir = $env:XDG_BIN_HOME
  } elseif ($isWin) {
    if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
      $binDir = Join-Path $env:LOCALAPPDATA 'Programs\bin'
    } else {
      if ([string]::IsNullOrWhiteSpace($HOME)) { throw 'HOME is not set; pass -InstallDir or set XDG_BIN_HOME' }
      $binDir = Join-Path $HOME 'AppData\Local\Programs\bin'
    }
  } else {
    if ([string]::IsNullOrWhiteSpace($HOME)) { throw 'HOME is not set; pass -InstallDir or set XDG_BIN_HOME' }
    $binDir = Join-Path $HOME '.local\bin'
  }
  $osForData = 'linux'
  if ($isWin) { $osForData = 'windows' } else { try { $osForData = Get-UnixOsSlug } catch { $osForData = 'linux' } }
  $dataDir = Join-Path (Get-PlatformDataBase -OsSlug $osForData) 'vaeljs'
  # On Unix pwsh, Join-Path with a '.local\bin' literal keeps the backslash;
  # normalise to the host directory separator when not on Windows.
  if (-not $isWin) {
    $binDir = $binDir -replace '\\', [IO.Path]::DirectorySeparatorChar
    $dataDir = $dataDir -replace '\\', [IO.Path]::DirectorySeparatorChar
  }
  foreach ($candidate in @($binDir, $dataDir)) {
    if ($candidate -match '[\x00-\x1F]') { throw 'install dir contains control characters' }
  }
  if (-not [IO.Path]::IsPathRooted($binDir)) {
    $binDir = Join-Path (Get-Location).Path $binDir
  }
  if (-not [IO.Path]::IsPathRooted($dataDir)) {
    $dataDir = Join-Path (Get-Location).Path $dataDir
  }
  $fullBin = [IO.Path]::GetFullPath($binDir)
  $fullData = [IO.Path]::GetFullPath($dataDir)
  foreach ($full in @($fullBin, $fullData)) {
    $root = [IO.Path]::GetPathRoot($full)
    if ($full.TrimEnd('\', '/') -eq $root.TrimEnd('\', '/')) {
      throw "refusing to install into drive root $full"
    }
  }
  if ($Create) {
    Assert-AncestorChainSafe -LiteralPath $fullBin
    Assert-AncestorChainSafe -LiteralPath $fullData
    New-Item -ItemType Directory -Force -Path $fullBin | Out-Null
    New-Item -ItemType Directory -Force -Path $fullData | Out-Null
  }
  return @{ BinDir = $fullBin; DataDir = $fullData }
}

# Resolve a path through existing symlink/reparse components to its
# physical target, so an alias (e.g. a symlinked TMPDIR pointing at
# XDG_BIN_HOME, or a junction) compares equal to the directory it really
# is. Non-existing trailing components are appended lexically. Relative
# link targets resolve against the link's parent. A link whose target
# cannot be read, or a link loop, fails closed (throws) instead of
# silently comparing lexical paths. Bounded at 40 substitutions.
function Resolve-PhysicalPath {
  param([Parameter(Mandatory = $true)][string]$Path)
  $full = [IO.Path]::GetFullPath($Path)
  $sep = [IO.Path]::DirectorySeparatorChar
  for ($iter = 0; $iter -lt 40; $iter++) {
    $root = [IO.Path]::GetPathRoot($full)
    $rest = $full.Substring($root.Length)
    $parts = @($rest.Split([char[]]@($sep, [IO.Path]::AltDirectorySeparatorChar), [StringSplitOptions]::RemoveEmptyEntries))
    $current = $root
    $resolved = $true
    for ($i = 0; $i -lt $parts.Count; $i++) {
      $candidate = Join-Path $current $parts[$i]
      if (-not (Test-Path -LiteralPath $candidate)) {
        # Remainder does not exist yet: keep it lexical under the
        # already-resolved prefix; nothing further can be a link.
        $tail = @($parts[$i..($parts.Count - 1)])
        return [IO.Path]::GetFullPath((Join-Path $current ($tail -join [string]$sep)))
      }
      $item = Get-Item -LiteralPath $candidate -Force
      $isReparse = (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0)
      if (-not $isReparse) {
        $current = $candidate
        continue
      }
      $target = $null
      foreach ($propName in @('Target', 'LinkTarget')) {
        $prop = $item.PSObject.Properties[$propName]
        if ($null -ne $prop -and -not [string]::IsNullOrEmpty([string]$prop.Value)) {
          $target = [string](@($prop.Value)[0])
          break
        }
      }
      if ([string]::IsNullOrEmpty($target)) {
        throw "cannot resolve link target for $candidate"
      }
      if (-not [IO.Path]::IsPathRooted($target)) {
        $target = Join-Path (Split-Path -Parent $candidate) $target
      }
      $tailParts = @()
      if ($i + 1 -lt $parts.Count) {
        $tailParts = @($parts[($i + 1)..($parts.Count - 1)])
      }
      if ($tailParts.Count -gt 0) {
        $full = [IO.Path]::GetFullPath((Join-Path $target ($tailParts -join [string]$sep)))
      } else {
        $full = [IO.Path]::GetFullPath($target)
      }
      $resolved = $false
      break
    }
    if ($resolved) { return [IO.Path]::GetFullPath($full) }
  }
  throw "too many link levels resolving path: $Path"
}

function Test-PathOverlap {
  param(
    [Parameter(Mandatory = $true)][string]$A,
    [Parameter(Mandatory = $true)][string]$B
  )
  $comparison = [StringComparison]::Ordinal
  try { if (Test-OnWindows) { $comparison = [StringComparison]::OrdinalIgnoreCase } } catch { }
  # Physical (symlink-resolved) comparison, not lexical GetFullPath only:
  # a symlinked scratch alias of the bin dir must overlap its target.
  $aFull = (Resolve-PhysicalPath -Path $A).TrimEnd('\', '/')
  $bFull = (Resolve-PhysicalPath -Path $B).TrimEnd('\', '/')
  if ([string]::Equals($aFull, $bFull, $comparison)) { return $true }
  $aPrefix = $aFull + [IO.Path]::DirectorySeparatorChar
  $bPrefix = $bFull + [IO.Path]::DirectorySeparatorChar
  if ($aFull.StartsWith($bPrefix, $comparison)) { return $true }
  if ($bFull.StartsWith($aPrefix, $comparison)) { return $true }
  return $false
}

# Refuse when the effective temp/scratch root overlaps the resolved install
# dirs (e.g. TMPDIR/TEMP pointing at XDG_BIN_HOME). Checked BEFORE creating
# any scratch directory, so a clean refusal replaces a doomed mkdir.
function Assert-ScratchOutsideInstallDirs {
  param([Parameter(Mandatory = $true)][string]$ScratchRoot)
  $dirs = Resolve-InstallDirs
  if ((Test-PathOverlap -A $ScratchRoot -B $dirs.BinDir) -or (Test-PathOverlap -A $ScratchRoot -B $dirs.DataDir)) {
    throw "scratch dir overlaps install dirs (scratch=$ScratchRoot, bin_dir=$($dirs.BinDir), data_dir=$($dirs.DataDir)); TEMP/TMPDIR must not point into/alias the install dirs"
  }
}

# Offline checks only: SHA-256 verification and archive-entry traversal
# rejection against synthetic fixtures. No network.
function Invoke-SelfTest {
  Assert-ScratchOutsideInstallDirs -ScratchRoot ([IO.Path]::GetTempPath())
  $tempRoot = Join-Path ([IO.Path]::GetTempPath()) ('vaeljs-selftest-' + [guid]::NewGuid().ToString('n'))
  New-Item -ItemType Directory -Path $tempRoot | Out-Null
  try {
    $payload = Join-Path $tempRoot 'payload.bin'
    [IO.File]::WriteAllText($payload, "vaeljs-self-test`n")
    $actual = (Get-FileHash -LiteralPath $payload -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual.Length -ne 64) {
      throw 'self-test: sha256 hashing failed'
    }
    # Exercise the EXACT production verifier with a matching checksum...
    Assert-ExpectedChecksum -Path $payload -Expected $actual -Label 'selftest-payload'
    Write-Output 'self-test: sha256 verify ok'
    # ...and with a deliberately wrong checksum, which must be rejected.
    $wrongThrew = $false
    try {
      Assert-ExpectedChecksum -Path $payload -Expected ('0' * 64) -Label 'selftest-payload'
    } catch {
      $wrongThrew = $true
    }
    if (-not $wrongThrew) {
      throw 'self-test: sha256 accepted a wrong checksum'
    }
    Write-Output 'self-test: sha256 mismatch rejected ok'
    if (Test-PathEntryRepresentable -Entry 'C:\a;b\bin') { throw 'self-test: accepted semicolon PATH entry' }
    if (Test-PathEntryRepresentable -Entry 'C:\%FOO%\bin') { throw 'self-test: accepted percent PATH entry' }
    if (-not (Test-PathEntryRepresentable -Entry 'C:\Users\dev\.local\bin')) { throw 'self-test: rejected a plain PATH entry' }
    Write-Output 'self-test: PATH entry guard ok'
    $quoted = ConvertTo-ShSingleQuoted -Value "/home/dev/o'clock/bin"
    if ($quoted -ne "'" + "/home/dev/o'clock/bin".Replace("'", "'\''") + "'") { throw 'self-test: sh single-quote escaping failed' }
    Write-Output 'self-test: PATH hint quoting ok'
    $sums = Join-Path $tempRoot 'SHA256SUMS.txt'
    [IO.File]::WriteAllText($sums, ("$actual  vjs-selftest.tar.gz`n"))
    $got = Get-ExpectedHash -SumsPath $sums -ArchiveName 'vjs-selftest.tar.gz'
    if ($got -ne $actual) { throw 'self-test: checksum lookup mismatch' }
    $missingThrew = $false
    try { Get-ExpectedHash -SumsPath $sums -ArchiveName 'missing.tar.gz' | Out-Null } catch { $missingThrew = $true }
    if (-not $missingThrew) { throw 'self-test: checksum lookup accepted a missing entry' }
    Write-Output 'self-test: SHA256SUMS lookup ok'
    if (-not (Test-TarEntryRejected -Entry '../evil')) { throw 'self-test: accepted ../evil' }
    if (-not (Test-TarEntryRejected -Entry '/abs/path')) { throw 'self-test: accepted absolute path' }
    if (-not (Test-TarEntryRejected -Entry 'a/../../evil')) { throw 'self-test: accepted a/../../evil' }
    if (Test-TarEntryRejected -Entry 'types/index.d.ts') { throw 'self-test: rejected a safe types/ entry' }
    Write-Output 'self-test: archive traversal rejection ok'
    $extractRoot = Join-Path $tempRoot 'extract'
    New-Item -ItemType Directory -Path $extractRoot | Out-Null
    $evilThrew = $false
    try { Get-SafeExtractPath -ExtractRoot $extractRoot -EntryName '../evil' | Out-Null } catch { $evilThrew = $true }
    if (-not $evilThrew) { throw 'self-test: zip extract path accepted ../evil' }
    Write-Output 'self-test: zip extract path traversal rejected ok'
    if ((ConvertTo-ArchSlug 'x64') -ne 'amd64') { throw 'self-test: x64 normalisation failed' }
    if ((ConvertTo-ArchSlug 'aarch64') -ne 'arm64') { throw 'self-test: aarch64 normalisation failed' }
    if ((ConvertTo-LibcSlug 'gnu') -ne 'glibc') { throw 'self-test: gnu normalisation failed' }
    $badThrew = $false
    try { ConvertTo-ArchSlug 'bogus' | Out-Null } catch { $badThrew = $true }
    if (-not $badThrew) { throw 'self-test: accepted bogus arch' }
    Write-Output 'self-test: arch/libc normalisation ok'
    Write-Output 'self-test: ok (no network)'
  } finally {
    if (Test-Path -LiteralPath $tempRoot) { Remove-Item -LiteralPath $tempRoot -Recurse -Force }
  }
}

function Test-TarEntryRejected {
  param([Parameter(Mandatory = $true)][AllowEmptyString()][string]$Entry)
  if ($Entry.Length -gt 256) { return $true }
  if ($Entry.StartsWith('/')) { return $true }
  if ($Entry.StartsWith('\')) { return $true }
  if ($Entry.Contains('\')) { return $true }
  if ($Entry.Contains('..')) { return $true }
  if ($Entry.StartsWith('.')) { return $true }
  return $false
}

function Test-TarVerboseMonth {
  param([Parameter(Mandatory = $true)][AllowEmptyString()][string]$Token)
  foreach ($month in @('Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec')) {
    if ([string]::Equals($Token, $month, [StringComparison]::Ordinal)) {
      return $true
    }
  }
  return $false
}

function Test-TarVerboseDay {
  param([Parameter(Mandatory = $true)][AllowEmptyString()][string]$Token)
  return $Token -cmatch '^([1-9]|[0-2][0-9]|3[01])$'
}

function Test-TarVerboseTimeOrYear {
  param([Parameter(Mandatory = $true)][AllowEmptyString()][string]$Token)
  return $Token -cmatch '^([0-2][0-9]:[0-5][0-9]|[12][0-9]{3})$'
}

function Test-TarVerboseClock {
  param([Parameter(Mandatory = $true)][AllowEmptyString()][string]$Token)
  return $Token -cmatch '^[0-2][0-9]:[0-5][0-9](:[0-5][0-9])?$'
}

function Test-TarVerboseHardLink {
  param([Parameter(Mandatory = $true)][AllowEmptyString()][string]$Line)
  if ($Line.Contains(' link to ') -or $Line.Contains(' -> ')) {
    return $true
  }
  return $false
}

function Test-TarVerboseUint {
  param([Parameter(Mandatory = $true)][AllowEmptyString()][string]$Token)
  return $Token -cmatch '^[0-9]+$'
}

# Date at a fixed tar -tv column. ISO needs a clock. Month form needs a day
# and a time or year. Owner and group are never passed to this check.
function Test-TarVerboseDateAt {
  param(
    [Parameter(Mandatory = $true)][string[]]$Tokens,
    [Parameter(Mandatory = $true)][int]$Index
  )
  if ($Index -lt 0 -or $Index -ge $Tokens.Count) { return $false }
  $date = [string]$Tokens[$Index]
  $next1 = ''
  $next2 = ''
  if (($Index + 1) -lt $Tokens.Count) { $next1 = [string]$Tokens[$Index + 1] }
  if (($Index + 2) -lt $Tokens.Count) { $next2 = [string]$Tokens[$Index + 2] }
  if ($date -cmatch '^[0-9]{4}-[0-9]{2}-[0-9]{2}$' -and (Test-TarVerboseClock -Token $next1)) {
    return $true
  }
  if ((Test-TarVerboseMonth -Token $date) -and (Test-TarVerboseDay -Token $next1) -and (Test-TarVerboseTimeOrYear -Token $next2)) {
    return $true
  }
  return $false
}

# Size is a fixed column, not the integer before the first date-shaped token.
# GNU tar: field[1] contains '/'; size is field[2]; date is field[3].
# bsdtar: field[1] is an unsigned link count; owner and group are fields 2 and
# 3 and are never dates; size is field[4]; date is field[5].
# A line that matches neither layout fails closed.
function Get-TarMemberSize {
  param(
    [Parameter(Mandatory = $true)][string]$Line
  )
  $trimmed = $Line.TrimStart().TrimEnd("`r")
  if (Test-TarVerboseHardLink -Line $trimmed) {
    throw 'refusing archive: cannot read member size'
  }
  $tokens = @($trimmed -split '\s+' | Where-Object { -not [string]::IsNullOrEmpty($_) })
  if ($tokens.Count -lt 2) {
    throw 'refusing archive: cannot read member size'
  }
  $field1 = [string]$tokens[1]
  $size = ''
  $dateIndex = -1
  if ($field1.Contains('/')) {
    if ($tokens.Count -lt 4) { throw 'refusing archive: cannot read member size' }
    $size = [string]$tokens[2]
    $dateIndex = 3
  } elseif (Test-TarVerboseUint -Token $field1) {
    if ($tokens.Count -lt 6) { throw 'refusing archive: cannot read member size' }
    $size = [string]$tokens[4]
    $dateIndex = 5
  } else {
    throw 'refusing archive: cannot read member size'
  }
  if (-not (Test-TarVerboseUint -Token $size) -or $size.Length -gt 12) {
    throw 'refusing archive: cannot read member size'
  }
  if (-not (Test-TarVerboseDateAt -Tokens @($tokens) -Index $dateIndex)) {
    throw 'refusing archive: cannot read member size'
  }
  return [int64]$size
}

# Pre-extract gate for one tar -tv line. GNU tar marks a hardlink with mode
# "h"; bsdtar keeps mode "-" and appends " link to ".
function Assert-TarVerboseMember {
  param([Parameter(Mandatory = $true)][string]$Line)
  $trimmed = $Line.TrimStart().TrimEnd("`r")
  if ($trimmed.Length -lt 1) { throw 'refusing archive: cannot list member types' }
  if (Test-TarVerboseHardLink -Line $trimmed) {
    throw 'refusing archive member that is not a regular file or directory'
  }
  $modeType = $trimmed.Substring(0, 1)
  if ($modeType -eq 'l') {
    throw 'refusing archive that contains a symlink'
  }
  if ($modeType -ne '-' -and $modeType -ne 'd') {
    throw 'refusing archive member that is not a regular file or directory'
  }
  $size = Get-TarMemberSize -Line $trimmed
  if ($size -lt 0 -or $size -gt $MaxExtractedBytes) {
    throw 'archive member exceeds the size limit'
  }
  return $size
}

function Assert-TarMembers {
  param(
    [Parameter(Mandatory = $true)][string]$ArchivePath,
    [Parameter(Mandatory = $true)][string]$BinName
  )
  $tar = Get-NativeCommand -Name 'tar'
  if ($null -eq $tar) { throw 'tar is required' }
  $namesRaw = & $tar.Source -tzf $ArchivePath
  if ($LASTEXITCODE -ne 0) { throw 'refusing archive: cannot list members' }
  $verboseRaw = & $tar.Source -tvzf $ArchivePath
  if ($LASTEXITCODE -ne 0) { throw 'refusing archive: cannot list member types' }

  $names = New-Object System.Collections.Generic.List[string]
  foreach ($raw in @($namesRaw)) {
    if ($null -eq $raw) { continue }
    $line = ([string]$raw).TrimEnd("`r")
    if ($line.Length -eq 0) { continue }
    [void]$names.Add($line)
  }
  $verbose = New-Object System.Collections.Generic.List[string]
  foreach ($raw in @($verboseRaw)) {
    if ($null -eq $raw) { continue }
    $line = ([string]$raw).TrimEnd("`r")
    if ($line.Length -eq 0) { continue }
    [void]$verbose.Add($line)
  }
  if ($names.Count -ne $verbose.Count) {
    throw 'refusing archive: member listing mismatch'
  }
  if ($names.Count -lt 1 -or $names.Count -gt $MaxEntries) {
    throw 'refusing archive: too many entries or an overlong name'
  }
  $total = [int64]0
  $sawBin = 0
  $sawLicense = 0
  $sawTypes = 0
  $i = 0
  while ($i -lt $names.Count) {
    $entry = $names[$i]
    $vline = $verbose[$i]
    $size = Assert-TarVerboseMember -Line $vline
    $total += $size
    if ($total -gt $MaxExtractedBytes) {
      throw 'archive expands beyond the size limit'
    }
    if (Test-TarEntryRejected -Entry $entry) {
      throw 'refusing archive entry'
    }
    $normalized = $entry.TrimEnd('/')
    if ($normalized -eq $BinName) {
      $sawBin = 1
    } elseif ($normalized -eq 'LICENSE.md') {
      $sawLicense = 1
    } elseif ($normalized -eq 'THIRD_PARTY_NOTICES.md') {
      # Optional. Tags that predate the notice file must still install.
    } elseif ($normalized -eq 'types' -or $normalized.StartsWith('types/')) {
      $sawTypes = 1
    } else {
      $safe = [regex]::Replace($normalized, '[^A-Za-z0-9._/-]', '')
      throw "unexpected archive entry: $safe"
    }
    $i++
  }
  if ($sawBin -ne 1 -or $sawLicense -ne 1 -or $sawTypes -ne 1) {
    throw 'archive is missing the binary, LICENSE.md, or types/'
  }
}

function Expand-VerifiedTar {
  param(
    [Parameter(Mandatory = $true)][string]$ArchivePath,
    [Parameter(Mandatory = $true)][string]$ExtractDir
  )
  $tar = Get-NativeCommand -Name 'tar'
  if ($null -eq $tar) { throw 'tar is required' }
  New-Item -ItemType Directory -Force -Path $ExtractDir | Out-Null
  $versionText = & $tar.Source --version
  if ($LASTEXITCODE -ne 0) { throw 'tar --version failed' }
  $gnu = $false
  foreach ($line in @($versionText)) {
    if (([string]$line) -match 'GNU tar') { $gnu = $true }
  }
  if ($gnu) {
    & $tar.Source --no-same-owner --no-same-permissions -xzf $ArchivePath -C $ExtractDir
  } else {
    & $tar.Source -xzf $ArchivePath -C $ExtractDir
  }
  if ($LASTEXITCODE -ne 0) { throw 'failed to extract archive' }
}

function Assert-UnixExtractSafe {
  param([Parameter(Mandatory = $true)][string]$ExtractDir)
  $find = Get-NativeCommand -Name 'find'
  if ($null -eq $find) { throw 'find is required' }
  $links = & $find.Source $ExtractDir -type l -print
  if ($LASTEXITCODE -ne 0) { throw 'cannot scan extract directory' }
  foreach ($link in @($links)) {
    if (-not [string]::IsNullOrEmpty([string]$link)) {
      throw 'refusing archive that contains a symlink'
    }
  }
  $total = [int64]0
  $files = & $find.Source $ExtractDir -type f -print
  if ($LASTEXITCODE -ne 0) { throw 'cannot scan extract directory' }
  foreach ($file in @($files)) {
    if ([string]::IsNullOrEmpty([string]$file)) { continue }
    $item = Get-Item -LiteralPath ([string]$file) -Force
    if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
      throw 'refusing archive that contains a symlink'
    }
    $total += [int64]$item.Length
    if ($total -gt $MaxExtractedBytes) {
      throw 'archive expands beyond the size limit'
    }
  }
}

function Install-OptionalNotices {
  param(
    [Parameter(Mandatory = $true)][string]$ExtractDir,
    [Parameter(Mandatory = $true)][string]$DataDir,
    [switch]$UseNativeMove
  )
  $src = Join-Path $ExtractDir 'THIRD_PARTY_NOTICES.md'
  if (-not (Test-Path -LiteralPath $src)) {
    return
  }
  $item = Get-Item -LiteralPath $src -Force
  $reparse = ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0
  if ($item.PSIsContainer -or $reparse) {
    throw 'THIRD_PARTY_NOTICES.md is not a regular file'
  }
  $dest = Join-Path $DataDir 'THIRD_PARTY_NOTICES.md'
  Assert-AncestorChainSafe -LiteralPath $dest
  if (Test-Path -LiteralPath $dest) {
    Assert-NotReparsePoint -LiteralPath $dest
  }
  $tmp = Join-Path $DataDir ('.THIRD_PARTY_NOTICES.md.new.' + [guid]::NewGuid().ToString('n'))
  try {
    Copy-Item -LiteralPath $src -Destination $tmp -Force
    if ($UseNativeMove) {
      Invoke-NativeTool -Name 'mv' -ArgumentList @('-f', $tmp, $dest)
    } else {
      Move-Item -LiteralPath $tmp -Destination $dest -Force
    }
  } catch {
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force }
    throw
  }
  $script:NoticesInstalled = $true
}

function Install-UnixPayload {
  param(
    [Parameter(Mandatory = $true)][string]$ExtractDir,
    [Parameter(Mandatory = $true)][string]$BinName,
    [Parameter(Mandatory = $true)][string]$BinDir,
    [Parameter(Mandatory = $true)][string]$DataDir
  )
  $src = Join-Path $ExtractDir $BinName
  if (-not (Test-Path -LiteralPath $src -PathType Leaf)) {
    throw 'archive binary is not a regular file'
  }
  $srcItem = Get-Item -LiteralPath $src -Force
  if ($srcItem.PSIsContainer -or $srcItem.Length -le 0) {
    throw 'archive binary is not a regular file'
  }
  if (($srcItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
    throw 'archive binary is not a regular file'
  }
  $binDir = $BinDir
  Assert-AncestorChainSafe -LiteralPath $binDir
  New-Item -ItemType Directory -Force -Path $binDir | Out-Null
  $dest = Join-Path $binDir $BinName
  Assert-AncestorChainSafe -LiteralPath $dest
  if (Test-Path -LiteralPath $dest) {
    $existing = Get-Item -LiteralPath $dest -Force
    $reparse = ($existing.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0
    if ($existing.PSIsContainer -or $reparse) {
      throw 'refusing to replace a non-file at the install path'
    }
  }
  $tmp = Join-Path $binDir ('.' + $BinName + '.new.' + [guid]::NewGuid().ToString('n'))
  try {
    Copy-Item -LiteralPath $src -Destination $tmp -Force
    Invoke-NativeTool -Name 'chmod' -ArgumentList @('0755', $tmp)
    Invoke-NativeTool -Name 'mv' -ArgumentList @('-f', $tmp, $dest)
  } catch {
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force }
    throw
  }
  if (-not (Test-Path -LiteralPath $dest -PathType Leaf)) {
    throw 'installed binary is missing'
  }

  $typesSrc = Join-Path $ExtractDir 'types'
  if (-not (Test-Path -LiteralPath $typesSrc -PathType Container)) {
    throw 'types/ is missing'
  }
  $typesRoot = Join-Path $DataDir 'types'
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
  $licenseDest = Join-Path $DataDir 'LICENSE.md'
  Assert-AncestorChainSafe -LiteralPath $licenseDest
  if (Test-Path -LiteralPath $licenseDest) {
    Assert-NotReparsePoint -LiteralPath $licenseDest
  }
  $licenseTmp = Join-Path $DataDir ('.LICENSE.md.new.' + [guid]::NewGuid().ToString('n'))
  try {
    Copy-Item -LiteralPath $licenseSrc -Destination $licenseTmp -Force
    Invoke-NativeTool -Name 'mv' -ArgumentList @('-f', $licenseTmp, $licenseDest)
  } catch {
    if (Test-Path -LiteralPath $licenseTmp) { Remove-Item -LiteralPath $licenseTmp -Force }
    throw
  }
  Install-OptionalNotices -ExtractDir $ExtractDir -DataDir $DataDir -UseNativeMove
  return $dest
}

function Test-UnixPathHas {
  param([Parameter(Mandatory = $true)][string]$Dir)
  $pathValue = $env:PATH
  if ([string]::IsNullOrEmpty($pathValue)) { return $false }
  $sep = [IO.Path]::DirectorySeparatorChar
  $full = [IO.Path]::GetFullPath($Dir).TrimEnd($sep)
  foreach ($part in $pathValue.Split([char[]]@(':'), [StringSplitOptions]::None)) {
    if ([string]::IsNullOrEmpty($part)) { continue }
    try {
      $other = [IO.Path]::GetFullPath($part).TrimEnd($sep)
    } catch {
      continue
    }
    if ([string]::Equals($other, $full, [StringComparison]::Ordinal)) { return $true }
  }
  return $false
}

# Shared production checksum verifier: hash $Path and require an exact
# match with $Expected. -SelfTest exercises THIS function with both a
# matching and a deliberately wrong checksum, so mismatch rejection is
# actually tested (a hash compared to itself would prove nothing).
function Assert-ExpectedChecksum {
  param(
    [Parameter(Mandatory = $true)][string]$Path,
    [Parameter(Mandatory = $true)][AllowEmptyString()][string]$Expected,
    [Parameter(Mandatory = $true)][string]$Label
  )
  $actual = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
  $expectedNorm = $Expected.Trim().ToLowerInvariant()
  if ($expectedNorm.Length -ne 64 -or $actual.Length -ne 64 -or -not [string]::Equals($actual, $expectedNorm, [StringComparison]::Ordinal)) {
    throw "SHA-256 mismatch for $Label"
  }
}

# Parse SHA256SUMS.txt into entries. Throws on a malformed non-empty line,
# so callers can distinguish "genuinely absent from a valid manifest"
# (count 0) from duplicates/malformed manifests (never fall back).
function Get-SumsEntries {
  param([Parameter(Mandatory = $true)][string]$SumsPath)
  $bytes = [IO.File]::ReadAllBytes($SumsPath)
  if ($bytes.Length -lt 1 -or $bytes.Length -gt $MaxSumsBytes) {
    throw 'SHA256SUMS.txt is an unexpected size'
  }
  foreach ($b in $bytes) {
    if ($b -eq 0) { throw 'SHA256SUMS.txt contains NUL' }
  }
  $entries = New-Object System.Collections.Generic.List[object]
  $re = [regex]'^([0-9a-fA-F]{64})  (\S+)$'
  foreach ($raw in [IO.File]::ReadAllLines($SumsPath)) {
    $line = $raw.TrimEnd("`r")
    if ($line.Length -eq 0) { continue }
    $match = $re.Match($line)
    if (-not $match.Success) {
      throw 'SHA256SUMS.txt contains a malformed line'
    }
    $entries.Add(@{ Hash = $match.Groups[1].Value.ToLowerInvariant(); Name = $match.Groups[2].Value })
  }
  return $entries
}

function Get-HashEntryCount {
  param(
    [Parameter(Mandatory = $true)][string]$SumsPath,
    [Parameter(Mandatory = $true)][string]$ArchiveName
  )
  $count = 0
  foreach ($entry in (Get-SumsEntries -SumsPath $SumsPath)) {
    if ($entry.Name -eq $ArchiveName) { $count++ }
  }
  return $count
}

function Get-ExpectedHash {
  param(
    [Parameter(Mandatory = $true)][string]$SumsPath,
    [Parameter(Mandatory = $true)][string]$ArchiveName
  )
  $hits = New-Object System.Collections.Generic.List[string]
  foreach ($entry in (Get-SumsEntries -SumsPath $SumsPath)) {
    if ($entry.Name -eq $ArchiveName) {
      [void]$hits.Add($entry.Hash)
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
  if ($name -eq ($BinName + '.exe') -or $name -eq 'LICENSE.md' -or $name -eq 'THIRD_PARTY_NOTICES.md') { return }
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
    # Pass 1: validate EVERY entry up front (allowlist, traversal, symlink/
    # reparse external attributes, declared sizes, required members) before
    # writing a single file.
    $destComparison = [StringComparison]::Ordinal
    try { if (Test-OnWindows) { $destComparison = [StringComparison]::OrdinalIgnoreCase } } catch { }
    # PowerShell @{} hashtables compare string keys case-INSENSITIVELY on
    # every platform, which would falsely collide case-distinct Unix paths
    # (types/Foo.d.ts vs types/foo.d.ts). Use typed dictionaries carrying
    # the platform comparer (Ordinal on Unix, OrdinalIgnoreCase on
    # Windows) so key equality matches the filesystem semantics.
    $comparer = if (Test-OnWindows) { [StringComparer]::OrdinalIgnoreCase } else { [StringComparer]::Ordinal }
    $destByKey = [System.Collections.Generic.Dictionary[string, bool]]::new($comparer)
    $fileKeys = [System.Collections.Generic.Dictionary[string, bool]]::new($comparer)
    $destSep = [IO.Path]::DirectorySeparatorChar
    foreach ($entry in $zip.Entries) {
      $count++
      if ($count -gt $MaxEntries -or $entry.FullName.Length -gt 256) {
        throw 'refusing zip: too many entries or an overlong name'
      }
      Test-ExpectedZipEntry -EntryName $entry.FullName -BinName $BinName
      $entryDest = Get-SafeExtractPath -ExtractRoot $ExtractDir -EntryName $entry.FullName
      $external = [int64]$entry.ExternalAttributes
      $unixMode = ($external -shr 16) -band 0xFFFF
      $isSymlinkMode = (($unixMode -band 0xF000) -eq 0xA000)
      $isReparse = (($external -band 0x400) -ne 0)
      if ($isSymlinkMode -or $isReparse) {
        throw 'refusing archive that contains a symlink'
      }
      $normalized = $entry.FullName.Replace('\', '/').TrimEnd('/')
      $isDir = $entry.FullName.EndsWith('/') -or $entry.FullName.EndsWith('\') -or [string]::IsNullOrEmpty($entry.Name)
      if (-not $isDir) {
        if ($entry.Length -lt 0 -or $entry.Length -gt $MaxExtractedBytes) {
          throw 'zip entry exceeds the size limit'
        }
        $total += [int64]$entry.Length
        if ($total -gt $MaxExtractedBytes) { throw 'zip expands beyond the size limit' }
      }
      # Duplicate destinations and file/directory collisions are rejected
      # up front, before any file is written: a second entry must never
      # overwrite or pass through an earlier entry's destination. Explicit
      # directory entries that merely contain earlier files (e.g. "types/"
      # after "types/index.d.ts") stay legal; a FILE used as a path
      # component, or a file that is an ancestor of another entry, is not.
      $destKey = $entryDest
      if ($destComparison -eq [StringComparison]::OrdinalIgnoreCase) { $destKey = $entryDest.ToLowerInvariant() }
      if ($destByKey.ContainsKey($destKey)) {
        throw 'refusing zip: duplicate destination path'
      }
      $ancestor = $entryDest
      while (($sepIdx = $ancestor.LastIndexOf([string]$destSep)) -gt 0) {
        $ancestor = $ancestor.Substring(0, $sepIdx)
        $ancestorKey = $ancestor
        if ($destComparison -eq [StringComparison]::OrdinalIgnoreCase) { $ancestorKey = $ancestor.ToLowerInvariant() }
        if ($fileKeys.ContainsKey($ancestorKey)) {
          throw 'refusing zip: file/directory destination collision'
        }
      }
      if (-not $isDir) {
        $destPrefix = $entryDest + [string]$destSep
        foreach ($seenDest in @($destByKey.Keys)) {
          if ($seenDest.StartsWith($destPrefix, $destComparison)) {
            throw 'refusing zip: file/directory destination collision'
          }
        }
      }
      $destByKey[$destKey] = $true
      if (-not $isDir) { $fileKeys[$destKey] = $true }
      if ($normalized -eq ($BinName + '.exe')) { $sawBin = 1 }
      elseif ($normalized -eq 'LICENSE.md') { $sawLicense = 1 }
      elseif ($normalized -eq 'THIRD_PARTY_NOTICES.md') { }
      elseif ($normalized -eq 'types' -or $normalized.StartsWith('types/')) { $sawTypes = 1 }
    }
    if ($sawBin -ne 1 -or $sawLicense -ne 1 -or $sawTypes -ne 1) {
      throw 'archive is missing the binary, LICENSE.md, or types/'
    }
    # Pass 2: extract by streaming each entry through a bounded byte-counting
    # copy. An oversized expanded stream is rejected mid-stream (partial
    # file deleted), never after ExtractToFile has written it all.
    $writtenTotal = [int64]0
    foreach ($entry in $zip.Entries) {
      $dest = Get-SafeExtractPath -ExtractRoot $ExtractDir -EntryName $entry.FullName
      $isDir = $entry.FullName.EndsWith('/') -or $entry.FullName.EndsWith('\') -or [string]::IsNullOrEmpty($entry.Name)
      if ($isDir) {
        New-Item -ItemType Directory -Force -Path $dest | Out-Null
        continue
      }
      $parent = Split-Path -Parent $dest
      if (-not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
      }
      $entryStream = $entry.Open()
      $outStream = $null
      try {
        $outStream = [IO.File]::Create($dest)
        $buffer = New-Object byte[] 65536
        while ($true) {
          $read = $entryStream.Read($buffer, 0, $buffer.Length)
          if ($read -le 0) { break }
          $writtenTotal += $read
          if ($writtenTotal -gt $MaxExtractedBytes) {
            $outStream.Dispose()
            $outStream = $null
            if (Test-Path -LiteralPath $dest) { Remove-Item -LiteralPath $dest -Force }
            throw 'zip expands beyond the size limit'
          }
          $outStream.Write($buffer, 0, $read)
        }
      } finally {
        if ($null -ne $outStream) { $outStream.Dispose() }
        $entryStream.Dispose()
      }
    }
  } finally {
    $zip.Dispose()
  }
  # Declared Length is not the bytes that landed. Recount the tree, and refuse
  # a reparse point or symlink, before the caller installs it.
  Assert-ExtractedPayload -ExtractDir $ExtractDir
  if ($sawBin -ne 1 -or $sawLicense -ne 1 -or $sawTypes -ne 1) {
    throw 'archive is missing the binary, LICENSE.md, or types/'
  }
}

function Test-ReparseOrSymlink {
  param([Parameter(Mandatory = $true)]$Item)
  if (($Item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
    return $true
  }
  $linkProp = $Item.PSObject.Properties['LinkType']
  if ($null -ne $linkProp -and -not [string]::IsNullOrEmpty([string]$linkProp.Value)) {
    return $true
  }
  return $false
}

function Assert-ExtractedPayload {
  param([Parameter(Mandatory = $true)][string]$ExtractDir)
  if (-not (Test-Path -LiteralPath $ExtractDir)) {
    throw 'extract directory is missing'
  }
  $rootItem = Get-Item -LiteralPath $ExtractDir -Force
  if (Test-ReparseOrSymlink -Item $rootItem) {
    throw 'refusing a reparse point in the archive'
  }
  $total = [int64]0
  $pending = New-Object System.Collections.Generic.Queue[string]
  $pending.Enqueue($rootItem.FullName)
  while ($pending.Count -gt 0) {
    $current = $pending.Dequeue()
    foreach ($child in @(Get-ChildItem -LiteralPath $current -Force)) {
      if (Test-ReparseOrSymlink -Item $child) {
        throw 'refusing a reparse point in the archive'
      }
      if ($child.PSIsContainer) {
        $pending.Enqueue($child.FullName)
      } else {
        $total += [int64]$child.Length
        if ($total -gt $MaxExtractedBytes) {
          throw 'archive expands beyond the size limit'
        }
      }
    }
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
    [Parameter(Mandatory = $true)][string]$BinDir,
    [Parameter(Mandatory = $true)][string]$DataDir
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
  Assert-AncestorChainSafe -LiteralPath $BinDir
  Assert-AncestorChainSafe -LiteralPath $DataDir
  $exeName = $BinName + '.exe'
  $srcExe = Join-Path $ExtractDir $exeName
  $srcItem = Get-Item -LiteralPath $srcExe -Force
  if ($srcItem.PSIsContainer -or $srcItem.Length -le 0) {
    throw 'archive binary is not a regular file'
  }
  $binDir = $BinDir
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
  $typesRoot = Join-Path $DataDir 'types'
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
  $licenseDest = Join-Path $DataDir 'LICENSE.md'
  Assert-AncestorChainSafe -LiteralPath $licenseDest
  if (Test-Path -LiteralPath $licenseDest) {
    Assert-NotReparsePoint -LiteralPath $licenseDest
  }
  $licenseTmp = Join-Path $DataDir ('.LICENSE.md.new.' + [guid]::NewGuid().ToString('n'))
  try {
    Copy-Item -LiteralPath $licenseSrc -Destination $licenseTmp -Force
    Move-Item -LiteralPath $licenseTmp -Destination $licenseDest -Force
  } catch {
    if (Test-Path -LiteralPath $licenseTmp) { Remove-Item -LiteralPath $licenseTmp -Force }
    throw
  }
  Install-OptionalNotices -ExtractDir $ExtractDir -DataDir $DataDir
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

# A Windows PATH entry is a single ';'-separated REG_EXPAND_SZ segment: an
# entry containing ';' would split into extra entries, '%' would expand as
# an environment variable, and control characters are never valid. Such an
# entry cannot be represented as one segment — refuse before writing.
function Test-PathEntryRepresentable {
  param([Parameter(Mandatory = $true)][AllowEmptyString()][string]$Entry)
  if ($Entry.Length -eq 0) { return $false }
  if ($Entry.IndexOf(';') -ge 0) { return $false }
  if ($Entry.IndexOf('%') -ge 0) { return $false }
  if ($Entry -match '[\x00-\x1F\x7F]') { return $false }
  return $true
}

# Single-quote a path for sh/bash/zsh as DATA (embedded single quotes use
# the standard '\'' escape), never raw double-quoted interpolation where
# $(...), backticks and $VAR in the path would execute/expand when pasted.
function ConvertTo-ShSingleQuoted {
  param([Parameter(Mandatory = $true)][AllowEmptyString()][string]$Value)
  return ("'" + ($Value -replace "'", "'\''") + "'")
}

function Add-UserPathEntry {
  param([Parameter(Mandatory = $true)][string]$Entry)
  if (-not (Test-PathEntryRepresentable -Entry $Entry)) {
    throw "refusing to add '$Entry' to the user Path: it contains ';', '%', or control characters and cannot be stored as a single PATH entry; add the install directory to Path manually"
  }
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
  param([switch]$BinExplicit)
  # $PSBoundParameters inside a function is the function's, not the script's.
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

# Resolve-InstallDirs (defined above) supersedes the old prefix resolver:
# -InstallDir/VAEL_INSTALL_DIR receives the binary directly, XDG_BIN_HOME
# beats the platform default, and supporting files live under the data dir.

# Dot-sourcing defines the functions and returns. -File, iex, and a scriptblock
# invocation are not ".", so they run the installer.
if ($MyInvocation.InvocationName -eq '.') {
  return
}

if ($PSVersionTable.PSVersion.Major -lt 5 -or ($PSVersionTable.PSVersion.Major -eq 5 -and $PSVersionTable.PSVersion.Minor -lt 1)) {
  throw 'PowerShell 5.1 or newer is required'
}

# Windows PowerShell 5.1 needs this assembly for ZipFile. PowerShell 7+ accepts it too.
Add-Type -AssemblyName System.IO.Compression.FileSystem

if ($Help) {
  Write-Usage
  return
}

$selectedBin = Resolve-SelectedBin -BinExplicit:$($PSBoundParameters.ContainsKey('Bin'))
$explicitTag = $null
if ($PSBoundParameters.ContainsKey('Version')) {
  if ([string]::IsNullOrWhiteSpace($Version)) { throw 'version is empty' }
  $explicitTag = ConvertTo-ReleaseTag $Version
} elseif (-not [string]::IsNullOrWhiteSpace($env:VAEL_VERSION)) {
  $explicitTag = ConvertTo-ReleaseTag $env:VAEL_VERSION
}

$OnWindows = Test-OnWindows
if (-not $OnWindows -and $PSVersionTable.PSVersion.Major -lt 7) {
  throw 'Linux and macOS require PowerShell 7 or newer'
}
$osSlug = 'windows'
if (-not $OnWindows) {
  $osSlug = Get-UnixOsSlug
}
$arch = Get-HostArchSlug -OsSlug $osSlug
$libcSlug = Get-LibcSlug -OsSlug $osSlug -ExplicitLibc $Libc
if ($osSlug -eq 'linux') {
  $target = '{0}-{1}-{2}' -f $osSlug, $arch, $libcSlug
} else {
  $target = '{0}-{1}' -f $osSlug, $arch
}

$skipPath = $false
if ($NoModifyPath -or $env:VAEL_NO_MODIFY_PATH -eq '1') { $skipPath = $true }

if ($SelfTest) {
  Invoke-SelfTest
  return
}

if ($Check) {
  $dirs = Resolve-InstallDirs
  $displayTag = '<latest>'
  if (-not [string]::IsNullOrEmpty($explicitTag)) { $displayTag = $explicitTag }
  # Offline legacy handling: tags <= v0.0.0-alpha.18 shipped the unsuffixed
  # linux-<arch> slug (glibc-only). Print the archive that would actually
  # be installed (manifest-dependent fallback) without any network access.
  $checkTarget = $target
  $legacyCheck = $false
  if ($osSlug -eq 'linux' -and $displayTag -ne '<latest>' -and (Test-LegacyLinuxSlugTag $displayTag)) {
    $legacyTargetCheck = Get-LegacyLinuxTarget $target
    if (-not [string]::IsNullOrEmpty($legacyTargetCheck)) {
      $checkTarget = $legacyTargetCheck
      $legacyCheck = $true
    }
  }
  Write-Host "target: $target"
  Write-Host "version: $displayTag"
  $checkNames = @()
  if ($selectedBin -eq 'all') { $checkNames = @('vjs', 'vjs-lite') } else { $checkNames = @($selectedBin) }
  foreach ($checkName in $checkNames) {
    if ($OnWindows) {
      Write-Host ('archive: {0}-{1}-windows-{2}.zip' -f $checkName, $displayTag, $arch)
    } else {
      Write-Host ('archive: {0}-{1}-{2}.tar.gz' -f $checkName, $displayTag, $checkTarget)
    }
  }
  if ($legacyCheck) {
    Write-Host "archive_note: legacy glibc naming for tags <= v0.0.0-alpha.18 ($checkTarget without a libc suffix); install falls back to this slug only if the suffixed archive is absent from SHA256SUMS.txt"
  }
  Write-Host "bin_dir: $($dirs.BinDir)"
  Write-Host "data_dir: $($dirs.DataDir)"
  if ($legacyCheck -and $libcSlug -eq 'musl') {
    throw 'musl binaries require v0.0.0-alpha.19 or later: legacy archives (<= v0.0.0-alpha.18) are glibc-only and are never used on musl (or pass -Libc glibc on a glibc host)'
  }
  return
}

Enable-Tls12
$resolvedDirs = Resolve-InstallDirs -Create
$binDirResolved = $resolvedDirs.BinDir
$dataDirResolved = $resolvedDirs.DataDir
$tempRoot = $null
try {
  Assert-ScratchOutsideInstallDirs -ScratchRoot ([IO.Path]::GetTempPath())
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
  Write-Host "vaeljs: installing $selectedBin $tag ($target) into $binDirResolved"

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
    if ($OnWindows) {
      $archiveName = '{0}-{1}-windows-{2}.zip' -f $binName, $tag, $arch
    } else {
      $archiveName = '{0}-{1}-{2}.tar.gz' -f $binName, $tag, $target
    }
    # Resolve the checksum before downloading so a legacy-slug pin
    # (<= v0.0.0-alpha.18) falls back cleanly, and nothing is fetched blind.
    # Legacy linux-<arch> archives are glibc-only: NEVER fall back to them
    # on musl. Fallback happens only when the preferred slug is genuinely
    # absent (count 0) from a valid manifest — never on duplicates or
    # malformed manifests.
    $expected = $null
    try {
      $expected = Get-ExpectedHash -SumsPath $sumsPath -ArchiveName $archiveName
    } catch {
      $expected = $null
      if ($osSlug -eq 'linux' -and $libcSlug -eq 'musl') {
        throw "no musl archive ($archiveName) in SHA256SUMS.txt for $tag; musl binaries require v0.0.0-alpha.19 or later (or pass -Libc glibc on a glibc host)"
      }
      if ($osSlug -eq 'linux' -and (Test-LegacyLinuxSlugTag $tag)) {
        $legacyTarget = Get-LegacyLinuxTarget $target
        if (-not [string]::IsNullOrEmpty($legacyTarget)) {
          if ((Get-HashEntryCount -SumsPath $sumsPath -ArchiveName $archiveName) -ne 0) { throw }
          $archiveName = '{0}-{1}-{2}.tar.gz' -f $binName, $tag, $legacyTarget
          $expected = Get-ExpectedHash -SumsPath $sumsPath -ArchiveName $archiveName
        }
      }
      if ([string]::IsNullOrEmpty($expected)) { throw }
    }
    $archivePath = Join-Path $tempRoot $archiveName
    $archiveUrl = '{0}/{1}/{2}' -f $ReleaseBase, $tag, $archiveName
    Write-Host "vaeljs: downloading $archiveName"
    Save-HttpsFile -Url $archiveUrl -Destination $archivePath -MaxBytes $MaxArchiveBytes
    Assert-ExpectedChecksum -Path $archivePath -Expected $expected -Label $archiveName
    $extractDir = Join-Path $tempRoot ('extract-' + $binName)
    if ($OnWindows) {
      # Checksum matched. Clear Mark-of-the-Web before extraction. Windows only.
      Unblock-VerifiedFile -LiteralPath $archivePath
      Expand-VerifiedZip -ArchivePath $archivePath -ExtractDir $extractDir -BinName $binName
      $exe = Install-ExtractedTree -ExtractDir $extractDir -BinName $binName -BinDir $binDirResolved -DataDir $dataDirResolved
    } else {
      Assert-TarMembers -ArchivePath $archivePath -BinName $binName
      Expand-VerifiedTar -ArchivePath $archivePath -ExtractDir $extractDir
      Assert-UnixExtractSafe -ExtractDir $extractDir
      $exe = Install-UnixPayload -ExtractDir $extractDir -BinName $binName -BinDir $binDirResolved -DataDir $dataDirResolved
    }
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
  Write-Host "license: $(Join-Path $dataDirResolved 'LICENSE.md')"
  if ($script:NoticesInstalled) {
    Write-Host "notices: $(Join-Path $dataDirResolved 'THIRD_PARTY_NOTICES.md')"
  }

  $binDir = $binDirResolved
  if ($skipPath) {
    Write-Host "vaeljs: -NoModifyPath set. Add this directory to Path if it is missing: $binDir"
  } elseif ($OnWindows) {
    Add-UserPathEntry -Entry $binDir
    Write-Host "vaeljs: user Path includes $binDir"
  } elseif (-not (Test-UnixPathHas -Dir $binDir)) {
    Write-Host ''
    Write-Host ($binDir + ' is not on PATH. Shell profiles were not modified. Add it with:')
    Write-Host ''
    # The path is single-quoted as data ('\''-escaped): a path containing
    # $, backticks or quotes must not become code when the hint is pasted.
    Write-Host ('  export PATH=' + (ConvertTo-ShSingleQuoted -Value $binDir) + ':"$PATH"')
    Write-Host ''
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
