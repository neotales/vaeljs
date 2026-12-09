#!/usr/bin/env bash
# Install vjs and/or vjs-lite from GitHub Releases.
#
# Linux and macOS use the universal .tar.gz assets. Windows Git Bash, MSYS2,
# and Cygwin use the .zip assets. Downloads are HTTPS and TLS 1.2 or newer.
# SHA256SUMS.txt is checked before extraction and before any Unblock-File.
# Symlinks, hardlinks, and other non-regular members are rejected before
# extract. tar -tv size is a fixed column: GNU tar after owner/group, bsdtar
# after the link count, owner, and group. The date in that column must be a
# real timestamp. Owner and group are never read as dates. The script never
# edits shell profiles. Bash 3.2 or newer (macOS /bin/bash): no bash 4 syntax.
#
#   curl -fsSL https://vaeljs.com/install.sh | bash
#   curl -fsSL https://vaeljs.com/install.sh | bash -s -- --lite
#   curl -fsSL https://vaeljs.com/install.sh | bash -s -- --all --version v0.0.0-alpha.11
#
# Windows PowerShell (5.1+, or 7+ on Linux and macOS):
#   irm https://vaeljs.com/install.ps1 | iex

set -euo pipefail
set -f
export LC_ALL=C
umask 022

RELEASE_BASE="https://github.com/neotales/vaeljs/releases/download"
LATEST_URLS=(
  "https://raw.githubusercontent.com/neotales/vaeljs/dev/latest.txt"
  "https://vaeljs.com/latest.txt"
)
MAX_TAG_LEN=80
MAX_LATEST_BYTES=128
MAX_SUMS_BYTES=1048576
MAX_ARCHIVE_BYTES=209715200
MAX_ARCHIVE_ENTRIES=2000
# 256 MiB. Sum declared sizes before extract, then sum extracted files before copy.
MAX_EXTRACTED_BYTES=268435456

VERSION=""
BIN="vjs"
INSTALL_DIR=""
NO_MODIFY_PATH=0
SHOW_HELP=0
SAW_BIN=0
SAW_LITE=0
SAW_ALL=0
TARGET=""
ARCHIVE_EXT="tar.gz"
BIN_SUFFIX=""
IS_WINDOWS=0
TMP_DIR=""
SCRIPT_DIR=""
PARTIAL_FILES=()
CLEANED=0

die() {
  printf 'vaeljs: error: %s\n' "$*" >&2
  exit 1
}

log() {
  printf 'vaeljs: %s\n' "$*" >&2
}

usage() {
  cat <<'EOF'
Usage: install.sh [options]

Install vjs, vjs-lite, or both from GitHub Releases into <install-dir>/bin.
Runs on Linux, macOS, and Windows Git Bash / MSYS2 / Cygwin (bash 3.2 or newer).
Linux and macOS install .tar.gz archives. Windows shells install .zip archives.
Downloads use HTTPS and TLS 1.2 or newer. Each archive is verified against
SHA256SUMS.txt before it is extracted. Shell profiles are never modified.

Options:
  -v, --version <tag>       Release tag (v0.0.0-alpha.11 or 0.0.0-alpha.11).
                            Default: latest.txt
  --bin <vjs|vjs-lite|all>  Which binary to install (default: vjs)
  --lite                    Same as --bin vjs-lite
  --all                     Same as --bin all
  -d, --install-dir <dir>   Install prefix (default: ~/.vael)
  --no-modify-path          Do not print a PATH export hint
  -h, --help                Show this help and exit

Environment:
  VAEL_VERSION              Same as --version
  VAEL_BIN                  Same as --bin (vjs, vjs-lite, or all)
  VAEL_INSTALL_DIR          Same as --install-dir
  VAEL_NO_MODIFY_PATH=1     Same as --no-modify-path

Examples:
  curl -fsSL https://vaeljs.com/install.sh | bash
  curl -fsSL https://vaeljs.com/install.sh | bash -s -- --lite
  curl -fsSL https://vaeljs.com/install.sh | bash -s -- --all --version v0.0.0-alpha.11

Windows PowerShell 5.1 or newer, and PowerShell 7+ on Linux or macOS:
  irm https://vaeljs.com/install.ps1 | iex
EOF
}

cleanup() {
  local f
  if [[ "${CLEANED}" -eq 1 ]]; then
    return 0
  fi
  CLEANED=1
  if [[ -n "${TMP_DIR}" ]]; then
    rm -rf -- "${TMP_DIR}"
    TMP_DIR=""
  fi
  if [[ ${#PARTIAL_FILES[@]} -gt 0 ]]; then
    for f in "${PARTIAL_FILES[@]}"; do
      rm -f -- "${f}"
    done
  fi
  PARTIAL_FILES=()
}

on_signal() {
  cleanup
  exit 130
}

version_is_valid() {
  local v="$1"
  local re='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'
  [[ ${#v} -le ${MAX_TAG_LEN} ]] || return 1
  [[ "${v}" =~ ${re} ]] || return 1
  # The prerelease class allows dots, so reject traversal separately.
  case "${v}" in
    *..*) return 1 ;;
  esac
  return 0
}

normalize_version() {
  local v="$1"
  if [[ "${v}" =~ [[:cntrl:]] ]]; then
    return 1
  fi
  case "${v}" in
    v*) ;;
    *) v="v${v}" ;;
  esac
  version_is_valid "${v}" || return 1
  printf '%s' "${v}"
}

assert_https_url() {
  local url="$1"
  local rest host
  case "${url}" in
    https://*) ;;
    *) return 1 ;;
  esac
  rest="${url#https://}"
  host="${rest%%/*}"
  host="${host##*@}"
  host="${host%%:*}"
  case "${host}" in
    raw.githubusercontent.com|github.com|vaeljs.com) return 0 ;;
    *) return 1 ;;
  esac
}

