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
#   curl -fsSL https://vaeljs.com/install.sh | bash -s -- --all --version v0.0.0-alpha.19
#
# Windows PowerShell (5.1+, or 7+ on Linux and macOS):
#   irm https://vaeljs.com/install.ps1 | iex

set -euo pipefail
set -f
export LC_ALL=C
umask 022

RELEASE_BASE="https://github.com/vaelworks/vaeljs/releases/download"
LATEST_URLS=(
  "https://raw.githubusercontent.com/vaelworks/vaeljs/dev/latest.txt"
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
NOTICES_INSTALLED=0
LIBC=""
BIN_DIR=""
DATA_DIR=""
ARCH_SLUG=""
OS_SLUG=""
NO_MODIFY_PATH=0
SHOW_HELP=0
SHOW_CHECK=0
SHOW_SELF_TEST=0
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

Install vjs, vjs-lite, or both from GitHub Releases into the shared user bin
directory (never ~/.vael/bin). Runs on Linux, macOS, and Windows Git Bash /
MSYS2 / Cygwin (bash 3.2 or newer).
Linux and macOS install .tar.gz archives. Windows shells install .zip archives.
Downloads use HTTPS and TLS 1.2 or newer. Each archive is verified against
SHA256SUMS.txt before it is extracted. Shell profiles are never modified.

Binary directory precedence (first match wins):
  1. --install-dir / VAEL_INSTALL_DIR: binary goes directly into this directory
  2. XDG_BIN_HOME (honoured on Linux, macOS, and Windows)
  3. Platform default: ~/.local/bin (Linux/macOS),
     %LOCALAPPDATA%\Programs\bin (Windows)
Supporting files (types/, LICENSE.md, and THIRD_PARTY_NOTICES.md when the
archive includes it) go under
${XDG_DATA_HOME:-<platform data default>}/vaeljs, never into the bin dir.
Older release tags omit THIRD_PARTY_NOTICES.md; that absence is not an error.

Options:
  -v, --version <tag>       Release tag (v0.0.0-alpha.19 or 0.0.0-alpha.19).
                            Default: latest.txt
  --bin <vjs|vjs-lite|all>  Which binary to install (default: vjs)
  --lite                    Same as --bin vjs-lite
  --all                     Same as --bin all
  -d, --install-dir <dir>   Directory that receives the binary (beats XDG_BIN_HOME)
  --libc <glibc|musl>       Linux libc flavour (default: auto-detected)
  --check                   Print archive, bin dir, data dir, version; exit 0.
                            No download, no install. Unpinned version prints <latest>.
  --self-test               Offline SHA-256 + archive-traversal checks; exit 0.
                            No network.
  --no-modify-path          Do not print a PATH export hint
  -h, --help                Show this help and exit

Environment:
  VAEL_VERSION              Same as --version
  VAEL_BIN                  Same as --bin (vjs, vjs-lite, or all)
  VAEL_INSTALL_DIR          Same as --install-dir
  VAEL_LIBC                 Same as --libc (glibc or musl)
  ARCH > VAEL_ARCH          CPU override (x86_64/amd64/x64 -> amd64,
                            aarch64/arm64 -> arm64), else host detection
  XDG_BIN_HOME              Shared user bin directory (see precedence above)
  XDG_DATA_HOME             Base for supporting files (<XDG_DATA_HOME>/vaeljs)
  VAEL_NO_MODIFY_PATH=1     Same as --no-modify-path
  VAEL_ALLOW_ROOT=1         Allow running as root (EUID = 0). Root runs are
                            refused by default before any directory is
                            touched; VAEL_ALLOW_ROOT_INSTALL=1 also works
                            (legacy name)

Linux archives are named linux-<arch>-glibc or linux-<arch>-musl (auto-detected
from ldd / /lib/ld-musl-*.so.1). Tags <= v0.0.0-alpha.18 used the legacy
glibc-only linux-<arch> slug; pinning such a tag on glibc falls back to it
only when the suffixed archive is absent from SHA256SUMS.txt. Musl hosts
never use the legacy slug: musl binaries require v0.0.0-alpha.19 or later.

Examples:
  curl -fsSL https://vaeljs.com/install.sh | bash
  curl -fsSL https://vaeljs.com/install.sh | bash -s -- --lite
  curl -fsSL https://vaeljs.com/install.sh | bash -s -- --all --version v0.0.0-alpha.19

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

# Resolve a redirect Location against the current URL. Prints the absolute
# URL, or returns 1 unless the result is https://. Relative references are
# resolved against the current https:// origin. The host allowlist is only
# applied to the initial URL (assert_https_url); redirect targets (for
# example GitHub release-asset CDNs) are constrained to HTTPS here, exactly
# like curl --proto-redir '=https'.
resolve_https_redirect() {
  local current="$1" loc="$2" origin rest path dir authority remainder no_fragment
  loc=$(printf '%s' "${loc}" | tr -d '\r' | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//')
  [[ -n "${loc}" ]] || return 1
  case "${loc}" in
    https://*) printf '%s' "${loc}"; return 0 ;;
  esac
  rest="${loc}"
  case "${rest}" in
    *://*) return 1 ;;
  esac
  # A leading scheme (token ':') that is not https:// is not a relative path.
  case "${loc}" in
    [A-Za-z]*:*)
      case "${loc%%:*}" in
        *[!A-Za-z0-9+.-]*) ;;
        *) return 1 ;;
      esac
      ;;
  esac
  # Split the current URL into authority and the rest at the FIRST of
  # '/', '?' or '#', so an origin-only URL carrying a query or fragment
  # (https://host?x, https://host#x) never leaves that query/fragment in
  # the computed origin. The current path is whatever remains after the
  # authority, with any query/fragment stripped.
  case "${current}" in
    https://*) ;;
    *) return 1 ;;
  esac
  rest="${current#https://}"
  authority="${rest%%/*}"
  authority="${authority%%\?*}"
  authority="${authority%%#*}"
  [[ -n "${authority}" ]] || return 1
  origin="https://${authority}"
  remainder="${rest:${#authority}}"
  path="${remainder%%\?*}"
  path="${path%%#*}"
  [[ -n "${path}" ]] || path="/"
  # Standard URI-reference resolution (RFC 3986 §5.2), HTTPS-only result:
  #   //host/path -> https://host/path   (network-path reference)
  #   ?query      -> current path with the query replaced (old query and
  #                  fragment dropped)
  #   #fragment   -> current URL without its fragment, plus the fragment
  #                  (query retained)
  #   /path       -> origin + path
  #   file        -> origin + current path's directory + file
  case "${loc}" in
    //*)
      [[ -n "${loc#//}" ]] || return 1
      printf 'https:%s' "${loc}"; return 0 ;;
    \?*)
      no_fragment="${current%%#*}"
      printf '%s%s' "${no_fragment%%\?*}" "${loc}"; return 0 ;;
    \#*)
      printf '%s%s' "${current%%#*}" "${loc}"; return 0 ;;
    /*) printf '%s%s' "${origin}" "${loc}"; return 0 ;;
  esac
  dir="${path%/*}/"
  printf '%s%s%s' "${origin}" "${dir}" "${loc}"
}

# GNU wget fallback with a bounded manual redirect loop. wget's own redirect
# following does not apply --https-only to redirects, so auto-redirects are
# disabled (--max-redirect=0); each hop's headers are fetched with --spider
# first and every Location is validated as https before the next request.
# If response headers cannot be fetched/parsed (e.g. a wget without
# --spider/--server-response, such as BusyBox wget), the download fails
# cleanly instead of following redirects blindly. curl remains preferred.
#
# Real header formats differ and both are parsed (leading whitespace is
# stripped per line):
# - GNU Wget 1.x --server-response indents records by two spaces:
#     "  HTTP/1.1 200 OK" and "  Location: https://..."
# - GNU Wget2 2.x prints HTTP/2-style pseudo-headers plus a trailer:
#     ":status: 200", "location: https://...", "HTTP response 200  [url]"
# --no-config (ignore ~/.wgetrc / wget2rc, so user config cannot weaken
# TLS or redirect policy) is passed only when the installed wget accepts
# it (probed once with --version; Wget2 hides it from --help); older and
# BusyBox wgets simply omit it.
wget_manual_download() {
  local url="$1"
  local dest="$2"
  local max_bytes="$3"
  local max_time="$4"
  local hop=0 headers line status="" location="" code="" rest wget_no_config=""
  local cap wget_status head_status had_errexit trimmed
  local -a pipe_status=()
  command -v head >/dev/null 2>&1 || die "head is required to cap wget downloads"
  # Probe, don't grep --help: Wget2 accepts --no-config but hides it from
  # --help, and a wget without the option rejects it before --version runs.
  if wget --no-config --version >/dev/null 2>&1; then
    wget_no_config="--no-config"
  fi
  while true; do
    case "${url}" in
      https://*) ;;
      *) return 1 ;;
    esac
    # Word splitting of ${wget_no_config} is intentional (empty or a single
    # flag); it is never attacker-controlled.
    # shellcheck disable=SC2086
    # No >/dev/null: GNU Wget 1.x --server-response writes to stderr, but
    # Wget2 writes its spider log (":status:", "location:", ...) to stdout.
    # Spider mode fetches no body, so capturing both streams pollutes
    # nothing; -q on the body fetch below keeps diagnostics off stdout.
    headers=$(wget ${wget_no_config} --spider --max-redirect=0 --server-response --timeout="${max_time}" "${url}" 2>&1) || true
    status=""
    location=""
    code=""
    while IFS= read -r line || [[ -n "${line}" ]]; do
      line=${line%$'\r'}
      trimmed="${line#"${line%%[![:space:]]*}"}"
      case "${trimmed}" in
        HTTP/*)
          rest="${trimmed#* }"
          code="${rest%% *}"
          status="${trimmed}"
          ;;
        "HTTP response "*)
          # Wget2 trailer "HTTP response 302  [url]": code is the 3rd field.
          rest="${trimmed#HTTP response }"
          rest="${rest#"${rest%%[![:space:]]*}"}"
          code="${rest%%[[:space:]]*}"
          status="${trimmed}"
          ;;
        :status:*)
          rest="${trimmed#:status:}"
          rest="${rest#"${rest%%[![:space:]]*}"}"
          code="${rest%%[[:space:]]*}"
          status="HTTP/2 ${code}"
          ;;
        # Header names are case-insensitive (RFC 9110 §5.1); Wget 1.x
        # prints "Location:", Wget2 prints "location:", and builds in
        # the wild emit e.g. "LOCATION:". Matching each letter in
        # either case (the portable Bash 3.2 equivalent of
        # tolower(field) before comparing) accepts every casing.
        [Ll][Oo][Cc][Aa][Tt][Ii][Oo][Nn]:*) location="${trimmed#*:}" ;;
      esac
    done <<< "${headers}"
    [[ -n "${status}" ]] || return 1
    if [[ "${code}" =~ ^3[0-9][0-9]$ ]]; then
      [[ "${hop}" -lt 5 ]] || return 1
      url=$(resolve_https_redirect "${url}" "${location}") || return 1
      hop=$((hop + 1))
      continue
    fi
    [[ "${code}" == "200" ]] || return 1
    break
  done
  # Final body fetch: no redirects are followed at all (--max-redirect=0).
  # wget has no --max-filesize, so cap the body in the pipe: head -c closes
  # after max_bytes+1 and wget stops on SIGPIPE instead of writing an
  # unbounded file. pipefail would treat that SIGPIPE (141) as failure even
  # when the cap worked, so read PIPESTATUS in one assignment. A short body
  # is wget 0 and head 0; anything else, including a body over the cap, is
  # rejected below.
  cap=$((max_bytes + 1))
  had_errexit=0
  case $- in
    *e*) had_errexit=1 ;;
  esac
  set +e
  # Word splitting of ${wget_no_config} is intentional (see above).
  # shellcheck disable=SC2086
  wget ${wget_no_config} --https-only --secure-protocol=TLSv1_2 --timeout="${max_time}" \
    --max-redirect=0 -qO- "${url}" | head -c "${cap}" > "${dest}"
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
  return 0
}

download() {
  local url="$1"
  local dest="$2"
  local max_bytes="$3"
  local max_time="${4:-300}"
  local size
  rm -f -- "${dest}"
  assert_https_url "${url}" || return 1
  if command -v curl >/dev/null 2>&1; then
    # -q first: ignore any user ~/.curlrc (e.g. one disabling certificate
    # checks); the explicit --proto/--proto-redir/TLS flags then apply.
    if ! curl -q -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 --retry 3 --retry-delay 1 \
      --max-time "${max_time}" --max-redirs 5 --max-filesize "${max_bytes}" \
      -o "${dest}" "${url}"; then
      rm -f -- "${dest}"
      return 1
    fi
  elif command -v wget >/dev/null 2>&1; then
    if ! wget_manual_download "${url}" "${dest}" "${max_bytes}" "${max_time}"; then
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
    else
      printf '%s\n' 'SHA256SUMS.txt contains a malformed line' >&2
      return 1
    fi
  done < "${sums_file}"
  if [[ "${count}" -ne 1 ]]; then
    printf 'expected exactly one checksum for %s, found %s\n' "${archive_name}" "${count}" >&2
    return 1
  fi
  printf '%s\n' "${expected}"
}

# Count well-formed checksum entries for a name. Prints the count.
# Returns 1 (no count printed) when the manifest itself is invalid
# (unexpected size, NUL, or a malformed non-empty line), so callers only
# fall back to a legacy slug when the preferred slug is *genuinely absent*
# from a valid manifest — never on a duplicate or malformed manifest.
lookup_hash_count() {
  local sums_file="$1"
  local archive_name="$2"
  local line name count=0 size
  local re='^([0-9a-fA-F]{64})  ([^[:space:]]+)$'
  size=$(wc -c < "${sums_file}" | tr -d '[:space:]')
  if [[ ! "${size}" =~ ^[0-9]+$ ]] || [[ "${size}" -lt 1 ]] || [[ "${size}" -gt ${MAX_SUMS_BYTES} ]]; then
    return 1
  fi
  if ! cmp -s "${sums_file}" <(tr -d '\000' < "${sums_file}"); then
    return 1
  fi
  while IFS= read -r line || [[ -n "${line}" ]]; do
    line=${line%$'\r'}
    [[ -z "${line}" ]] && continue
    if [[ ! "${line}" =~ ${re} ]]; then
      return 1
    fi
    name="${BASH_REMATCH[2]}"
    if [[ "${name}" == "${archive_name}" ]]; then
      count=$((count + 1))
    fi
  done < "${sums_file}"
  printf '%s\n' "${count}"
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

normalize_arch_slug() {
  local raw lower
  raw=$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')
  lower="${raw}"
  case "${lower}" in
    x86_64|amd64|x64) printf '%s' 'amd64' ;;
    aarch64|arm64) printf '%s' 'arm64' ;;
    *) return 1 ;;
  esac
}

normalize_libc_value() {
  local raw
  raw=$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')
  case "${raw}" in
    glibc|gnu) printf '%s' 'glibc' ;;
    musl) printf '%s' 'musl' ;;
    *) return 1 ;;
  esac
}

# Musl wins when ldd says so. /lib/ld-musl-*.so.1 alone is not enough on a
# glibc host with a compat symlink, so a present glibc loader breaks the tie.
detect_libc_linux() {
  local ldd_out=""
  if command -v ldd >/dev/null 2>&1; then
    ldd_out=$(ldd --version 2>&1 | tr '[:upper:]' '[:lower:]' || true)
    case "${ldd_out}" in
      *musl*) printf '%s' 'musl'; return 0 ;;
    esac
  fi
  if [[ -e /lib64/ld-linux-x86-64.so.2 || -e /lib/ld-linux.so.2 || -e /lib64/ld-linux-aarch64.so.1 || -e /lib/ld-linux-aarch64.so.1 ]]; then
    printf '%s' 'glibc'; return 0
  fi
  if [[ -e /lib/ld-musl-x86_64.so.1 || -e /lib/ld-musl-aarch64.so.1 || -e /lib/ld-musl-arm.so.1 ]]; then
    printf '%s' 'musl'; return 0
  fi
  case "${ldd_out}" in
    *gnu*|*glibc*) printf '%s' 'glibc'; return 0 ;;
  esac
  printf '%s' 'glibc'
}

# Tags up to v0.0.0-alpha.18 shipped linux-<arch> without a libc suffix.
# Overflow-free and octal-safe: strip leading zeros (so "018" is decimal 18,
# never octal), then decide by digit count ("18" is the largest legacy
# value, so any 3+ digit canonical suffix is newer) and a string compare
# for the two-digit case. No Bash arithmetic on the raw suffix, so an
# oversized suffix (e.g. alpha.99999999999999999999) cannot wrap.
version_uses_legacy_linux_slug() {
  local v="$1" n
  case "${v}" in
    v0.0.0-alpha.*) ;;
    *) return 1 ;;
  esac
  n="${v#v0.0.0-alpha.}"
  case "${n}" in
    ''|*[!0-9]*) return 1 ;;
  esac
  n="${n#"${n%%[!0]*}"}"
  [[ -n "${n}" ]] || n="0"
  case "${#n}" in
    1) return 0 ;;
    2)
      [[ "${n}" == "18" ]] && return 0
      [[ "${n}" < "18" ]]
      return $?
      ;;
    *) return 1 ;;
  esac
}

legacy_target_for() {
  local target="$1"
  case "${target}" in
    linux-*-glibc|linux-*-musl)
      printf '%s' "${target%-*}"
      ;;
    *) return 1 ;;
  esac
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
  local uname_s uname_m arch_slug translated raw_arch libc_slug
  uname_s=$(uname -s)
  uname_m=$(uname -m)
  ARCHIVE_EXT="tar.gz"
  BIN_SUFFIX=""
  IS_WINDOWS=0
  case "${uname_s}" in
    Linux) OS_SLUG="linux" ;;
    Darwin) OS_SLUG="macos" ;;
    MINGW*|MSYS*|CYGWIN*)
      OS_SLUG="windows"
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
  # CPU selection: ARCH > VAEL_ARCH > host detection.
  raw_arch="${ARCH:-${VAEL_ARCH:-}}"
  if [[ -n "${raw_arch}" ]]; then
    arch_slug=$(normalize_arch_slug "${raw_arch}") || die "unsupported architecture: ${raw_arch}. Supported: amd64, arm64 (aliases x86_64/amd64/x64, aarch64/arm64)."
  elif [[ "${IS_WINDOWS}" -eq 1 ]]; then
    arch_slug=$(detect_windows_arch) || die "unsupported Windows architecture (${PROCESSOR_ARCHITEW6432:-${PROCESSOR_ARCHITECTURE:-${uname_m}}}). Supported: windows-amd64, windows-arm64."
  else
    case "${uname_m}" in
      x86_64|amd64) arch_slug="amd64" ;;
      aarch64|arm64) arch_slug="arm64" ;;
      *)
        die "unsupported architecture: ${uname_m}. Supported: x86_64, arm64."
        ;;
    esac
    if [[ "${OS_SLUG}" == "macos" && "${arch_slug}" == "amd64" ]]; then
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
  ARCH_SLUG="${arch_slug}"
  if [[ "${OS_SLUG}" == "linux" ]]; then
    if [[ -n "${LIBC}" ]]; then
      libc_slug=$(normalize_libc_value "${LIBC}") || die "--libc must be glibc or musl"
      LIBC="${libc_slug}"
    else
      LIBC=$(detect_libc_linux)
    fi
    TARGET="linux-${ARCH_SLUG}-${LIBC}"
  else
    if [[ -n "${LIBC}" ]]; then
      die "--libc only applies to Linux targets"
    fi
    TARGET="${OS_SLUG}-${ARCH_SLUG}"
  fi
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
  local bin_count=0 license_count=0 notices_count=0 types_count=0 entry_count=0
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
      THIRD_PARTY_NOTICES.md)
        notices_count=$((notices_count + 1))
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
  # Optional. Tags that predate the notice file must still install.
  if [[ "${notices_count}" -gt 1 ]]; then
    printf '%s\n' 'archive contains more than one THIRD_PARTY_NOTICES.md' >&2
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
    THIRD_PARTY_NOTICES.md)
      printf '%s' 'notices'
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
  local count=0 i=0 bin_count=0 license_count=0 notices_count=0 types_count=0 total_bytes=0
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
      notices) notices_count=$((notices_count + 1)) ;;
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
  if [[ "${notices_count}" -gt 1 ]]; then
    printf '%s\n' 'archive contains more than one THIRD_PARTY_NOTICES.md' >&2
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
  local bin_count=0 license_count=0 notices_count=0 types_count=0 entry_count=0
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
      notices) notices_count=$((notices_count + 1)) ;;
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
  if [[ "${notices_count}" -gt 1 ]]; then
    printf '%s\n' 'archive contains more than one THIRD_PARTY_NOTICES.md' >&2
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

# Refuse if any existing component of $1 (each ancestor, and $1 itself when
# it exists) is a symlink. Components that do not exist yet cannot be links.
# Bash 3.2 compatible: no mapfile/readarray.
assert_no_symlink_components() {
  local target="$1"
  local cur="" part rest
  case "${target}" in
    /*) cur="" ;;
    *) target="${PWD}/${target}" ;;
  esac
  rest="${target#/}"
  while [[ -n "${rest}" ]]; do
    case "${rest}" in
      */*) part="${rest%%/*}"; rest="${rest#*/}" ;;
      *) part="${rest}"; rest="" ;;
    esac
    [[ -n "${part}" ]] || continue
    cur="${cur}/${part}"
    if [[ -L "${cur}" ]]; then
      printf 'refusing symlinked path component: %s\n' "${cur}" >&2
      return 1
    fi
  done
  return 0
}

# Canonical form for overlap checks: resolve the longest existing prefix
# with pwd -P, then re-append the non-existing remainder lexically.
canonical_prefix() {
  local p="$1" prefix suffix resolved
  prefix="${p}"
  suffix=""
  while [[ ! -e "${prefix}" && "${prefix}" != "/" && -n "${prefix}" ]]; do
    suffix="/${prefix##*/}${suffix}"
    prefix="${prefix%/*}"
    [[ -n "${prefix}" ]] || prefix="/"
  done
  if [[ -e "${prefix}" ]]; then
    resolved=$(cd -- "${prefix}" 2>/dev/null && pwd -P) || return 1
  else
    resolved="${prefix}"
  fi
  printf '%s%s' "${resolved}" "${suffix}"
}

# True (rc 0) when two canonical paths overlap: equal, or one inside the other.
paths_overlap() {
  local a="$1" b="$2"
  case "${a}" in
    "${b}"|"${b}/"*) return 0 ;;
  esac
  case "${b}" in
    "${a}/"*) return 0 ;;
  esac
  return 1
}

# Refuse to run as root at all (EUID = 0) unless VAEL_ALLOW_ROOT=1 (or the
# legacy VAEL_ALLOW_ROOT_INSTALL=1) explicitly opts in. Called from main()
# before any destination directory is created or resolved for creation, so
# an elevated invocation cannot establish or mutate an untrusted user tree.
# --help is exempt (it prints and exits before this check). The effective
# uid comes from Bash's own ${EUID} directly — no external `id` to fail or
# spoof via PATH — and an unset/non-numeric EUID fails closed (refused),
# since non-root cannot be proven without it.
assert_root_install_permitted() {
  local uid="${EUID:-}"
  if [[ ! "${uid}" =~ ^[0-9]+$ ]]; then
    printf 'refusing to run install.sh as root (EUID unset or non-numeric); re-run as a regular user, or set VAEL_ALLOW_ROOT=1 to override\n' >&2
    return 1
  fi
  [[ "${uid}" == "0" ]] || return 0
  [[ "${VAEL_ALLOW_ROOT:-}" == "1" || "${VAEL_ALLOW_ROOT_INSTALL:-}" == "1" ]] && return 0
  printf 'refusing to run install.sh as root (EUID = 0); re-run as a regular user, or set VAEL_ALLOW_ROOT=1 to override\n' >&2
  return 1
}

