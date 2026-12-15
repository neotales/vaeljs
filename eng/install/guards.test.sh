#!/usr/bin/env bash
# Regression guards for install.sh and install.ps1. No network. Fixtures are
# synthetic tar -tv lines and a fake wget. Bash 3.2 compatible callers; this
# harness itself may use the system bash.

set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
INSTALL_SH="${ROOT}/install.sh"
INSTALL_PS1="${ROOT}/install.ps1"
TMP=$(mktemp -d "${TMPDIR:-/tmp}/vaeljs-install-guards.XXXXXX")
trap 'rm -rf -- "${TMP}"' EXIT
FAILED=0

fail() {
  printf 'FAIL: %s\n' "$*" >&2
  FAILED=1
}

ok() {
  printf 'ok: %s\n' "$*"
}

# shellcheck source=../../install.sh
. "${INSTALL_SH}"

SPOOF='-rw-r--r--  1 Jan  staff  400000000000 Dec  9 10:00 vjs'
LINK='-rwxr-xr-x  2 root wheel       0 Dec  9 10:00 vjs link to ../outside'
ARROW='-rwxr-xr-x  1 root wheel       0 Dec  9 10:00 vjs -> ../outside'
SMALL_JAN='-rw-r--r--  1 Jan  staff  42 Dec  9 10:00 vjs'
ISO_LINE='-rw-r--r-- dev/dev           1 2026-12-09 10:03 vjs'
YEAR_LINE='-rw-r--r--  1 root wheel  99 Dec  9  2024 vjs'

size=$(member_size_from_verbose "${SPOOF}") || fail "spoof size parser failed"
if [[ "${size}" == "400000000000" ]]; then
  ok "install.sh spoof size is 400000000000"
else
  fail "install.sh spoof size is '${size}', expected 400000000000"
fi
if [[ "${size}" == "1" ]]; then
  fail "install.sh spoof size was the link count"
fi

err="${TMP}/spoof.err"
if accept_tar_verbose_member "${SPOOF}" >"${TMP}/spoof.out" 2>"${err}"; then
  fail "install.sh accepted the 400000000000-byte member"
else
  if grep -q 'size limit' "${err}"; then
    ok "install.sh rejected spoof member over 256 MiB"
  else
    fail "install.sh spoof rejection was not the size cap: $(cat "${err}")"
  fi
fi

if accept_tar_verbose_member "${LINK}" >"${TMP}/link.out" 2>"${err}"; then
  fail "install.sh accepted bsdtar hardlink"
else
  ok "install.sh rejected bsdtar hardlink before extract"
fi
if accept_tar_verbose_member "${ARROW}" >"${TMP}/arrow.out" 2>"${err}"; then
  fail "install.sh accepted arrow hardlink"
else
  ok "install.sh rejected '->' hardlink line"
fi

small_size=$(member_size_from_verbose "${SMALL_JAN}") || fail "Jan owner small parse failed"
if [[ "${small_size}" == "42" ]]; then
  ok "install.sh Jan owner does not hide size 42"
else
  fail "install.sh Jan owner size is '${small_size}', expected 42"
fi
iso_size=$(member_size_from_verbose "${ISO_LINE}") || fail "ISO parse failed"
if [[ "${iso_size}" == "1" ]]; then
  ok "install.sh ISO verbose size is 1"
else
  fail "install.sh ISO size is '${iso_size}', expected 1"
fi
year_size=$(member_size_from_verbose "${YEAR_LINE}") || fail "year-form parse failed"
if [[ "${year_size}" == "99" ]]; then
  ok "install.sh month/year verbose size is 99"
else
  fail "install.sh month/year size is '${year_size}', expected 99"
fi

# Positional columns. Owner and group are never dates, so these return the
# real size (not the link count) and the accept gate rejects the cap.
BSD_DATE_OWNER='-rw-r--r--  1 2026-12-09 10:00 400000000000 Dec  9 10:00 vjs'
BSD_JAN_OWNER='-rw-r--r--  1 Jan staff 400000000000 Dec  9 10:00 vjs'
GNU_DATE_OWNER='-rw-r--r-- 2026-12-09/10:00 400000000000 2026-12-09 10:00 vjs'

assert_oversize_line() {
  local label="$1"
  local line="$2"
  local got=""
  got=$(member_size_from_verbose "${line}") || {
    fail "${label}: size parser failed"
    return 0
  }
  if [[ "${got}" == "400000000000" ]]; then
    ok "${label}: size is 400000000000"
  else
    fail "${label}: size is '${got}', expected 400000000000"
  fi
  if [[ "${got}" == "1" ]]; then
    fail "${label}: size was 1"
  fi
  if accept_tar_verbose_member "${line}" >"${TMP}/over.out" 2>"${err}"; then
    fail "${label}: accepted a 400000000000-byte member"
  elif grep -q 'size limit' "${err}"; then
    ok "${label}: rejected over 256 MiB"
  else
    fail "${label}: rejection was not the size cap: $(cat "${err}")"
  fi
  return 0
}

assert_oversize_line "install.sh bsdtar owner 2026-12-09 group 10:00" "${BSD_DATE_OWNER}"
assert_oversize_line "install.sh bsdtar Jan owner" "${BSD_JAN_OWNER}"
assert_oversize_line "install.sh GNU tar owner 2026-12-09/10:00" "${GNU_DATE_OWNER}"

gnu_month=$(member_size_from_verbose '-rw-r--r-- dev/dev 99 Dec 9 2024 vjs') || fail "GNU month/year parse failed"
if [[ "${gnu_month}" == "99" ]]; then
  ok "install.sh GNU month/year size is 99"
else
  fail "install.sh GNU month/year size is '${gnu_month}', expected 99"
fi
bsd_iso=$(member_size_from_verbose '-rw-r--r--  1 root wheel 7 2026-12-09 10:03 vjs') || fail "bsdtar ISO parse failed"
if [[ "${bsd_iso}" == "7" ]]; then
  ok "install.sh bsdtar ISO size is 7"
else
  fail "install.sh bsdtar ISO size is '${bsd_iso}', expected 7"
fi
bsd_iso_sec=$(member_size_from_verbose '-rw-r--r--  1 root wheel 8 2026-12-09 10:03:45 vjs') || fail "bsdtar ISO seconds parse failed"
if [[ "${bsd_iso_sec}" == "8" ]]; then
  ok "install.sh bsdtar ISO seconds size is 8"
else
  fail "install.sh bsdtar ISO seconds size is '${bsd_iso_sec}', expected 8"
fi
small_date_owner=$(member_size_from_verbose '-rw-r--r--  1 2026-12-09 10:00 42 Dec  9 10:00 vjs') || fail "date-shaped owner small parse failed"
if [[ "${small_date_owner}" == "42" ]]; then
  ok "install.sh date-shaped owner does not hide size 42"
else
  fail "install.sh date-shaped owner size is '${small_date_owner}', expected 42"
fi

if member_size_from_verbose '-rw-r--r-- owner group 12 Dec 9 10:00 vjs' >"${TMP}/neither.out" 2>"${TMP}/neither.err"; then
  fail "install.sh accepted a line that is neither GNU tar nor bsdtar"
else
  ok "install.sh rejected a line that matches neither tar layout"
fi
if member_size_from_verbose '-rw-r--r--  1 2026-12-09 10:00 42 not-a-date leftover vjs' >"${TMP}/baddate.out" 2>"${TMP}/baddate.err"; then
  fail "install.sh treated owner 2026-12-09 as the date column"
else
  ok "install.sh failed closed when field[5] is not a date"
fi
if member_size_from_verbose '-rw-r--r-- 2026-12-09/10:00 42 not-a-date vjs' >"${TMP}/gnubad.out" 2>"${TMP}/gnubad.err"; then
  fail "install.sh accepted a GNU line whose date column is not a date"
else
  ok "install.sh failed closed when GNU field[3] is not a date"
fi

write_fake_tar() {
  cat > "${TMP}/tar" << 'EOF'
#!/bin/bash
printf '%s\n' "$*" >> "${TAR_CALLS_LOG}"
flags=""
for arg in "$@"; do
  case "${arg}" in
    -*) flags="${flags}${arg}" ;;
  esac
done
case "${flags}" in
  *x*)
    printf 'EXTRACT\n' >> "${TAR_CALLS_LOG}"
    exit 0
    ;;
  *v*)
    cat "${TAR_VERBOSE_FIXTURE}"
    exit 0
    ;;
  *t*)
    cat "${TAR_NAMES_FIXTURE}"
    exit 0
    ;;
esac
printf 'unexpected tar: %s\n' "$*" >&2
exit 1
EOF
  chmod 0755 "${TMP}/tar"
}

run_listing_case() {
  local label="$1"
  local verbose="$2"
  local expect="$3"
  local calls="${TMP}/tar-calls"
  local names="${TMP}/names"
  local vfile="${TMP}/verbose"
  local list="${TMP}/list"
  local archive="${TMP}/archive.tar.gz"
  printf 'vjs\nLICENSE.md\ntypes/index.d.ts\n' > "${names}"
  printf '%s\n' "${verbose}" > "${vfile}"
  : > "${archive}"
  : > "${calls}"
  write_fake_tar
  hash -r
  local rc=0
  if TAR_CALLS_LOG="${calls}" TAR_VERBOSE_FIXTURE="${vfile}" TAR_NAMES_FIXTURE="${names}" \
    PATH="${TMP}:${PATH}" assert_archive_members "${archive}" vjs "${list}" >"${TMP}/list.out" 2>"${TMP}/list.err"; then
    rc=0
  else
    rc=1
  fi
  if [[ "${expect}" == "reject" ]]; then
    if [[ "${rc}" -eq 0 ]]; then
      fail "${label}: assert_archive_members accepted the archive"
    elif grep -q EXTRACT "${calls}"; then
      fail "${label}: tar extract ran"
    else
      ok "${label}: rejected before extract"
    fi
  else
    if [[ "${rc}" -ne 0 ]]; then
      fail "${label}: assert_archive_members rejected a valid archive: $(cat "${TMP}/list.err")"
    elif grep -q EXTRACT "${calls}"; then
      fail "${label}: tar extract ran inside the listing gate"
    else
      ok "${label}: listing gate accepted a normal archive"
    fi
  fi
}

# set -e would abort on the expected non-zero. Run the helper in a conditional.
if ! run_listing_case "spoof listing" "${SPOOF}"$'\n''-rw-r--r--  1 Jan  staff  12 Dec  9 10:00 LICENSE.md'$'\n''-rw-r--r--  1 Jan  staff  8 Dec  9 10:00 types/index.d.ts' reject; then
  fail "spoof listing harness failed"
fi
if ! run_listing_case "date-owner spoof listing" "${BSD_DATE_OWNER}"$'\n''-rw-r--r--  1 root wheel  12 Dec  9 10:00 LICENSE.md'$'\n''-rw-r--r--  1 root wheel  8 Dec  9 10:00 types/index.d.ts' reject; then
  fail "date-owner spoof listing harness failed"
fi
if ! run_listing_case "gnu date-owner spoof listing" "${GNU_DATE_OWNER}"$'\n''-rw-r--r-- dev/dev  12 2026-12-09 10:00 LICENSE.md'$'\n''-rw-r--r-- dev/dev  8 2026-12-09 10:00 types/index.d.ts' reject; then
  fail "gnu date-owner spoof listing harness failed"
fi
if ! run_listing_case "hardlink listing" "${LINK}"$'\n''-rw-r--r--  1 root wheel  12 Dec  9 10:00 LICENSE.md'$'\n''-rw-r--r--  1 root wheel  8 Dec  9 10:00 types/index.d.ts' reject; then
  fail "hardlink listing harness failed"
fi
if ! run_listing_case "jan owner listing" "${SMALL_JAN}"$'\n''-rw-r--r--  1 Jan  staff  12 Dec  9 10:00 LICENSE.md'$'\n''-rw-r--r--  1 Jan  staff  8 Dec  9 10:00 types/index.d.ts' accept; then
  fail "jan owner listing harness failed"
fi

# Zip listing uses the same pre-extract gate (tar -tvf, no -z).
zip_calls="${TMP}/zip-calls"
printf 'vjs.exe\nLICENSE.md\ntypes/index.d.ts\n' > "${TMP}/zip-names"
printf '%s\n' "${LINK}" > "${TMP}/zip-verbose"
printf '%s\n' '-rw-r--r--  1 root wheel  12 Dec  9 10:00 LICENSE.md' >> "${TMP}/zip-verbose"
printf '%s\n' '-rw-r--r--  1 root wheel  8 Dec  9 10:00 types/index.d.ts' >> "${TMP}/zip-verbose"
: > "${zip_calls}"
write_fake_tar
if TAR_CALLS_LOG="${zip_calls}" TAR_VERBOSE_FIXTURE="${TMP}/zip-verbose" TAR_NAMES_FIXTURE="${TMP}/zip-names" \
  PATH="${TMP}:${PATH}" assert_zip_members_tar "${TMP}/archive.zip" vjs "${TMP}/zip-list" >"${TMP}/zip.out" 2>"${TMP}/zip.err"; then
  fail "install.sh zip tar listing accepted a hardlink"
elif grep -q EXTRACT "${zip_calls}"; then
  fail "install.sh zip tar listing extracted a hardlink"
else
  ok "install.sh zip tar listing rejected hardlink before extract"
fi

wget_bin="${TMP}/wget-bin"
mkdir -p "${wget_bin}"
cat > "${wget_bin}/wget" << 'PY'
#!/usr/bin/python3
import os, sys
url = sys.argv[-1]
count_path = os.environ["WGET_BYTES_FILE"]
written = 0

def finish(code):
    with open(count_path, "w") as handle:
        handle.write(str(written))
    os._exit(code)

try:
    if "payload-small" in url:
        data = b"vaeljs-ok-payload\n"
        sys.stdout.buffer.write(data)
        sys.stdout.buffer.flush()
        written = len(data)
        finish(0)
    if "payload-exact" in url:
        data = b"x" * 1024
        sys.stdout.buffer.write(data)
        sys.stdout.buffer.flush()
        written = len(data)
        finish(0)
    chunk = b"x" * 4096
    limit = 2 * 1024 * 1024
    while written < limit:
        count = sys.stdout.buffer.write(chunk)
        written += count
        if written % 16384 == 0:
            sys.stdout.buffer.flush()
    sys.stdout.buffer.flush()
    finish(0)
except BrokenPipeError:
    finish(141)
except Exception as exc:
    sys.stderr.write(type(exc).__name__ + ": " + str(exc) + "\n")
    finish(1)
PY
chmod 0755 "${wget_bin}/wget"
for tool in wc tr rm head; do
  ln -s "$(command -v "${tool}")" "${wget_bin}/${tool}"
done

run_wget_case() {
  local url="$1"
  local max_bytes="$2"
  local expect="$3"
  local dest="${TMP}/wget-dest"
  local bytes="${TMP}/wget-bytes"
  local rc=0
  local written=0
  rm -f -- "${dest}" "${bytes}"
  (
    export WGET_BYTES_FILE="${bytes}"
    export PATH="${wget_bin}"
    hash -r
    if command -v curl >/dev/null 2>&1; then
      printf 'curl-visible\n' > "${TMP}/wget-note"
      exit 1
    fi
    if download "${url}" "${dest}" "${max_bytes}" 5; then
      printf '0\n' > "${TMP}/wget-rc"
    else
      printf '1\n' > "${TMP}/wget-rc"
    fi
  ) || {
    fail "wget case still sees curl or the harness failed"
    return 0
  }
  rc=$(tr -d '[:space:]' < "${TMP}/wget-rc")
  if [[ -f "${bytes}" ]]; then
    written=$(tr -d '[:space:]' < "${bytes}")
  fi
  if [[ "${expect}" == "ok" ]]; then
    if [[ "${rc}" -ne 0 || ! -f "${dest}" ]]; then
      fail "wget valid payload failed (rc=${rc})"
      return 0
    fi
    if [[ "${written}" -eq 0 || "${written}" -gt "${max_bytes}" ]]; then
      fail "wget valid payload wrote ${written} bytes"
      return 0
    fi
    ok "wget valid payload succeeded (${written} bytes)"
  else
    if [[ "${rc}" -eq 0 ]]; then
      fail "wget oversized payload was accepted"
      return 0
    fi
    if [[ -f "${dest}" ]]; then
      fail "wget oversized payload left a file behind"
      return 0
    fi
    if [[ ! "${written}" =~ ^[0-9]+$ ]] || [[ "${written}" -le "${max_bytes}" ]]; then
      fail "wget oversized payload did not attempt a larger body (wrote ${written})"
      return 0
    fi
    # Cap is max_bytes+1 on disk. The producer may fill a pipe buffer after
    # head stops, but it must not stream the 2 MiB body.
    if [[ "${written}" -ge 262144 ]]; then
      fail "wget oversized payload was not capped (wrote ${written})"
      return 0
    fi
    ok "wget oversized payload rejected after ${written} bytes"
  fi
}

if ! run_wget_case "https://github.com/neotales/vaeljs/releases/download/v0.0.0-alpha.11/payload-small" 1024 ok; then
  fail "wget small harness failed"
fi
if ! run_wget_case "https://github.com/neotales/vaeljs/releases/download/v0.0.0-alpha.11/payload-exact" 1024 ok; then
  fail "wget exact harness failed"
fi
if ! run_wget_case "https://github.com/neotales/vaeljs/releases/download/v0.0.0-alpha.11/payload-huge" 1024 reject; then
  fail "wget huge harness failed"
fi

# --- Shared bin dir, XDG precedence, libc/arch selection, legacy slugs ---
if [[ "$(normalize_arch_slug x64)" == "amd64" && "$(normalize_arch_slug amd64)" == "amd64" && "$(normalize_arch_slug aarch64)" == "arm64" ]]; then
  ok "install.sh arch normalisation x64/amd64/aarch64"
else
  fail "install.sh arch normalisation failed"
fi
if normalize_arch_slug bogus >/dev/null 2>&1; then
  fail "install.sh accepted bogus arch"
else
  ok "install.sh rejected bogus arch"
fi
if [[ "$(normalize_libc_value gnu)" == "glibc" && "$(normalize_libc_value MUSL)" == "musl" ]]; then
  ok "install.sh libc normalisation gnu/musl"
else
  fail "install.sh libc normalisation failed"
fi
if normalize_libc_value bogus >/dev/null 2>&1; then
  fail "install.sh accepted bogus libc"
else
  ok "install.sh rejected bogus libc"
fi
if version_uses_legacy_linux_slug "v0.0.0-alpha.18" && ! version_uses_legacy_linux_slug "v0.0.0-alpha.19"; then
  ok "install.sh legacy slug gate alpha.18/alpha.19"
else
  fail "install.sh legacy slug gate failed"
fi
if [[ "$(legacy_target_for linux-arm64-musl)" == "linux-arm64" && "$(legacy_target_for linux-amd64-glibc)" == "linux-amd64" ]]; then
  ok "install.sh legacy target strips libc suffix"
else
  fail "install.sh legacy target failed"
fi

if [[ "$(uname -s)" == "Linux" ]]; then
  if ( LIBC="gnu"; ARCH=x64 detect_target >/dev/null 2>&1 && [[ "${TARGET}" == "linux-amd64-glibc" ]] ); then
    ok "install.sh ARCH/LIBC target linux-amd64-glibc"
  else
    fail "install.sh ARCH=x64 LIBC=gnu target mismatch"
  fi
  if ( LIBC="musl"; ARCH=arm64 detect_target >/dev/null 2>&1 && [[ "${TARGET}" == "linux-arm64-musl" ]] ); then
    ok "install.sh ARCH=arm64 LIBC=musl target linux-arm64-musl"
  else
    fail "install.sh ARCH=arm64 LIBC=musl target mismatch"
  fi
  xdg_bin="${TMP}/xdg-bin"
  xdg_data="${TMP}/xdg-data"
  if ( unset VAEL_INSTALL_DIR; INSTALL_DIR=""; LIBC=""; export XDG_BIN_HOME="${xdg_bin}" XDG_DATA_HOME="${xdg_data}"; detect_target >/dev/null 2>&1; resolve_install_dirs 0 >/dev/null 2>&1; [[ "${BIN_DIR}" == "${xdg_bin}" && "${DATA_DIR}" == "${xdg_data}/vaeljs" && ! -e "${xdg_bin}" ]] ); then
    ok "install.sh XDG_BIN_HOME/XDG_DATA_HOME precedence, --check creates nothing"
  else
    fail "install.sh XDG precedence failed"
  fi
  if ( INSTALL_DIR="${TMP}/explicit-bin"; LIBC=""; export XDG_BIN_HOME="${xdg_bin}"; detect_target >/dev/null 2>&1; resolve_install_dirs 0 >/dev/null 2>&1; [[ "${BIN_DIR}" == "${TMP}/explicit-bin" ]] ); then
    ok "install.sh explicit install dir beats XDG_BIN_HOME"
  else
    fail "install.sh explicit install dir precedence failed"
  fi
  check_out=$(
    unset XDG_BIN_HOME XDG_DATA_HOME VAEL_INSTALL_DIR
    ARCH=arm64 VAEL_LIBC=musl VAEL_VERSION=v0.0.0-alpha.19 bash "${INSTALL_SH}" --check
  )
  if grep -q 'archive: vjs-v0.0.0-alpha.19-linux-arm64-musl.tar.gz' <<<"${check_out}" && grep -q 'bin_dir: ' <<<"${check_out}" && grep -q 'data_dir: ' <<<"${check_out}"; then
    ok "install.sh --check prints musl archive, bin dir, data dir"
  else
    fail "install.sh --check output unexpected: ${check_out}"
  fi
  if bash "${INSTALL_SH}" --self-test >"${TMP}/selftest.out" 2>&1 && grep -q 'self-test: ok' "${TMP}/selftest.out"; then
    ok "install.sh --self-test passes offline"
  else
    fail "install.sh --self-test failed: $(cat "${TMP}/selftest.out")"
  fi
fi

cat > "${TMP}/ps-guards.ps1" << 'PS1'
param(
  [Parameter(Mandatory = $true)]
  [string]$InstallPs1
)
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($InstallPs1)) {
  throw 'FAIL: install.ps1 path was not passed'
}
if (-not (Test-Path -LiteralPath $InstallPs1 -PathType Leaf)) {
  throw "FAIL: install.ps1 not found: $InstallPs1"
}
. $InstallPs1

function Assert-True {
  param([bool]$Cond, [string]$Label)
  if (-not $Cond) { throw "FAIL: $Label" }
  Write-Output "ok: $Label"
}

$spoof = '-rw-r--r--  1 Jan  staff  400000000000 Dec  9 10:00 vjs'
$size = Get-TarMemberSize -Line $spoof
Assert-True ($size -eq 400000000000) "install.ps1 spoof size is 400000000000"
Assert-True ($size -ne 1) "install.ps1 spoof size is not the link count"
$rejected = $false
$msg = ''
try {
  Assert-TarVerboseMember -Line $spoof | Out-Null
} catch {
  $rejected = $true
  $msg = $_.Exception.Message
}
Assert-True ($rejected -and $msg -match 'size limit') "install.ps1 rejected spoof member over 256 MiB ($msg)"

$link = '-rwxr-xr-x  2 root wheel       0 Dec  9 10:00 vjs link to ../outside'
$rejected = $false
$msg = ''
try {
  Assert-TarVerboseMember -Line $link | Out-Null
} catch {
  $rejected = $true
  $msg = $_.Exception.Message
}
Assert-True ($rejected -and $msg -match 'not a regular file') "install.ps1 rejected bsdtar hardlink ($msg)"

$arrow = '-rwxr-xr-x  1 root wheel       0 Dec  9 10:00 vjs -> ../outside'
$rejected = $false
try { Assert-TarVerboseMember -Line $arrow | Out-Null } catch { $rejected = $true }
Assert-True $rejected "install.ps1 rejected arrow hardlink"

$small = Get-TarMemberSize -Line '-rw-r--r--  1 Jan  staff  42 Dec  9 10:00 vjs'
Assert-True ($small -eq 42) "install.ps1 Jan owner does not hide size 42"
$iso = Get-TarMemberSize -Line '-rw-r--r-- dev/dev           1 2026-12-09 10:03 vjs'
Assert-True ($iso -eq 1) "install.ps1 ISO verbose size is 1"

function Assert-OversizeLine {
  param([string]$Label, [string]$Line)
  $parsed = Get-TarMemberSize -Line $Line
  Assert-True ($parsed -eq 400000000000) "install.ps1 $Label size is 400000000000 (got $parsed)"
  Assert-True ($parsed -ne 1) "install.ps1 $Label size is not 1"
  $rejected = $false
  $msg = ''
  try { Assert-TarVerboseMember -Line $Line | Out-Null } catch { $rejected = $true; $msg = $_.Exception.Message }
  Assert-True ($rejected -and $msg -match 'size limit') "install.ps1 rejected $Label ($msg)"
}

Assert-OversizeLine -Label 'bsdtar owner 2026-12-09 group 10:00' -Line '-rw-r--r--  1 2026-12-09 10:00 400000000000 Dec  9 10:00 vjs'
Assert-OversizeLine -Label 'bsdtar Jan owner' -Line '-rw-r--r--  1 Jan staff 400000000000 Dec  9 10:00 vjs'
Assert-OversizeLine -Label 'GNU tar owner 2026-12-09/10:00' -Line '-rw-r--r-- 2026-12-09/10:00 400000000000 2026-12-09 10:00 vjs'

$gnuMonth = Get-TarMemberSize -Line '-rw-r--r-- dev/dev 99 Dec 9 2024 vjs'
Assert-True ($gnuMonth -eq 99) "install.ps1 GNU month/year size is 99"
$bsdIso = Get-TarMemberSize -Line '-rw-r--r--  1 root wheel 7 2026-12-09 10:03 vjs'
Assert-True ($bsdIso -eq 7) "install.ps1 bsdtar ISO size is 7"
$bsdIsoSec = Get-TarMemberSize -Line '-rw-r--r--  1 root wheel 8 2026-12-09 10:03:45 vjs'
Assert-True ($bsdIsoSec -eq 8) "install.ps1 bsdtar ISO seconds size is 8"
$smallDateOwner = Get-TarMemberSize -Line '-rw-r--r--  1 2026-12-09 10:00 42 Dec  9 10:00 vjs'
Assert-True ($smallDateOwner -eq 42) "install.ps1 date-shaped owner does not hide size 42"

function Assert-SizeFails {
  param([string]$Label, [string]$Line)
  $threw = $false
  try { Get-TarMemberSize -Line $Line | Out-Null } catch { $threw = $true }
  Assert-True $threw "install.ps1 $Label parser failed closed"
  $rejected = $false
  try { Assert-TarVerboseMember -Line $Line | Out-Null } catch { $rejected = $true }
  Assert-True $rejected "install.ps1 $Label accept rejected"
}

Assert-SizeFails -Label 'neither layout' -Line '-rw-r--r-- owner group 12 Dec 9 10:00 vjs'
Assert-SizeFails -Label 'bsdtar field[5] not a date' -Line '-rw-r--r--  1 2026-12-09 10:00 42 not-a-date leftover vjs'
Assert-SizeFails -Label 'GNU field[3] not a date' -Line '-rw-r--r-- 2026-12-09/10:00 42 not-a-date vjs'

if (Get-Variable -Name MaxExpandBytes -ErrorAction SilentlyContinue) {
  throw 'FAIL: MaxExpandBytes is still defined'
}
if (Get-Variable -Name MaxEntryBytes -ErrorAction SilentlyContinue) {
  throw 'FAIL: MaxEntryBytes is still defined'
}
Assert-True ($MaxExtractedBytes -eq 268435456) "install.ps1 zip cap is 256 MiB"

$savedCap = $MaxExtractedBytes
$extract = Join-Path ([IO.Path]::GetTempPath()) ('vael-extract-' + [guid]::NewGuid().ToString('n'))
New-Item -ItemType Directory -Path $extract | Out-Null
try {
  $file = Join-Path $extract 'payload'
  [IO.File]::WriteAllBytes($file, (New-Object byte[] 32))
  $MaxExtractedBytes = 16
  $rejected = $false
  $msg = ''
  try { Assert-ExtractedPayload -ExtractDir $extract } catch { $rejected = $true; $msg = $_.Exception.Message }
  Assert-True ($rejected -and $msg -match 'size limit') "install.ps1 recount rejects bytes on disk ($msg)"
  $MaxExtractedBytes = 100
  Assert-ExtractedPayload -ExtractDir $extract
  Write-Output 'ok: install.ps1 recount accepts a small tree'
  $linkPath = Join-Path $extract 'link'
  New-Item -ItemType SymbolicLink -Path $linkPath -Target $file | Out-Null
  $rejected = $false
  $msg = ''
  try { Assert-ExtractedPayload -ExtractDir $extract } catch { $rejected = $true; $msg = $_.Exception.Message }
  Assert-True ($rejected -and $msg -match 'reparse') "install.ps1 recount rejects a symlink ($msg)"
} finally {
  $MaxExtractedBytes = $savedCap
  if (Test-Path -LiteralPath $extract) { Remove-Item -LiteralPath $extract -Recurse -Force }
}

$fakeRoot = Join-Path ([IO.Path]::GetTempPath()) ('vael-tar-' + [guid]::NewGuid().ToString('n'))
New-Item -ItemType Directory -Path $fakeRoot | Out-Null
try {
  $tar = Join-Path $fakeRoot 'tar'
  $calls = Join-Path $fakeRoot 'calls'
  $verbose = Join-Path $fakeRoot 'verbose'
  $names = Join-Path $fakeRoot 'names'
  Set-Content -LiteralPath $names -Value "vjs`nLICENSE.md`ntypes/index.d.ts`n" -NoNewline
  $verboseText = "-rwxr-xr-x  2 root wheel       0 Dec  9 10:00 vjs link to ../outside`n-rw-r--r--  1 root wheel  12 Dec  9 10:00 LICENSE.md`n-rw-r--r--  1 root wheel  8 Dec  9 10:00 types/index.d.ts`n"
  Set-Content -LiteralPath $verbose -Value $verboseText -NoNewline
  $script = @'
#!/bin/bash
printf '%s\n' "$*" >> "$TAR_CALLS_LOG"
flags=""
for arg in "$@"; do
  case "$arg" in
    -*) flags="${flags}${arg}" ;;
  esac
done
case "$flags" in
  *x*) printf 'EXTRACT\n' >> "$TAR_CALLS_LOG"; exit 0 ;;
  *v*) cat "$TAR_VERBOSE_FIXTURE"; exit 0 ;;
  *t*) cat "$TAR_NAMES_FIXTURE"; exit 0 ;;
esac
exit 1
'@
  Set-Content -LiteralPath $tar -Value $script -NoNewline
  & chmod 0755 $tar
  $env:TAR_CALLS_LOG = $calls
  $env:TAR_VERBOSE_FIXTURE = $verbose
  $env:TAR_NAMES_FIXTURE = $names
  $env:PATH = $fakeRoot + ':' + $env:PATH
  $archive = Join-Path $fakeRoot 'archive.tar.gz'
  Set-Content -LiteralPath $archive -Value 'x' -NoNewline
  $rejected = $false
  $msg = ''
  try {
    Assert-TarMembers -ArchivePath $archive -BinName 'vjs'
  } catch {
    $rejected = $true
    $msg = $_.Exception.Message
  }
  $callText = ''
  if (Test-Path -LiteralPath $calls) { $callText = [IO.File]::ReadAllText($calls) }
  Assert-True ($rejected -and $msg -match 'not a regular file') "install.ps1 Assert-TarMembers rejected hardlink ($msg)"
  Assert-True ($callText -notmatch 'EXTRACT') "install.ps1 did not extract the hardlink archive"
} finally {
  Remove-Item -LiteralPath $fakeRoot -Recurse -Force
}

Assert-True ((ConvertTo-ArchSlug 'x64') -eq 'amd64') "install.ps1 arch normalisation x64"
Assert-True ((ConvertTo-ArchSlug 'aarch64') -eq 'arm64') "install.ps1 arch normalisation aarch64"
Assert-True ((ConvertTo-LibcSlug 'gnu') -eq 'glibc') "install.ps1 libc normalisation gnu"
$badThrew = $false
try { ConvertTo-ArchSlug 'bogus' | Out-Null } catch { $badThrew = $true }
Assert-True $badThrew "install.ps1 rejected bogus arch"
Assert-True (Test-LegacyLinuxSlugTag 'v0.0.0-alpha.18') "install.ps1 legacy slug gate alpha.18"
Assert-True (-not (Test-LegacyLinuxSlugTag 'v0.0.0-alpha.19')) "install.ps1 legacy slug gate alpha.19"
Assert-True ((Get-LegacyLinuxTarget 'linux-arm64-musl') -eq 'linux-arm64') "install.ps1 legacy target strips libc"

Invoke-SelfTest | ForEach-Object { Write-Output "ok: install.ps1 $_" }

$savedXdgBin = $env:XDG_BIN_HOME
$savedXdgData = $env:XDG_DATA_HOME
$savedVaelInstall = $env:VAEL_INSTALL_DIR
$savedInstallDir = $InstallDir
try {
  $xdgBin = Join-Path ([IO.Path]::GetTempPath()) ('vael-xdg-bin-' + [guid]::NewGuid().ToString('n'))
  $xdgData = Join-Path ([IO.Path]::GetTempPath()) ('vael-xdg-data-' + [guid]::NewGuid().ToString('n'))
  $env:XDG_BIN_HOME = $xdgBin
  $env:XDG_DATA_HOME = $xdgData
  $env:VAEL_INSTALL_DIR = $null
  $InstallDir = $null
  $dirs = Resolve-InstallDirs
  Assert-True ([string]::Equals($dirs.BinDir, $xdgBin, [StringComparison]::Ordinal)) "install.ps1 XDG_BIN_HOME precedence ($($dirs.BinDir))"
  Assert-True ($dirs.DataDir.EndsWith('vaeljs')) "install.ps1 XDG_DATA_HOME vaeljs suffix ($($dirs.DataDir))"
  Assert-True (-not (Test-Path -LiteralPath $xdgBin)) "install.ps1 --check resolution creates nothing"
  $env:VAEL_INSTALL_DIR = Join-Path ([IO.Path]::GetTempPath()) 'vael-explicit-bin'
  $dirs2 = Resolve-InstallDirs
  Assert-True ($dirs2.BinDir.EndsWith('vael-explicit-bin')) "install.ps1 explicit install dir beats XDG_BIN_HOME"
} finally {
  $env:XDG_BIN_HOME = $savedXdgBin
  $env:XDG_DATA_HOME = $savedXdgData
  $env:VAEL_INSTALL_DIR = $savedVaelInstall
  $InstallDir = $savedInstallDir
}
PS1

# A mise shim can be executable and still refuse to run. Only a binary that
# exits 0 counts as found.
pwsh_runs() {
  local bin="$1"
  [[ -n "${bin}" && -x "${bin}" ]] || return 1
  "${bin}" -NoProfile -Command 'exit 0' >/dev/null 2>&1
}

# PWSH, then PATH, then the mise install tree. Missing pwsh is a failure,
# not a skipped lane that still prints passed.
resolve_pwsh() {
  local noglob=0
  local candidate="" on_path=""
  local -a found=()
  if pwsh_runs "${PWSH:-}"; then
    printf '%s\n' "${PWSH}"
    return 0
  fi
  on_path=$(command -v pwsh 2>/dev/null || true)
  if pwsh_runs "${on_path}"; then
    printf '%s\n' "${on_path}"
    return 0
  fi
  if [[ -o noglob ]]; then
    noglob=1
  fi
  set +f
  found=()
  for candidate in /home/dev/.local/share/mise/installs/powershell/*/pwsh; do
    [[ -x "${candidate}" ]] || continue
    found+=("${candidate}")
  done
  if [[ "${noglob}" -eq 1 ]]; then
    set -f
  else
    set +f
  fi
  if [[ ${#found[@]} -eq 0 ]]; then
    return 1
  fi
  while IFS= read -r candidate; do
    [[ -n "${candidate}" ]] || continue
    if pwsh_runs "${candidate}"; then
      printf '%s\n' "${candidate}"
      return 0
    fi
  done < <(printf '%s\n' "${found[@]}" | sort -V -r)
  return 1
}

pwsh_bin=""
if ! pwsh_bin=$(resolve_pwsh); then
  printf '%s\n' 'pwsh not found after checking PWSH, PATH, and /home/dev/.local/share/mise/installs/powershell/*/pwsh' >&2
  if [[ -n "${PWSH:-}" ]]; then
    printf 'PWSH=%s is not executable\n' "${PWSH}" >&2
  fi
  exit 1
fi
if "${pwsh_bin}" -NoProfile -File "${TMP}/ps-guards.ps1" -InstallPs1 "${INSTALL_PS1}"; then
  ok "install.ps1 guards passed"
else
  fail "install.ps1 guards failed"
fi

if [[ "${FAILED}" -ne 0 ]]; then
  printf 'install guards: failed\n' >&2
  exit 1
fi
printf 'install guards: passed\n'