download() {
  local url="$1"
  local dest="$2"
  local max_bytes="$3"
  local max_time="${4:-300}"
  local size cap wget_status head_status had_errexit
  local -a pipe_status=()
  rm -f -- "${dest}"
  assert_https_url "${url}" || return 1
  if command -v curl >/dev/null 2>&1; then
    if ! curl -fsSL --proto '=https' --tlsv1.2 --retry 3 --retry-delay 1 \
      --max-time "${max_time}" --max-redirs 5 --max-filesize "${max_bytes}" \
      -o "${dest}" "${url}"; then
      rm -f -- "${dest}"
      return 1
    fi
  elif command -v wget >/dev/null 2>&1; then
    # curl is absent. wget has no --max-filesize, so cap the body in the
    # pipe: head -c closes after max_bytes+1 and wget stops on SIGPIPE
    # instead of writing an unbounded file. pipefail would treat that
    # SIGPIPE (141) as failure even when the cap worked, so read PIPESTATUS
    # in one assignment. A short body is wget 0 and head 0; anything else,
    # including a body over the cap, is rejected below.
    command -v head >/dev/null 2>&1 || die "head is required to cap wget downloads"
    cap=$((max_bytes + 1))
    had_errexit=0
    case $- in
      *e*) had_errexit=1 ;;
    esac
    set +e
    wget --https-only --secure-protocol=TLSv1_2 --timeout="${max_time}" \
      --max-redirect=5 -qO- "${url}" | head -c "${cap}" > "${dest}"
    pipe_status=("${PIPESTATUS[@]}")
    if [[ "${had_errexit}" -eq 1 ]]; then
      set -e
    fi
    wget_status="${pipe_status[0]:-1}"
    head_status="${pipe_status[1]:-1}"
    if [[ "${wget_status}" -ne 0 || "${head_status}" -ne 0 ]]; then
      rm -f -- "${dest}"
      return 1
    fi
  else
    die "curl or wget is required"
  fi
  if [[ ! -f "${dest}" ]]; then
    return 1
  fi
  size=$(wc -c < "${dest}" | tr -d '[:space:]')
  if [[ ! "${size}" =~ ^[0-9]+$ ]] || [[ "${size}" -eq 0 ]] || [[ "${size}" -gt "${max_bytes}" ]]; then
    rm -f -- "${dest}"
    return 1
  fi
  return 0
}

read_version_file() {
  local file="$1"
  local size line count=0 candidate="" normalized
  size=$(wc -c < "${file}" | tr -d '[:space:]')
  [[ "${size}" =~ ^[0-9]+$ ]] || return 1
  [[ "${size}" -ge 1 && "${size}" -le ${MAX_LATEST_BYTES} ]] || return 1
  if ! cmp -s "${file}" <(tr -d '\000' < "${file}"); then
    return 1
  fi
  while IFS= read -r line || [[ -n "${line}" ]]; do
    line=${line%$'\r'}
    [[ -z "${line}" ]] && continue
    count=$((count + 1))
    [[ "${count}" -eq 1 ]] || return 1
    candidate="${line}"
  done < "${file}"
  [[ "${count}" -eq 1 ]] || return 1
  normalized=$(normalize_version "${candidate}") || return 1
  VERSION="${normalized}"
  return 0
}

resolve_version() {
  local url dest normalized
  if [[ -n "${VERSION}" ]]; then
    normalized=$(normalize_version "${VERSION}") || die "invalid version tag"
    VERSION="${normalized}"
    return 0
  fi
  dest="${TMP_DIR}/latest.txt"
  for url in "${LATEST_URLS[@]}"; do
    if download "${url}" "${dest}" "${MAX_LATEST_BYTES}" 60 && read_version_file "${dest}"; then
      rm -f -- "${dest}"
      return 0
    fi
    log "version pointer unavailable: ${url}"
    rm -f -- "${dest}"
  done
  if [[ -n "${SCRIPT_DIR}" && -f "${SCRIPT_DIR}/latest.txt" ]]; then
    log "remote version pointers unavailable; using ${SCRIPT_DIR}/latest.txt"
    read_version_file "${SCRIPT_DIR}/latest.txt" || die "sibling latest.txt is not a valid release tag"
    return 0
  fi
  die "could not resolve a release version; pass --version"
}

hash_file() {
  local file="$1"
  local out
  if command -v sha256sum >/dev/null 2>&1; then
    out=$(sha256sum -- "${file}") || return 1
  elif command -v shasum >/dev/null 2>&1; then
    out=$(shasum -a 256 -- "${file}") || return 1
  else
    printf '%s\n' 'sha256sum or shasum is required' >&2
    return 1
  fi
  printf '%s' "${out%% *}" | tr 'A-F' 'a-f'
}

lookup_hash() {
  local sums_file="$1"
  local archive_name="$2"
  local line name count=0 expected="" size
  local re='^([0-9a-fA-F]{64})  ([^[:space:]]+)$'
  size=$(wc -c < "${sums_file}" | tr -d '[:space:]')
  if [[ ! "${size}" =~ ^[0-9]+$ ]] || [[ "${size}" -lt 1 ]] || [[ "${size}" -gt ${MAX_SUMS_BYTES} ]]; then
    printf '%s\n' 'SHA256SUMS.txt is an unexpected size' >&2
    return 1
  fi
  if ! cmp -s "${sums_file}" <(tr -d '\000' < "${sums_file}"); then
    printf '%s\n' 'SHA256SUMS.txt contains NUL' >&2
    return 1
  fi
  while IFS= read -r line || [[ -n "${line}" ]]; do
    line=${line%$'\r'}
    [[ -z "${line}" ]] && continue
    if [[ "${line}" =~ ${re} ]]; then
      name="${BASH_REMATCH[2]}"
      if [[ "${name}" == "${archive_name}" ]]; then
        count=$((count + 1))
        expected=$(printf '%s' "${BASH_REMATCH[1]}" | tr 'A-F' 'a-f')
      fi
    fi
  done < "${sums_file}"
  if [[ "${count}" -ne 1 ]]; then
    printf 'expected exactly one checksum for %s, found %s\n' "${archive_name}" "${count}" >&2
    return 1
  fi
  printf '%s\n' "${expected}"
}

verify_sha256() {
  local file="$1"
  local expected="$2"
  local actual
  actual=$(hash_file "${file}") || return 1
  actual=$(printf '%s' "${actual}" | tr 'A-F' 'a-f' | tr -d '[:space:]')
  expected=$(printf '%s' "${expected}" | tr 'A-F' 'a-f' | tr -d '[:space:]')
  if [[ ! "${expected}" =~ ^[0-9a-f]{64}$ || ! "${actual}" =~ ^[0-9a-f]{64}$ ]]; then
    printf '%s\n' 'checksum is not 64 hex characters' >&2
    return 1
  fi
  if [[ "${actual}" != "${expected}" ]]; then
    printf 'SHA-256 mismatch for %s\n' "$(basename -- "${file}")" >&2
    printf '  expected: %s\n' "${expected}" >&2
    printf '  actual:   %s\n' "${actual}" >&2
    return 1
  fi
  return 0
}

# PROCESSOR_ARCHITEW6432 first, so a 32-bit Git Bash on 64-bit Windows does not
# follow uname -m. Empty or unrecognized values fall through to uname -m.
detect_windows_arch() {
  local raw lower uname_m
  raw="${PROCESSOR_ARCHITEW6432:-${PROCESSOR_ARCHITECTURE:-}}"
  if [[ -n "${raw}" ]]; then
    lower=$(printf '%s' "${raw}" | tr '[:upper:]' '[:lower:]')
    case "${lower}" in
      amd64|x86_64)
        printf '%s' 'amd64'
        return 0
        ;;
      arm64|aarch64)
        printf '%s' 'arm64'
        return 0
        ;;
    esac
  fi
  uname_m=$(uname -m | tr '[:upper:]' '[:lower:]')
  case "${uname_m}" in
    x86_64|amd64)
      printf '%s' 'amd64'
      return 0
      ;;
    aarch64|arm64)
      printf '%s' 'arm64'
      return 0
      ;;
  esac
  return 1
}

detect_target() {
  local uname_s uname_m os_slug arch_slug translated
  uname_s=$(uname -s)
  uname_m=$(uname -m)
  ARCHIVE_EXT="tar.gz"
  BIN_SUFFIX=""
  IS_WINDOWS=0
  case "${uname_s}" in
    Linux) os_slug="linux" ;;
    Darwin) os_slug="macos" ;;
    MINGW*|MSYS*|CYGWIN*)
      os_slug="windows"
      ARCHIVE_EXT="zip"
      BIN_SUFFIX=".exe"
      IS_WINDOWS=1
      ;;
    Windows_NT)
      die "Windows shell is not Git Bash, MSYS2, or Cygwin. Run install.sh from Git Bash, or use install.ps1."
      ;;
    *)
      die "unsupported operating system: ${uname_s}. Supported: Linux, macOS, and Windows Git Bash, MSYS2, or Cygwin."
      ;;
  esac
  if [[ "${IS_WINDOWS}" -eq 1 ]]; then
    arch_slug=$(detect_windows_arch) || die "unsupported Windows architecture (${PROCESSOR_ARCHITEW6432:-${PROCESSOR_ARCHITECTURE:-${uname_m}}}). Supported: windows-amd64, windows-arm64."
  else
    case "${uname_m}" in
      x86_64|amd64) arch_slug="amd64" ;;
      aarch64|arm64) arch_slug="arm64" ;;
      *)
        die "unsupported architecture: ${uname_m}. Supported: x86_64, arm64."
        ;;
    esac
    if [[ "${os_slug}" == "macos" && "${arch_slug}" == "amd64" ]]; then
      translated="0"
      if command -v sysctl >/dev/null 2>&1; then
        translated=$(sysctl -n sysctl.proc_translated 2>/dev/null || printf '0')
      fi
      translated=${translated%$'\r'}
      if [[ "${translated}" == "1" ]]; then
        arch_slug="arm64"
      fi
    fi
  fi
  TARGET="${os_slug}-${arch_slug}"
}

on_path() {
  local dir="$1"
  local dir_real rest entry entry_real
  dir_real=$(cd -- "${dir}" && pwd -P) || return 1
  rest="${PATH}"
  while [[ -n "${rest}" ]]; do
    entry="${rest%%:*}"
    if [[ "${rest}" == *:* ]]; then
      rest="${rest#*:}"
    else
      rest=""
    fi
    [[ -z "${entry}" ]] && continue
    if [[ "${entry}" == "${dir}" || "${entry}" == "${dir_real}" ]]; then
      return 0
    fi
    if [[ -d "${entry}" ]]; then
      entry_real=$(cd -- "${entry}" && pwd -P) || continue
      if [[ "${entry_real}" == "${dir_real}" ]]; then
        return 0
      fi
    fi
  done
  return 1
}

# Date-column checks for tar -tv and tar -tvz. A month name is a date only
# with a day and a time or year after it. An ISO date counts only when a
# clock follows it. Callers pass the layout's date column, never owner/group.
tar_verbose_is_month() {
  case "$1" in
    Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) return 0 ;;
    *) return 1 ;;
  esac
}

tar_verbose_is_day() {
  case "$1" in
    [1-9]|[0-2][0-9]|3[01]) return 0 ;;
    *) return 1 ;;
  esac
}

tar_verbose_is_time_or_year() {
  case "$1" in
    [0-2][0-9]:[0-5][0-9]|[12][0-9][0-9][0-9]) return 0 ;;
    *) return 1 ;;
  esac
}

tar_verbose_is_clock() {
  case "$1" in
    [0-2][0-9]:[0-5][0-9]|[0-2][0-9]:[0-5][0-9]:[0-5][0-9]) return 0 ;;
    *) return 1 ;;
  esac
}

tar_verbose_is_iso_date() {
  case "$1" in
    [0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]) return 0 ;;
    *) return 1 ;;
  esac
}

tar_verbose_is_uint() {
  case "$1" in
    ''|*[!0-9]*) return 1 ;;
    *) return 0 ;;
  esac
}

# $1 is the date token at the layout's date column. $2 and $3 are the tokens
# after it (empty when the line ends). ISO needs a clock. Month form needs a
# day and a time or year. Either form is a tar -tv date.
tar_verbose_date_follows() {
  local date="$1"
  local next1="${2:-}"
  local next2="${3:-}"
  if tar_verbose_is_iso_date "${date}" && tar_verbose_is_clock "${next1}"; then
    return 0
  fi
  if tar_verbose_is_month "${date}" && tar_verbose_is_day "${next1}" && tar_verbose_is_time_or_year "${next2}"; then
    return 0
  fi
  return 1
}

# Print the unsigned size from a fixed column. Do not scan for the first date:
# a date-shaped owner or group must not steal the size.
#   GNU tar:  field[1] contains '/'; size is field[2]; date is field[3]
#   bsdtar:   field[1] is an unsigned link count; owner and group are fields
#             2 and 3 and are never dates; size is field[4]; date is field[5]
# A line that matches neither layout fails closed.
member_size_from_verbose() {
  local line="$1"
  local token size="" date="" next1="" next2=""
  local -a tokens=()
  local n=0
  line="${line#"${line%%[![:space:]]*}"}"
  line=${line%$'\r'}
  [[ -n "${line}" ]] || return 1
  case "${line}" in
    *" link to "*|*" -> "*) return 1 ;;
  esac
  for token in ${line}; do
    tokens[${#tokens[@]}]="${token}"
  done
  n=${#tokens[@]}
  [[ "${n}" -ge 2 ]] || return 1
  token="${tokens[1]}"
  if [[ "${token}" == */* ]]; then
    # GNU tar. field[2] is the size. field[3] is the date. Do not read field[1].
    [[ "${n}" -ge 4 ]] || return 1
    size="${tokens[2]}"
    tar_verbose_is_uint "${size}" || return 1
    date="${tokens[3]}"
    if [[ "${n}" -ge 5 ]]; then
      next1="${tokens[4]}"
    fi
    if [[ "${n}" -ge 6 ]]; then
      next2="${tokens[5]}"
    fi
    tar_verbose_date_follows "${date}" "${next1}" "${next2}" || return 1
    printf '%s' "${size}"
    return 0
  fi
  if tar_verbose_is_uint "${token}"; then
    # bsdtar. field[2] and field[3] are owner and group. Never treat them as dates.
    [[ "${n}" -ge 6 ]] || return 1
    size="${tokens[4]}"
    tar_verbose_is_uint "${size}" || return 1
    date="${tokens[5]}"
    if [[ "${n}" -ge 7 ]]; then
      next1="${tokens[6]}"
    fi
    if [[ "${n}" -ge 8 ]]; then
      next2="${tokens[7]}"
    fi
    tar_verbose_date_follows "${date}" "${next1}" "${next2}" || return 1
    printf '%s' "${size}"
    return 0
  fi
  return 1
}

# Pre-extract gate for one tar -tv line. Prints the normalized size, or
# rejects a hardlink, a non-regular member, an unreadable size, or a member
# over the 256 MiB cap. GNU tar marks a hardlink with mode "h"; bsdtar keeps
# mode "-" and appends " link to ".
accept_tar_verbose_member() {
  local line="$1"
  local trimmed mode_type size
  trimmed="${line#"${line%%[![:space:]]*}"}"
  trimmed=${trimmed%$'\r'}
  if [[ -z "${trimmed}" ]]; then
    printf '%s\n' 'refusing archive: cannot list member types' >&2
    return 1
  fi
  case "${trimmed}" in
    *" link to "*|*" -> "*)
      printf '%s\n' 'refusing archive member that is not a regular file or directory' >&2
      return 1
      ;;
  esac
  mode_type="${trimmed:0:1}"
  case "${mode_type}" in
    -|d) ;;
    l)
      printf '%s\n' 'refusing archive that contains a symlink' >&2
      return 1
      ;;
    *)
      printf '%s\n' 'refusing archive member that is not a regular file or directory' >&2
      return 1
      ;;
  esac
  size=$(member_size_from_verbose "${trimmed}") || {
    printf '%s\n' 'refusing archive: cannot read member size' >&2
    return 1
  }
  size=$(normalize_decimal "${size}")
  if [[ ! "${size}" =~ ^[0-9]+$ ]] || [[ ${#size} -gt 12 ]] || [[ "${size}" -gt ${MAX_EXTRACTED_BYTES} ]]; then
    printf '%s\n' 'archive member exceeds the size limit' >&2
    return 1
  fi
  printf '%s' "${size}"
}

# Strip leading zeros so bash arithmetic does not treat the value as octal.
normalize_decimal() {
  local n="$1"
  while [[ "${n}" == 0* && ${#n} -gt 1 ]]; do
    n="${n#0}"
  done
  printf '%s' "${n}"
}

assert_archive_members() {
  local archive="$1"
  local bin="$2"
  local list="$3"
  local entry normalized safe verbose_line size
  local bin_count=0 license_count=0 types_count=0 entry_count=0
  local verbose_count=0 total_bytes=0
  local verbose="${list}.verbose"
  tar -tzf "${archive}" > "${list}" || return 1
  if ! tar -tvzf "${archive}" > "${verbose}"; then
    printf '%s\n' 'refusing archive: cannot list member types' >&2
    return 1
  fi
  while IFS= read -r verbose_line || [[ -n "${verbose_line}" ]]; do
    [[ -z "${verbose_line}" ]] && continue
    verbose_count=$((verbose_count + 1))
    if [[ "${verbose_count}" -gt ${MAX_ARCHIVE_ENTRIES} ]]; then
      printf '%s\n' 'refusing archive: too many entries or an overlong name' >&2
      return 1
    fi
    size=$(accept_tar_verbose_member "${verbose_line}") || return 1
    total_bytes=$((total_bytes + size))
    if [[ "${total_bytes}" -gt ${MAX_EXTRACTED_BYTES} ]]; then
      printf '%s\n' 'archive expands beyond the size limit' >&2
      return 1
    fi
  done < "${verbose}"
  while IFS= read -r entry || [[ -n "${entry}" ]]; do
    entry=${entry%$'\r'}
    [[ -z "${entry}" ]] && continue
    entry_count=$((entry_count + 1))
    if [[ "${entry_count}" -gt ${MAX_ARCHIVE_ENTRIES} || ${#entry} -gt 256 ]]; then
      printf '%s\n' 'refusing archive: too many entries or an overlong name' >&2
      return 1
    fi
    case "${entry}" in
      /*|\\*|*\\*|..|../*|*/..|*/../*|.*|*..*)
        printf '%s\n' 'refusing archive entry' >&2
        return 1
        ;;
    esac
    normalized=${entry%/}
    case "${normalized}" in
      "${bin}")
        bin_count=$((bin_count + 1))
        ;;
      LICENSE.md)
        license_count=$((license_count + 1))
        ;;
      types|types/*)
        types_count=$((types_count + 1))
        ;;
      *)
        safe=$(printf '%s' "${normalized}" | tr -cd 'A-Za-z0-9._/+-')
        printf 'unexpected archive entry: %s\n' "${safe}" >&2
        return 1
        ;;
    esac
  done < "${list}"
  if [[ "${verbose_count}" -ne "${entry_count}" ]]; then
    printf '%s\n' 'refusing archive: member listing mismatch' >&2
    return 1
  fi
  if [[ "${bin_count}" -ne 1 || "${license_count}" -ne 1 || "${types_count}" -lt 1 ]]; then
    printf '%s\n' 'archive is missing vjs/vjs-lite, LICENSE.md, or types/' >&2
    return 1
  fi
  return 0
}

# Return 0 when a zip member name must be rejected before extract.
# Backslash is a separator. A leading backslash, a drive/ADS colon, or a
# ".." component is an escape. A normal "types\\index.d.ts" is not.
zip_name_is_unsafe() {
  local name="$1"
  local normalized part rest
  [[ -n "${name}" ]] || return 0
  if [[ ${#name} -gt 256 ]]; then
    return 0
  fi
  case "${name}" in
    *[[:cntrl:]]*) return 0 ;;
  esac
  case "${name}" in
    /*|\\*) return 0 ;;
  esac
  case "${name}" in
    *:*) return 0 ;;
  esac
  normalized=$(printf '%s' "${name}" | tr '\\' '/')
  rest="${normalized%/}"
  [[ -n "${rest}" ]] || return 0
  while [[ -n "${rest}" ]]; do
    case "${rest}" in
      */*)
        part="${rest%%/*}"
        rest="${rest#*/}"
        ;;
      *)
        part="${rest}"
        rest=""
        ;;
    esac
    case "${part}" in
      ""|.|..) return 0 ;;
    esac
  done
  return 1
}

zip_name_kind() {
  local bin="$1"
  local name="$2"
  local normalized
  normalized=$(printf '%s' "${name}" | tr '\\' '/')
  normalized=${normalized%/}
  case "${normalized}" in
    "${bin}.exe")
      printf '%s' 'bin'
      ;;
    LICENSE.md)
      printf '%s' 'license'
      ;;
    types|types/*)
      printf '%s' 'types'
      ;;
    *)
      return 1
      ;;
  esac
}

# unzip -Z1 names, unzip -l sizes, unzip -Z types. Same order, or refuse.
assert_zip_members_unzip() {
  local archive="$1"
  local bin="$2"
  local list="$3"
  local names_file="${list}.names"
  local types_file="${list}.types"
  local sizes_file="${list}.sizes"
  local zipinfo="${list}.zipinfo"
  local ziplist="${list}.ziplist"
  local line mode size name kind safe
  local -a names=() types=() size_vals=() size_names=()
  local count=0 i=0 bin_count=0 license_count=0 types_count=0 total_bytes=0
  local size_re='^[[:space:]]*([0-9]+)[[:space:]]+[^[:space:]]+[[:space:]]+[0-9][0-9]:[0-9][0-9][[:space:]]+(.*)$'

  if ! unzip -Z1 "${archive}" > "${names_file}"; then
    printf '%s\n' 'refusing archive: cannot list zip members' >&2
    return 1
  fi
  if ! unzip -Z "${archive}" > "${zipinfo}"; then
    printf '%s\n' 'refusing archive: cannot list zip member types' >&2
    return 1
  fi
  if ! unzip -l "${archive}" > "${ziplist}"; then
    printf '%s\n' 'refusing archive: cannot list zip member sizes' >&2
    return 1
  fi

  while IFS= read -r line || [[ -n "${line}" ]]; do
    line=${line%$'\r'}
    [[ -z "${line}" ]] && continue
    names+=("${line}")
  done < "${names_file}"

  : > "${types_file}"
  while IFS= read -r line || [[ -n "${line}" ]]; do
    line=${line%$'\r'}
    [[ -z "${line}" ]] && continue
    mode="${line:0:1}"
    case "${mode}" in
      -|d|l|'?'|b|c|p|s) ;;
      *) continue ;;
    esac
    if [[ ! "${line}" =~ [[:space:]][0-9][0-9]:[0-9][0-9][[:space:]] ]]; then
      continue
    fi
    printf '%s\n' "${mode}" >> "${types_file}"
  done < "${zipinfo}"
  while IFS= read -r line || [[ -n "${line}" ]]; do
    line=${line%$'\r'}
    [[ -z "${line}" ]] && continue
    types+=("${line}")
  done < "${types_file}"

  while IFS= read -r line || [[ -n "${line}" ]]; do
    line=${line%$'\r'}
    if [[ "${line}" =~ ${size_re} ]]; then
      size_vals+=("${BASH_REMATCH[1]}")
      size_names+=("${BASH_REMATCH[2]}")
    fi
  done < "${ziplist}"

  count=${#names[@]}
  if [[ "${count}" -lt 1 || "${count}" -gt ${MAX_ARCHIVE_ENTRIES} ]]; then
    printf '%s\n' 'refusing archive: too many entries or an overlong name' >&2
    return 1
  fi
  if [[ "${count}" -ne ${#types[@]} || "${count}" -ne ${#size_vals[@]} || "${count}" -ne ${#size_names[@]} ]]; then
    printf '%s\n' 'refusing archive: member listing mismatch' >&2
    return 1
  fi

  i=0
  while [[ "${i}" -lt "${count}" ]]; do
    name="${names[$i]}"
    mode="${types[$i]}"
    size="${size_vals[$i]}"
    if [[ "${name}" != "${size_names[$i]}" ]]; then
      printf '%s\n' 'refusing archive: member listing mismatch' >&2
      return 1
    fi
    case "${mode}" in
      -|d|'?') ;;
      l)
        printf '%s\n' 'refusing archive that contains a symlink' >&2
        return 1
        ;;
      *)
        printf '%s\n' 'refusing archive member that is not a regular file or directory' >&2
        return 1
        ;;
    esac
    if zip_name_is_unsafe "${name}"; then
      printf '%s\n' 'refusing archive entry' >&2
      return 1
    fi
    size=$(normalize_decimal "${size}")
    if [[ ! "${size}" =~ ^[0-9]+$ ]] || [[ ${#size} -gt 12 ]] || [[ "${size}" -gt ${MAX_EXTRACTED_BYTES} ]]; then
      printf '%s\n' 'archive member exceeds the size limit' >&2
      return 1
    fi
    total_bytes=$((total_bytes + size))
    if [[ "${total_bytes}" -gt ${MAX_EXTRACTED_BYTES} ]]; then
      printf '%s\n' 'archive expands beyond the size limit' >&2
      return 1
    fi
    if ! kind=$(zip_name_kind "${bin}" "${name}"); then
      safe=$(printf '%s' "${name}" | tr '\\' '/' | tr -cd 'A-Za-z0-9._/+-')
      printf 'unexpected archive entry: %s\n' "${safe}" >&2
      return 1
    fi
    case "${kind}" in
      bin) bin_count=$((bin_count + 1)) ;;
      license) license_count=$((license_count + 1)) ;;
      types) types_count=$((types_count + 1)) ;;
      *)
        printf '%s\n' 'refusing archive entry' >&2
        return 1
        ;;
    esac
    i=$((i + 1))
  done
  if [[ "${bin_count}" -ne 1 || "${license_count}" -ne 1 || "${types_count}" -lt 1 ]]; then
    printf '%s\n' 'archive is missing the binary, LICENSE.md, or types/' >&2
    return 1
  fi
  cp -- "${names_file}" "${list}"
  return 0
}

# bsdtar (Windows tar.exe, Git Bash) can list a zip. GNU tar cannot.
assert_zip_members_tar() {
  local archive="$1"
  local bin="$2"
  local list="$3"
  local verbose="${list}.verbose"
  local entry safe verbose_line size kind
  local bin_count=0 license_count=0 types_count=0 entry_count=0
  local verbose_count=0 total_bytes=0
  if ! tar -tf "${archive}" > "${list}" 2>/dev/null; then
    printf '%s\n' 'refusing archive: cannot list zip members (need unzip, or tar with zip support)' >&2
    return 1
  fi
  if ! tar -tvf "${archive}" > "${verbose}" 2>/dev/null; then
    printf '%s\n' 'refusing archive: cannot list zip member types' >&2
    return 1
  fi
  while IFS= read -r verbose_line || [[ -n "${verbose_line}" ]]; do
    [[ -z "${verbose_line}" ]] && continue
    verbose_count=$((verbose_count + 1))
    if [[ "${verbose_count}" -gt ${MAX_ARCHIVE_ENTRIES} ]]; then
      printf '%s\n' 'refusing archive: too many entries or an overlong name' >&2
      return 1
    fi
    size=$(accept_tar_verbose_member "${verbose_line}") || return 1
    total_bytes=$((total_bytes + size))
    if [[ "${total_bytes}" -gt ${MAX_EXTRACTED_BYTES} ]]; then
      printf '%s\n' 'archive expands beyond the size limit' >&2
      return 1
    fi
  done < "${verbose}"
  while IFS= read -r entry || [[ -n "${entry}" ]]; do
    entry=${entry%$'\r'}
    [[ -z "${entry}" ]] && continue
    entry_count=$((entry_count + 1))
    if [[ "${entry_count}" -gt ${MAX_ARCHIVE_ENTRIES} || ${#entry} -gt 256 ]]; then
      printf '%s\n' 'refusing archive: too many entries or an overlong name' >&2
      return 1
    fi
    if zip_name_is_unsafe "${entry}"; then
      printf '%s\n' 'refusing archive entry' >&2
      return 1
    fi
    if ! kind=$(zip_name_kind "${bin}" "${entry}"); then
      safe=$(printf '%s' "${entry}" | tr '\\' '/' | tr -cd 'A-Za-z0-9._/+-')
      printf 'unexpected archive entry: %s\n' "${safe}" >&2
      return 1
    fi
    case "${kind}" in
      bin) bin_count=$((bin_count + 1)) ;;
      license) license_count=$((license_count + 1)) ;;
      types) types_count=$((types_count + 1)) ;;
    esac
  done < "${list}"
  if [[ "${verbose_count}" -ne "${entry_count}" ]]; then
    printf '%s\n' 'refusing archive: member listing mismatch' >&2
    return 1
  fi
  if [[ "${bin_count}" -ne 1 || "${license_count}" -ne 1 || "${types_count}" -lt 1 ]]; then
    printf '%s\n' 'archive is missing the binary, LICENSE.md, or types/' >&2
    return 1
  fi
  return 0
}

assert_zip_members() {
  local archive="$1"
  local bin="$2"
  local list="$3"
  if command -v unzip >/dev/null 2>&1; then
    assert_zip_members_unzip "${archive}" "${bin}" "${list}" || return 1
    return 0
  fi
  assert_zip_members_tar "${archive}" "${bin}" "${list}" || return 1
  return 0
}

assert_extracted_bytes() {
  local dest="$1"
  local total=0 size file scan
  [[ -n "${TMP_DIR}" && -d "${dest}" ]] || return 1
  scan="${TMP_DIR}/extracted-bytes"
  find "${dest}" -type f -print0 > "${scan}" || return 1
  while IFS= read -r -d '' file; do
    size=$(wc -c < "${file}" | tr -d '[:space:]')
    if [[ ! "${size}" =~ ^[0-9]+$ ]] || [[ ${#size} -gt 12 ]]; then
      printf '%s\n' 'archive expands beyond the size limit' >&2
      return 1
    fi
    size=$(normalize_decimal "${size}")
    total=$((total + size))
    if [[ "${total}" -gt ${MAX_EXTRACTED_BYTES} ]]; then
      printf '%s\n' 'archive expands beyond the size limit' >&2
      return 1
    fi
  done < "${scan}"
  rm -f -- "${scan}"
  return 0
}

extract_archive() {
  local archive="$1"
  local dest="$2"
  mkdir -p -- "${dest}"
  # Do not pass -P/--absolute-names. GNU tar strips leading slashes by default;
  # --no-absolute-names is not a real option. Member names are rejected first.
  if tar --version 2>/dev/null | grep -q 'GNU tar'; then
    tar --no-same-owner --no-same-permissions -xzf "${archive}" -C "${dest}"
  else
    tar -xzf "${archive}" -C "${dest}"
  fi
}

extract_zip() {
  local archive="$1"
  local dest="$2"
  mkdir -p -- "${dest}"
  if command -v unzip >/dev/null 2>&1; then
    unzip -q -o -d "${dest}" "${archive}" || return 1
    return 0
  fi
  # Windows 10+ tar.exe and Git Bash bsdtar read zip. GNU tar does not.
  tar -xf "${archive}" -C "${dest}" || return 1
  return 0
}

reject_symlinks() {
  local dest="$1"
  local link
  link=$(find "${dest}" -type l -print)
  if [[ -n "${link}" ]]; then
    printf '%s\n' 'refusing archive that contains a symlink' >&2
    return 1
  fi
  return 0
}

assert_extract_contained() {
  local dest="$1"
  local dest_real file file_dir file_real scan
  [[ -n "${TMP_DIR}" && -d "${dest}" ]] || return 1
  dest_real=$(cd -- "${dest}" && pwd -P) || return 1
  scan="${TMP_DIR}/extract-paths"
  find "${dest}" -print0 > "${scan}" || return 1
  while IFS= read -r -d '' file; do
    [[ "${file}" == "${dest}" ]] && continue
    if [[ -L "${file}" ]]; then
      printf '%s\n' 'refusing archive that contains a symlink' >&2
      return 1
    fi
    file_dir=$(cd -- "$(dirname -- "${file}")" && pwd -P) || return 1
    file_real="${file_dir}/$(basename -- "${file}")"
    case "${file_real}" in
      "${dest_real}/"*) ;;
      *)
        printf '%s\n' 'extracted path escapes the destination' >&2
        return 1
        ;;
    esac
  done < "${scan}"
  rm -f -- "${scan}"
  return 0
}

assert_inside() {
  local root="$1"
  local path="$2"
  local root_real path_dir path_real
  root_real=$(cd -- "${root}" && pwd -P) || return 1
  path_dir=$(cd -- "$(dirname -- "${path}")" && pwd -P) || return 1
  path_real="${path_dir}/$(basename -- "${path}")"
  case "${path_real}" in
    "${root_real}/"*) return 0 ;;
    *) return 1 ;;
  esac
}

atomic_install() {
  local src="$1"
  local dest="$2"
  local mode="$3"
  local tmp="${dest}.new.$$"
  PARTIAL_FILES+=("${tmp}")
  if [[ -L "${dest}" ]]; then
    rm -f -- "${dest}"
  elif [[ -e "${dest}" && ! -f "${dest}" ]]; then
    printf 'refusing to replace non-file: %s\n' "${dest}" >&2
    return 1
  fi
  if command -v install >/dev/null 2>&1; then
    command install -m "${mode}" "${src}" "${tmp}" || return 1
  else
    cp -- "${src}" "${tmp}" || return 1
    chmod "${mode}" "${tmp}" || return 1
  fi
  mv -f -- "${tmp}" "${dest}" || return 1
  return 0
}

clear_quarantine() {
  local file="$1"
  if [[ "$(uname -s)" == "Darwin" ]] && command -v xattr >/dev/null 2>&1; then
    xattr -d com.apple.quarantine "${file}" 2>/dev/null || true
  fi
}

# Best-effort. Called only after SHA-256 has matched. A missing powershell
# host, or Unblock-File failing, must not fail the install.
unblock_windows_file() {
  local file="$1"
  local win_path ps
  [[ "${IS_WINDOWS}" -eq 1 ]] || return 0
  [[ -f "${file}" && ! -L "${file}" ]] || return 0
  win_path="${file}"
  if command -v cygpath >/dev/null 2>&1; then
    win_path=$(cygpath -w -- "${file}" 2>/dev/null) || return 0
  fi
  if command -v powershell.exe >/dev/null 2>&1; then
    ps=$(command -v powershell.exe)
  elif command -v pwsh.exe >/dev/null 2>&1; then
    ps=$(command -v pwsh.exe)
  elif command -v pwsh >/dev/null 2>&1; then
    ps=$(command -v pwsh)
  else
    return 0
  fi
  VAEL_UNBLOCK_PATH="${win_path}" "${ps}" -NoProfile -NonInteractive -Command \
    'Unblock-File -LiteralPath $env:VAEL_UNBLOCK_PATH' >/dev/null 2>&1 || true
  return 0
}

install_types() {
  local src="$1"
  local dest="$2"
  [[ -d "${src}" && ! -L "${src}" ]] || return 1
  if [[ -L "${dest}" ]]; then
    rm -f -- "${dest}"
  elif [[ -d "${dest}" ]]; then
    rm -rf -- "${dest}"
  elif [[ -e "${dest}" ]]; then
    printf '%s\n' 'refusing to replace a non-directory types path' >&2
    return 1
  fi
  mkdir -p -- "${dest}"
  COPYFILE_DISABLE=1 cp -R -- "${src}/." "${dest}/"
  find "${dest}" -type d -exec chmod 0755 {} +
  find "${dest}" -type f -exec chmod 0644 {} +
}

install_one() {
  local bin="$1"
  local archive_name="${bin}-${VERSION}-${TARGET}.${ARCHIVE_EXT}"
  local archive_path="${TMP_DIR}/${archive_name}"
  local extract_dir="${TMP_DIR}/extract-${bin}"
  local list="${TMP_DIR}/list-${bin}.txt"
  local expected src exe dest_types bin_file
  local url="${RELEASE_BASE}/${VERSION}/${archive_name}"

  bin_file="${bin}${BIN_SUFFIX}"
  log "downloading ${archive_name}"
  download "${url}" "${archive_path}" "${MAX_ARCHIVE_BYTES}" 300 || die "failed to download ${archive_name}"
  expected=$(lookup_hash "${TMP_DIR}/SHA256SUMS.txt" "${archive_name}") || die "checksum entry rejected for ${archive_name}"
  verify_sha256 "${archive_path}" "${expected}" || die "refusing to extract ${archive_name}"
  if [[ "${IS_WINDOWS}" -eq 1 ]]; then
    unblock_windows_file "${archive_path}"
    assert_zip_members "${archive_path}" "${bin}" "${list}" || die "refusing to extract ${archive_name}"
    extract_zip "${archive_path}" "${extract_dir}" || die "failed to extract ${archive_name}"
  else
    clear_quarantine "${archive_path}"
    assert_archive_members "${archive_path}" "${bin}" "${list}" || die "refusing to extract ${archive_name}"
    extract_archive "${archive_path}" "${extract_dir}" || die "failed to extract ${archive_name}"
  fi
  reject_symlinks "${extract_dir}" || die "refusing to install ${archive_name}"
  assert_extracted_bytes "${extract_dir}" || die "refusing to install ${archive_name}"
  assert_extract_contained "${extract_dir}" || die "refusing to install ${archive_name}"

  src="${extract_dir}/${bin_file}"
  [[ -f "${src}" && ! -L "${src}" && -s "${src}" ]] || die "archive binary is not a regular file: ${bin_file}"
  assert_inside "${extract_dir}" "${src}" || die "binary path escapes the extract directory"
  [[ -f "${extract_dir}/LICENSE.md" && ! -L "${extract_dir}/LICENSE.md" ]] || die "LICENSE.md is missing"
  [[ -d "${extract_dir}/types" && ! -L "${extract_dir}/types" ]] || die "types/ is missing"

  mkdir -p -- "${INSTALL_DIR}/bin" "${INSTALL_DIR}/types"
  exe="${INSTALL_DIR}/bin/${bin_file}"
  atomic_install "${src}" "${exe}" 0755 || die "failed to install ${exe}"
  if [[ "${IS_WINDOWS}" -eq 1 ]]; then
    unblock_windows_file "${exe}"
    [[ -f "${exe}" && ! -L "${exe}" && -s "${exe}" ]] || die "installed binary is not a regular file: ${exe}"
  else
    clear_quarantine "${exe}"
    [[ -f "${exe}" && ! -L "${exe}" && -x "${exe}" ]] || die "installed binary is not executable: ${exe}"
  fi

  dest_types="${INSTALL_DIR}/types/${bin}"
  install_types "${extract_dir}/types" "${dest_types}" || die "failed to install types for ${bin}"
  atomic_install "${extract_dir}/LICENSE.md" "${INSTALL_DIR}/LICENSE.md" 0644 || die "failed to install LICENSE.md"
}

smoke_check() {
  local bin="$1"
  local exe="${INSTALL_DIR}/bin/${bin}${BIN_SUFFIX}"
  local out bare
  if [[ "${IS_WINDOWS}" -eq 1 ]]; then
    [[ -f "${exe}" && ! -L "${exe}" && -s "${exe}" ]] || die "installed binary is missing: ${exe}"
  else
    [[ -f "${exe}" && ! -L "${exe}" && -x "${exe}" ]] || die "installed binary is missing: ${exe}"
  fi
  out=$("${exe}" --version) || die "${bin} --version failed"
  out=${out%$'\r'}
  bare=${VERSION#v}
  if [[ "${out}" != "${bin} ${bare}" ]]; then
    die "${bin} --version returned unexpected output"
  fi
  printf '%s\n' "${out}"
}

print_path_hint() {
  local bin_dir="${INSTALL_DIR}/bin"
  local win_dir=""
  if on_path "${bin_dir}"; then
    return 0
  fi
  if [[ "${NO_MODIFY_PATH}" -eq 1 ]]; then
    log "${bin_dir} is not on PATH (--no-modify-path; shell profiles were not modified)"
    return 0
  fi
  if [[ "${IS_WINDOWS}" -eq 1 ]]; then
    printf '\n%s is not on PATH. Shell profiles were not modified.\n\n' "${bin_dir}"
    printf 'Git Bash, MSYS2, or Cygwin:\n\n'
    printf '  export PATH=%q:"$PATH"\n\n' "${bin_dir}"
    if command -v cygpath >/dev/null 2>&1; then
      win_dir=$(cygpath -w -- "${bin_dir}" 2>/dev/null || printf '')
    fi
    if [[ -n "${win_dir}" ]]; then
      printf 'Windows user Path was not modified. For cmd.exe or PowerShell, add:\n\n'
      printf '  %s\n\n' "${win_dir}"
    else
      printf 'Windows user Path was not modified. For cmd.exe or PowerShell, add the install bin directory to the user Path.\n\n'
    fi
    return 0
  fi
  printf '\n%s is not on PATH. Shell profiles were not modified. Add it with:\n\n' "${bin_dir}"
  printf '  export PATH=%q:"$PATH"\n\n' "${bin_dir}"
}

parse_args() {
  while [[ $# -gt 0 ]]; do
    case "$1" in
      -h|--help)
        SHOW_HELP=1
        return 0
        ;;
      -v|--version)
        [[ $# -ge 2 ]] || die "--version requires a value"
        VERSION="$2"
        shift 2
        ;;
      --bin)
        [[ $# -ge 2 ]] || die "--bin requires a value"
        BIN="$2"
        SAW_BIN=1
        shift 2
        ;;
      --lite)
        SAW_LITE=1
        shift
        ;;
      --all)
        SAW_ALL=1
        shift
        ;;
      -d|--install-dir)
        [[ $# -ge 2 ]] || die "--install-dir requires a value"
        INSTALL_DIR="$2"
        shift 2
        ;;
      --no-modify-path)
        NO_MODIFY_PATH=1
        shift
        ;;
      --)
        shift
        if [[ $# -gt 0 ]]; then
          die "unexpected argument"
        fi
        break
        ;;
      -*)
        die "unknown option (pass --help for usage)"
        ;;
      *)
        die "unexpected argument"
        ;;
    esac
  done
}

apply_defaults() {
  local flag_count
  if [[ -z "${VERSION}" && -n "${VAEL_VERSION:-}" ]]; then
    VERSION="${VAEL_VERSION}"
  fi
  if [[ "${SAW_BIN}" -eq 0 && -n "${VAEL_BIN:-}" ]]; then
    BIN="${VAEL_BIN}"
  fi
  if [[ -z "${INSTALL_DIR}" && -n "${VAEL_INSTALL_DIR:-}" ]]; then
    INSTALL_DIR="${VAEL_INSTALL_DIR}"
  fi
  if [[ "${VAEL_NO_MODIFY_PATH:-}" == "1" ]]; then
    NO_MODIFY_PATH=1
  fi
  flag_count=$((SAW_BIN + SAW_LITE + SAW_ALL))
  if [[ "${flag_count}" -gt 1 ]]; then
    die "pass only one of --bin, --lite, or --all"
  fi
  if [[ "${SAW_LITE}" -eq 1 ]]; then
    BIN="vjs-lite"
  elif [[ "${SAW_ALL}" -eq 1 ]]; then
    BIN="all"
  fi
  case "${BIN}" in
    vjs|vjs-lite|all) ;;
    *) die "--bin must be vjs, vjs-lite, or all" ;;
  esac
  if [[ -n "${INSTALL_DIR}" && "${INSTALL_DIR}" =~ [[:cntrl:]] ]]; then
    die "install dir contains control characters"
  fi
}

resolve_install_dir() {
  local resolved
  if [[ -z "${INSTALL_DIR}" ]]; then
    [[ -n "${HOME:-}" ]] || die "HOME is not set; pass --install-dir"
    INSTALL_DIR="${HOME}/.vael"
  fi
  mkdir -p -- "${INSTALL_DIR}"
  resolved=$(cd -- "${INSTALL_DIR}" && pwd -P) || die "cannot resolve install dir"
  INSTALL_DIR="${resolved}"
  if [[ "${INSTALL_DIR}" == "/" ]]; then
    die "refusing to install into /"
  fi
  case "${INSTALL_DIR}" in
    "${TMP_DIR}"|"${TMP_DIR}"/*)
      die "install dir must not be inside the temporary directory"
      ;;
  esac
}

require_tools() {
  command -v tar >/dev/null 2>&1 || die "tar is required"
  command -v find >/dev/null 2>&1 || die "find is required"
  command -v mktemp >/dev/null 2>&1 || die "mktemp is required"
  if ! command -v sha256sum >/dev/null 2>&1 && ! command -v shasum >/dev/null 2>&1; then
    die "sha256sum or shasum is required"
  fi
  if ! command -v curl >/dev/null 2>&1 && ! command -v wget >/dev/null 2>&1; then
    die "curl or wget is required"
  fi
}

main() {
  local bin sums_url
  parse_args "$@"
  if [[ "${SHOW_HELP}" -eq 1 ]]; then
    usage
    exit 0
  fi
  apply_defaults
  require_tools
  if [[ -n "${BASH_SOURCE[0]:-}" && -f "${BASH_SOURCE[0]}" ]]; then
    SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
  fi
  TMP_DIR=$(mktemp -d "${TMPDIR:-/tmp}/vaeljs-install.XXXXXX") || die "mktemp failed"
  chmod 0700 "${TMP_DIR}"
  trap cleanup EXIT
  trap on_signal INT TERM
  detect_target
  resolve_install_dir
  resolve_version
  log "installing ${BIN} ${VERSION} (${TARGET}) into ${INSTALL_DIR}"
  sums_url="${RELEASE_BASE}/${VERSION}/SHA256SUMS.txt"
  log "downloading SHA256SUMS.txt"
  download "${sums_url}" "${TMP_DIR}/SHA256SUMS.txt" "${MAX_SUMS_BYTES}" 60 || die "failed to download SHA256SUMS.txt"
  if [[ "${BIN}" == "all" ]]; then
    install_one "vjs"
    install_one "vjs-lite"
    smoke_check "vjs"
    smoke_check "vjs-lite"
  else
    install_one "${BIN}"
    smoke_check "${BIN}"
  fi
  printf 'license: %s\n' "${INSTALL_DIR}/LICENSE.md"
  print_path_hint
}

if [[ -z "${BASH_SOURCE[0]:-}" || "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi
