#!/usr/bin/env bash
# Install vjs and/or vjs-lite from GitHub Releases.
#
# Downloads are HTTPS and TLS 1.2 or newer. SHA256SUMS.txt is checked before
# extraction. Symlinks and other non-regular members are rejected before
# extract. The script never edits shell profiles.
#
#   curl -fsSL https://vaeljs.com/install.sh | bash
#   curl -fsSL https://vaeljs.com/install.sh | bash -s -- --lite
#   curl -fsSL https://vaeljs.com/install.sh | bash -s -- --all --version v0.0.0-alpha.11
#
# Archives are the universal .tar.gz assets (no zstd dependency).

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

Windows (PowerShell 5.1 or newer):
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
  local size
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
    if ! wget --https-only --secure-protocol=TLSv1_2 --timeout="${max_time}" \
      --max-redirect=5 -q -O "${dest}" "${url}"; then
      rm -f -- "${dest}"
      return 1
    fi
  else
    die "curl or wget is required"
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

detect_target() {
  local uname_s uname_m os_slug arch_slug translated
  uname_s=$(uname -s)
  uname_m=$(uname -m)
  case "${uname_s}" in
    Linux) os_slug="linux" ;;
    Darwin) os_slug="macos" ;;
    MINGW*|MSYS*|CYGWIN*|Windows_NT)
      die "Windows detected. Run this in PowerShell instead: irm https://vaeljs.com/install.ps1 | iex"
      ;;
    *)
      die "unsupported operating system. Supported: Linux, macOS. Windows: irm https://vaeljs.com/install.ps1 | iex"
      ;;
  esac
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
    if [[ "${translated}" == "1" ]]; then
      arch_slug="arm64"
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

member_size_from_verbose() {
  local line="$1"
  local token prev=""
  line="${line#"${line%%[![:space:]]*}"}"
  for token in ${line}; do
    case "${token}" in
      [0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]|Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)
        [[ "${prev}" =~ ^[0-9]+$ ]] || return 1
        printf '%s' "${prev}"
        return 0
        ;;
    esac
    prev="${token}"
  done
  return 1
}

assert_archive_members() {
  local archive="$1"
  local bin="$2"
  local list="$3"
  local entry normalized safe verbose_line trimmed mode_type size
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
    trimmed="${verbose_line#"${verbose_line%%[![:space:]]*}"}"
    mode_type="${trimmed:0:1}"
    case "${mode_type}" in
      -|d) ;;
      *)
        printf '%s\n' 'refusing archive member that is not a regular file or directory' >&2
        return 1
        ;;
    esac
    size=$(member_size_from_verbose "${trimmed}") || {
      printf '%s\n' 'refusing archive: cannot read member size' >&2
      return 1
    }
    if [[ ! "${size}" =~ ^[0-9]+$ ]] || [[ ${#size} -gt 12 ]] || [[ "${size}" -gt ${MAX_EXTRACTED_BYTES} ]]; then
      printf '%s\n' 'archive member exceeds the size limit' >&2
      return 1
    fi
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
  local archive_name="${bin}-${VERSION}-${TARGET}.tar.gz"
  local archive_path="${TMP_DIR}/${archive_name}"
  local extract_dir="${TMP_DIR}/extract-${bin}"
  local list="${TMP_DIR}/list-${bin}.txt"
  local expected src exe dest_types
  local url="${RELEASE_BASE}/${VERSION}/${archive_name}"

  log "downloading ${archive_name}"
  download "${url}" "${archive_path}" "${MAX_ARCHIVE_BYTES}" 300 || die "failed to download ${archive_name}"
  expected=$(lookup_hash "${TMP_DIR}/SHA256SUMS.txt" "${archive_name}") || die "checksum entry rejected for ${archive_name}"
  verify_sha256 "${archive_path}" "${expected}" || die "refusing to extract ${archive_name}"
  clear_quarantine "${archive_path}"
  assert_archive_members "${archive_path}" "${bin}" "${list}" || die "refusing to extract ${archive_name}"
  extract_archive "${archive_path}" "${extract_dir}" || die "failed to extract ${archive_name}"
  reject_symlinks "${extract_dir}" || die "refusing to install ${archive_name}"
  assert_extracted_bytes "${extract_dir}" || die "refusing to install ${archive_name}"

  src="${extract_dir}/${bin}"
  [[ -f "${src}" && ! -L "${src}" && -s "${src}" ]] || die "archive binary is not a regular file: ${bin}"
  assert_inside "${extract_dir}" "${src}" || die "binary path escapes the extract directory"
  [[ -f "${extract_dir}/LICENSE.md" && ! -L "${extract_dir}/LICENSE.md" ]] || die "LICENSE.md is missing"
  [[ -d "${extract_dir}/types" && ! -L "${extract_dir}/types" ]] || die "types/ is missing"

  mkdir -p -- "${INSTALL_DIR}/bin" "${INSTALL_DIR}/types"
  exe="${INSTALL_DIR}/bin/${bin}"
  atomic_install "${src}" "${exe}" 0755 || die "failed to install ${exe}"
  clear_quarantine "${exe}"
  [[ -f "${exe}" && ! -L "${exe}" && -x "${exe}" ]] || die "installed binary is not executable: ${exe}"

  dest_types="${INSTALL_DIR}/types/${bin}"
  install_types "${extract_dir}/types" "${dest_types}" || die "failed to install types for ${bin}"
  atomic_install "${extract_dir}/LICENSE.md" "${INSTALL_DIR}/LICENSE.md" 0644 || die "failed to install LICENSE.md"
}

smoke_check() {
  local bin="$1"
  local exe="${INSTALL_DIR}/bin/${bin}"
  local out bare
  [[ -f "${exe}" && ! -L "${exe}" && -x "${exe}" ]] || die "installed binary is missing: ${exe}"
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
  if on_path "${bin_dir}"; then
    return 0
  fi
  if [[ "${NO_MODIFY_PATH}" -eq 1 ]]; then
    log "${bin_dir} is not on PATH (--no-modify-path; shell profiles were not modified)"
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