# Refuse elevated installs into a tree the effective user does not own:
# running as root (EUID = 0) into a non-root-owned bin/data directory is
# refused unless VAEL_ALLOW_ROOT=1 / VAEL_ALLOW_ROOT_INSTALL=1 explicitly
# overrides. Ownership is read from the nearest existing ancestor of $1
# (checked before mkdir). Defence in depth behind the main() root refusal.
assert_root_install_allowed() {
  local dir="$1" ancestor owner uid="${EUID:-}"
  # Bash ${EUID} directly (no external `id`); unset/non-numeric fails
  # closed into the root path below (ownership + explicit override).
  if [[ "${uid}" =~ ^[0-9]+$ && "${uid}" != "0" ]]; then return 0; fi
  [[ "${VAEL_ALLOW_ROOT:-}" == "1" || "${VAEL_ALLOW_ROOT_INSTALL:-}" == "1" ]] && return 0
  ancestor="${dir}"
  while [[ ! -e "${ancestor}" && "${ancestor}" != "/" && -n "${ancestor}" ]]; do
    ancestor="${ancestor%/*}"
    [[ -n "${ancestor}" ]] || ancestor="/"
  done
  owner=$(stat -c '%u' -- "${ancestor}" 2>/dev/null) || owner=$(stat -f '%u' -- "${ancestor}" 2>/dev/null) || owner=""
  [[ "${owner}" == "0" ]] && return 0
  printf 'refusing to install as root into non-root-owned directory: %s (set VAEL_ALLOW_ROOT=1 to override)\n' "${dir}" >&2
  return 1
}

atomic_install() {
  local src="$1"
  local dest="$2"
  local mode="$3"
  local tmp
  # Unpredictable staging name in the target directory (mktemp), never a
  # predictable "${dest}.new.$$" another local user could pre-plant.
  tmp=$(mktemp "${dest}.new.XXXXXX") || return 1
  PARTIAL_FILES+=("${tmp}")
  if [[ -L "${dest}" ]]; then
    printf 'refusing to replace a symlink: %s\n' "${dest}" >&2
    return 1
  elif [[ -e "${dest}" && ! -f "${dest}" ]]; then
    printf 'refusing to replace non-file: %s\n' "${dest}" >&2
    return 1
  fi
  assert_no_symlink_components "$(dirname -- "${dest}")" || return 1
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
  # Every existing component of the destination (including data_dir/types
  # and the per-binary types dir itself) must be link-free before the
  # recursive removal/copy below. A symlinked types/ parent would otherwise
  # redirect the rm -rf/cp outside the selected data tree.
  assert_no_symlink_components "${dest}" || return 1
  if [[ -L "${dest}" ]]; then
    printf 'refusing symlinked types destination: %s\n' "${dest}" >&2
    return 1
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
  local expected src exe dest_types bin_file legacy_target="" preferred_count=""
  local url="${RELEASE_BASE}/${VERSION}/${archive_name}"

  bin_file="${bin}${BIN_SUFFIX}"
  # Resolve the checksum before downloading so a legacy-slug pin
  # (<= v0.0.0-alpha.18) falls back cleanly, and nothing is fetched blind.
  # Legacy linux-<arch> archives are glibc-only: NEVER fall back to them on
  # musl. Fallback happens only when the preferred slug is genuinely absent
  # (count 0) from a valid manifest — never on duplicates/malformed entries.
  if ! expected=$(lookup_hash "${TMP_DIR}/SHA256SUMS.txt" "${archive_name}" 2>/dev/null); then
    expected=""
    if [[ "${OS_SLUG}" == "linux" && "${TARGET}" == *-musl ]]; then
      die "no musl archive (${archive_name}) in SHA256SUMS.txt for ${VERSION}; musl binaries require v0.0.0-alpha.19 or later (or pass --libc glibc on a glibc host)"
    fi
    if [[ "${OS_SLUG}" == "linux" ]] && version_uses_legacy_linux_slug "${VERSION}"; then
      legacy_target=$(legacy_target_for "${TARGET}") || legacy_target=""
      if [[ -n "${legacy_target}" ]]; then
        preferred_count=$(lookup_hash_count "${TMP_DIR}/SHA256SUMS.txt" "${archive_name}") || die "checksum manifest rejected for ${archive_name}"
        [[ "${preferred_count}" == "0" ]] || die "checksum entry rejected for ${archive_name}"
        archive_name="${bin}-${VERSION}-${legacy_target}.${ARCHIVE_EXT}"
        archive_path="${TMP_DIR}/${archive_name}"
        url="${RELEASE_BASE}/${VERSION}/${archive_name}"
        expected=$(lookup_hash "${TMP_DIR}/SHA256SUMS.txt" "${archive_name}") || die "checksum entry rejected for ${archive_name}"
      fi
    fi
    [[ -n "${expected}" ]] || die "checksum entry rejected for ${archive_name}"
  fi
  log "downloading ${archive_name}"
  download "${url}" "${archive_path}" "${MAX_ARCHIVE_BYTES}" 300 || die "failed to download ${archive_name}"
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

  # Reject symlinked ancestors inside/at the selected dirs (notably a
  # pre-planted ${DATA_DIR}/types link) before any mkdir/rm/cp follows them.
  assert_no_symlink_components "${BIN_DIR}" || die "refusing symlinked bin dir: ${BIN_DIR}"
  assert_no_symlink_components "${DATA_DIR}" || die "refusing symlinked data dir: ${DATA_DIR}"
  assert_no_symlink_components "${DATA_DIR}/types" || die "refusing symlinked types path: ${DATA_DIR}/types"
  mkdir -p -- "${BIN_DIR}" "${DATA_DIR}/types"
  exe="${BIN_DIR}/${bin_file}"
  atomic_install "${src}" "${exe}" 0755 || die "failed to install ${exe}"
  if [[ "${IS_WINDOWS}" -eq 1 ]]; then
    unblock_windows_file "${exe}"
    [[ -f "${exe}" && ! -L "${exe}" && -s "${exe}" ]] || die "installed binary is not a regular file: ${exe}"
  else
    clear_quarantine "${exe}"
    [[ -f "${exe}" && ! -L "${exe}" && -x "${exe}" ]] || die "installed binary is not executable: ${exe}"
  fi

  dest_types="${DATA_DIR}/types/${bin}"
  install_types "${extract_dir}/types" "${dest_types}" || die "failed to install types for ${bin}"
  atomic_install "${extract_dir}/LICENSE.md" "${DATA_DIR}/LICENSE.md" 0644 || die "failed to install LICENSE.md"
  # Absent on tags that predate this file. Present copies must be regular files.
  if [[ -e "${extract_dir}/THIRD_PARTY_NOTICES.md" || -L "${extract_dir}/THIRD_PARTY_NOTICES.md" ]]; then
    [[ -f "${extract_dir}/THIRD_PARTY_NOTICES.md" && ! -L "${extract_dir}/THIRD_PARTY_NOTICES.md" ]] || die "THIRD_PARTY_NOTICES.md is not a regular file"
    atomic_install "${extract_dir}/THIRD_PARTY_NOTICES.md" "${DATA_DIR}/THIRD_PARTY_NOTICES.md" 0644 || die "failed to install THIRD_PARTY_NOTICES.md"
    NOTICES_INSTALLED=1
  fi
}

smoke_check() {
  local bin="$1"
  local exe="${BIN_DIR}/${bin}${BIN_SUFFIX}"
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
  local bin_dir="${BIN_DIR}"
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
      --libc)
        [[ $# -ge 2 ]] || die "--libc requires a value"
        LIBC="$2"
        shift 2
        ;;
      --check)
        SHOW_CHECK=1
        shift
        ;;
      --self-test)
        SHOW_SELF_TEST=1
        shift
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
  if [[ -z "${LIBC}" && -n "${VAEL_LIBC:-}" ]]; then
    LIBC="${VAEL_LIBC}"
  fi
  if [[ -n "${LIBC}" ]]; then
    LIBC=$(normalize_libc_value "${LIBC}") || die "--libc must be glibc or musl"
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

windows_unix_path() {
  local p="$1"
  if command -v cygpath >/dev/null 2>&1; then
    cygpath -u -- "${p}" 2>/dev/null && return 0
  fi
  printf '%s' "${p}" | tr '\\' '/'
}

# Sets BIN_DIR and DATA_DIR. $1 = 1 to create/resolve real dirs (install),
# 0 for print-only resolution (--check: no mkdir, no canonicalisation).
resolve_install_dirs() {
  local create="${1:-1}" resolved_dir resolved_data local_app tmp_canon bin_canon data_canon
  # Binary directory: explicit > XDG_BIN_HOME > platform default.
  if [[ -n "${INSTALL_DIR}" ]]; then
    BIN_DIR="${INSTALL_DIR}"
  elif [[ -n "${XDG_BIN_HOME:-}" ]]; then
    BIN_DIR="${XDG_BIN_HOME}"
  elif [[ "${IS_WINDOWS}" -eq 1 ]]; then
    if [[ -n "${LOCALAPPDATA:-}" ]]; then
      local_app=$(windows_unix_path "${LOCALAPPDATA}")
      BIN_DIR="${local_app}/Programs/bin"
    else
      [[ -n "${HOME:-}" ]] || die "HOME is not set; pass --install-dir or set XDG_BIN_HOME"
      BIN_DIR="${HOME}/AppData/Local/Programs/bin"
    fi
  else
    [[ -n "${HOME:-}" ]] || die "HOME is not set; pass --install-dir or set XDG_BIN_HOME"
    BIN_DIR="${HOME}/.local/bin"
  fi
  # Supporting files: <XDG_DATA_HOME or platform default>/vaeljs.
  if [[ -n "${XDG_DATA_HOME:-}" ]]; then
    DATA_DIR="${XDG_DATA_HOME}/vaeljs"
  elif [[ "${IS_WINDOWS}" -eq 1 ]]; then
    if [[ -n "${LOCALAPPDATA:-}" ]]; then
      local_app=$(windows_unix_path "${LOCALAPPDATA}")
      DATA_DIR="${local_app}/vaeljs"
    else
      [[ -n "${HOME:-}" ]] || die "HOME is not set; pass --install-dir or set XDG_DATA_HOME"
      DATA_DIR="${HOME}/AppData/Local/vaeljs"
    fi
  elif [[ "${OS_SLUG}" == "macos" ]]; then
    [[ -n "${HOME:-}" ]] || die "HOME is not set; pass --install-dir or set XDG_DATA_HOME"
    DATA_DIR="${HOME}/Library/Application Support/vaeljs"
  else
    [[ -n "${HOME:-}" ]] || die "HOME is not set; pass --install-dir or set XDG_DATA_HOME"
    DATA_DIR="${HOME}/.local/share/vaeljs"
  fi
  case "${BIN_DIR}" in
    *$'\n'*|*$'\r'*) die "bin dir contains control characters" ;;
  esac
  case "${DATA_DIR}" in
    *$'\n'*|*$'\r'*) die "data dir contains control characters" ;;
  esac
  if [[ "${create}" -eq 1 ]]; then
    # Before mkdir follows anything: no symlinked existing components in
    # either selected dir, and no elevated install into a user-owned tree.
    assert_no_symlink_components "${BIN_DIR}" || die "refusing symlinked bin dir: ${BIN_DIR}"
    assert_no_symlink_components "${DATA_DIR}" || die "refusing symlinked data dir: ${DATA_DIR}"
    assert_root_install_allowed "${BIN_DIR}" || die "refusing elevated install into ${BIN_DIR}"
    assert_root_install_allowed "${DATA_DIR}" || die "refusing elevated install into ${DATA_DIR}"
    mkdir -p -- "${BIN_DIR}" "${DATA_DIR}" || die "cannot create bin/data directories"
    resolved_dir=$(cd -- "${BIN_DIR}" && pwd -P) || die "cannot resolve bin dir"
    BIN_DIR="${resolved_dir}"
    resolved_data=$(cd -- "${DATA_DIR}" && pwd -P) || die "cannot resolve data dir"
    DATA_DIR="${resolved_data}"
  fi
  if [[ "${BIN_DIR}" == "/" || "${DATA_DIR}" == "/" ]]; then
    die "refusing to install into /"
  fi
  if [[ -n "${TMP_DIR}" ]]; then
    tmp_canon=$(canonical_prefix "${TMP_DIR}") || die "cannot resolve temporary directory"
    bin_canon=$(canonical_prefix "${BIN_DIR}") || die "cannot resolve bin dir"
    data_canon=$(canonical_prefix "${DATA_DIR}") || die "cannot resolve data dir"
    if paths_overlap "${bin_canon}" "${tmp_canon}"; then
      die "scratch dir overlaps bin dir (bin_dir=${BIN_DIR}, scratch=${TMP_DIR}); TMPDIR must not point into/alias the install dirs"
    fi
    if paths_overlap "${data_canon}" "${tmp_canon}"; then
      die "scratch dir overlaps data dir (data_dir=${DATA_DIR}, scratch=${TMP_DIR}); TMPDIR must not point into/alias the install dirs"
    fi
  fi
}

print_check() {
  local display_version b archive_name check_target="${TARGET}" legacy_note=""
  if [[ -n "${VERSION}" ]]; then
    display_version=$(normalize_version "${VERSION}") || die "invalid version tag"
  else
    display_version="<latest>"
  fi
  resolve_install_dirs 0
  # Offline legacy handling: tags <= v0.0.0-alpha.18 shipped the unsuffixed
  # linux-<arch> slug (glibc-only). Print the archive that would actually
  # be installed (manifest-dependent fallback) without any network access.
  if [[ "${OS_SLUG}" == "linux" && "${display_version}" != "<latest>" ]] && version_uses_legacy_linux_slug "${display_version}"; then
    check_target=$(legacy_target_for "${TARGET}") || check_target="${TARGET}"
    legacy_note="legacy glibc naming for tags <= v0.0.0-alpha.18 (${check_target} without a libc suffix); install falls back to this slug only if the suffixed archive is absent from SHA256SUMS.txt"
  fi
  printf 'target: %s\n' "${TARGET}"
  printf 'version: %s\n' "${display_version}"
  if [[ "${BIN}" == "all" ]]; then
    for b in vjs vjs-lite; do
      archive_name="${b}-${display_version}-${check_target}.${ARCHIVE_EXT}"
      printf 'archive: %s\n' "${archive_name}"
    done
  else
    archive_name="${BIN}-${display_version}-${check_target}.${ARCHIVE_EXT}"
    printf 'archive: %s\n' "${archive_name}"
  fi
  if [[ -n "${legacy_note}" ]]; then
    printf 'archive_note: %s\n' "${legacy_note}"
  fi
  printf 'bin_dir: %s\n' "${BIN_DIR}"
  printf 'data_dir: %s\n' "${DATA_DIR}"
  if [[ -n "${legacy_note}" && "${TARGET}" == *-musl ]]; then
    die "musl binaries require v0.0.0-alpha.19 or later: legacy archives (<= v0.0.0-alpha.18) are glibc-only and are never used on musl (or pass --libc glibc on a glibc host)"
  fi
}

# Offline checks only: synthetic SHA-256 verification and archive-entry
# traversal rejection. Runs under TMP_DIR; never touches the network.
run_self_test() {
  local payload sums h got stage evil_list evil_archive kind
  payload="${TMP_DIR}/selftest-payload"
  sums="${TMP_DIR}/selftest-SHA256SUMS.txt"
  printf 'vaeljs-self-test\n' > "${payload}"
  h=$(hash_file "${payload}") || die "self-test: cannot hash payload"
  verify_sha256 "${payload}" "${h}" || die "self-test: sha256 verify failed"
  printf 'self-test: sha256 verify ok\n'
  if verify_sha256 "${payload}" "0000000000000000000000000000000000000000000000000000000000000000" 2>/dev/null; then
    die "self-test: sha256 accepted a wrong checksum"
  fi
  printf '%s  %s\n' "${h}" 'vjs-selftest.tar.gz' > "${sums}"
  got=$(lookup_hash "${sums}" 'vjs-selftest.tar.gz') || die "self-test: checksum lookup failed"
  [[ "${got}" == "${h}" ]] || die "self-test: checksum lookup mismatch"
  if lookup_hash "${sums}" 'missing.tar.gz' 2>/dev/null; then
    die "self-test: checksum lookup accepted a missing entry"
  fi
  printf 'self-test: SHA256SUMS lookup ok\n'
  # Path-traversal rejection (zip-name gate shares the same rules).
  zip_name_is_unsafe '../evil' || die "self-test: accepted ../evil"
  zip_name_is_unsafe '/abs/path' || die "self-test: accepted absolute path"
  zip_name_is_unsafe 'a/../../evil' || die "self-test: accepted a/../../evil"
  if zip_name_is_unsafe 'types/index.d.ts'; then
    die "self-test: rejected a safe types/ entry"
  fi
  printf 'self-test: archive traversal rejection ok\n'
  # Full tar gate: a well-formed archive passes, a crafted ../evil fails.
  stage="${TMP_DIR}/selftest-stage"
  mkdir -p "${stage}/types"
  printf 'fake-binary\n' > "${stage}/vjs"
  printf 'license\n' > "${stage}/LICENSE.md"
  printf 'types\n' > "${stage}/types/index.d.ts"
  tar -czf "${TMP_DIR}/selftest-good.tar.gz" -C "${stage}" vjs LICENSE.md types
  assert_archive_members "${TMP_DIR}/selftest-good.tar.gz" vjs "${TMP_DIR}/selftest-good.list" || die "self-test: rejected a valid archive"
  printf 'self-test: tar member gate accepts a valid archive\n'
  printf 'notices\n' > "${stage}/THIRD_PARTY_NOTICES.md"
  tar -czf "${TMP_DIR}/selftest-notices.tar.gz" -C "${stage}" vjs LICENSE.md THIRD_PARTY_NOTICES.md types
  assert_archive_members "${TMP_DIR}/selftest-notices.tar.gz" vjs "${TMP_DIR}/selftest-notices.list" || die "self-test: rejected an archive that includes THIRD_PARTY_NOTICES.md"
  kind=$(zip_name_kind vjs THIRD_PARTY_NOTICES.md) || die "self-test: rejected THIRD_PARTY_NOTICES.md"
  [[ "${kind}" == "notices" ]] || die "self-test: THIRD_PARTY_NOTICES.md kind was ${kind}"
  printf 'self-test: THIRD_PARTY_NOTICES.md is optional and accepted\n'
  if command -v python3 >/dev/null 2>&1; then
    evil_archive="${TMP_DIR}/selftest-evil.tar.gz"
    python3 - "${evil_archive}" <<'PY'
import io, sys, tarfile
with tarfile.open(sys.argv[1], "w:gz") as tf:
    for name, data in (("vjs", b"x\n"), ("LICENSE.md", b"x\n"), ("types/index.d.ts", b"x\n")):
        info = tarfile.TarInfo(name)
        info.size = len(data)
        tf.addfile(info, io.BytesIO(data))
    info = tarfile.TarInfo("../evil")
    data = b"evil\n"
    info.size = len(data)
    tf.addfile(info, io.BytesIO(data))
PY
    evil_list="${TMP_DIR}/selftest-evil.list"
    if assert_archive_members "${evil_archive}" vjs "${evil_list}" 2>/dev/null; then
      die "self-test: tar gate accepted a ../evil entry"
    fi
    [[ ! -e "${TMP_DIR}/evil" ]] || die "self-test: evil entry was extracted"
    printf 'self-test: tar gate rejects ../evil before extract\n'
  fi
  # Symlinked data-dir ancestor rejection (the types/ parent case): a
  # symlinked component inside the scratch tree must be refused before
  # any rm/cp would follow it outside the selected data dir.
  mkdir -p "${TMP_DIR}/link-target" "${TMP_DIR}/link-parent"
  ln -s "${TMP_DIR}/link-target" "${TMP_DIR}/link-parent/types"
  if assert_no_symlink_components "${TMP_DIR}/link-parent/types" 2>/dev/null; then
    die "self-test: accepted a symlinked types path"
  fi
  printf 'self-test: symlinked types ancestor rejected ok\n'
  printf 'self-test: ok (target %s, no network)\n' "${TARGET}"
}

require_local_tools() {
  command -v tar >/dev/null 2>&1 || die "tar is required"
  command -v find >/dev/null 2>&1 || die "find is required"
  command -v mktemp >/dev/null 2>&1 || die "mktemp is required"
  if ! command -v sha256sum >/dev/null 2>&1 && ! command -v shasum >/dev/null 2>&1; then
    die "sha256sum or shasum is required"
  fi
}

require_tools() {
  require_local_tools
  if ! command -v curl >/dev/null 2>&1 && ! command -v wget >/dev/null 2>&1; then
    die "curl or wget is required"
  fi
}

main() {
  local bin sums_url tmp_base_canon bin_base_canon data_base_canon
  parse_args "$@"
  if [[ "${SHOW_HELP}" -eq 1 ]]; then
    usage
    exit 0
  fi
  # Root refusal first: before mktemp scratch, directory creation, or any
  # download, so an elevated run touches nothing. Applies to --check and
  # --self-test too (only --help above is exempt).
  assert_root_install_permitted || die "refusing to run as root (set VAEL_ALLOW_ROOT=1 to override)"
  apply_defaults
  detect_target
  if [[ "${SHOW_CHECK}" -eq 1 ]]; then
    print_check
    exit 0
  fi
  if [[ "${SHOW_SELF_TEST}" -eq 1 ]]; then
    require_local_tools
    # Reject scratch overlap BEFORE creating anything: resolve the install
    # dirs print-only, then refuse when the effective TMPDIR base overlaps
    # or aliases bin_dir/data_dir (e.g. TMPDIR == XDG_BIN_HOME).
    resolve_install_dirs 0
    tmp_base_canon=$(canonical_prefix "${TMPDIR:-/tmp}") || die "cannot resolve TMPDIR"
    bin_base_canon=$(canonical_prefix "${BIN_DIR}") || die "cannot resolve bin dir"
    data_base_canon=$(canonical_prefix "${DATA_DIR}") || die "cannot resolve data dir"
    if paths_overlap "${tmp_base_canon}" "${bin_base_canon}" || paths_overlap "${tmp_base_canon}" "${data_base_canon}"; then
      die "self-test scratch overlaps install dirs (TMPDIR=${TMPDIR:-/tmp}, bin_dir=${BIN_DIR}, data_dir=${DATA_DIR}); refusing to run"
    fi
    TMP_DIR=$(mktemp -d "${TMPDIR:-/tmp}/vaeljs-install.XXXXXX") || die "mktemp failed"
    chmod 0700 "${TMP_DIR}"
    trap cleanup EXIT
    trap on_signal INT TERM
    run_self_test
    exit 0
  fi
  require_tools
  if [[ -n "${BASH_SOURCE[0]:-}" && -f "${BASH_SOURCE[0]}" ]]; then
    SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
  fi
  TMP_DIR=$(mktemp -d "${TMPDIR:-/tmp}/vaeljs-install.XXXXXX") || die "mktemp failed"
  chmod 0700 "${TMP_DIR}"
  trap cleanup EXIT
  trap on_signal INT TERM
  resolve_install_dirs 1
  resolve_version
  log "installing ${BIN} ${VERSION} (${TARGET}) into ${BIN_DIR}"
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
  printf 'license: %s\n' "${DATA_DIR}/LICENSE.md"
  if [[ "${NOTICES_INSTALLED}" -eq 1 ]]; then
    printf 'notices: %s\n' "${DATA_DIR}/THIRD_PARTY_NOTICES.md"
  fi
  print_path_hint
}

if [[ -z "${BASH_SOURCE[0]:-}" || "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi
