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
flavor = os.environ.get("WGET_FLAVOR", "wget1")
written = 0

def finish(code):
    with open(count_path, "w") as handle:
        handle.write(str(written))
    os._exit(code)

# install.sh probes --no-config support with `wget --no-config --version`.
if "--version" in sys.argv:
    if flavor == "wget2":
        sys.stdout.write("GNU Wget2 2.3.0 (mock)\n")
    else:
        sys.stdout.write("GNU Wget 1.24.5 (mock)\n")
    os._exit(0)

# Header (spider) phase of the manual redirect loop. Both REAL formats:
# - wget1: GNU Wget 1.x --server-response records carry TWO leading spaces
#   ("  HTTP/1.1 200 OK", "  Location: ...") on stderr.
# - wget2: Wget2 2.x prints ":status: 302", lowercase "location: ...",
#   and an "HTTP response 302  [url]" trailer, on stdout.
if "--spider" in sys.argv:
    def emit(code, loc=None, header=None):
        if flavor == "wget2":
            out = ":status: %d\r\n" % code
            if loc:
                out += "%s: %s\r\n" % (header or "location", loc)
            out += "\r\nHTTP response %d  [%s]\r\n" % (code, url)
            sys.stdout.write(out)
        else:
            reason = "Found" if code == 302 else "OK"
            out = "  HTTP/1.1 %d %s\r\n" % (code, reason)
            if loc:
                out += "  %s: %s\r\n" % (header or "Location", loc)
            out += "\r\n"
            sys.stderr.write(out)
    base = "https://github.com/vaelworks/vaeljs/releases/download/v0.0.0-alpha.11"
    # NB: check redir-https before redir-http ("redir-https" contains it).
    if "redir-mixedcase" in url:
        # Header names are case-insensitive: LOCATION:/LoCaTiOn: must be
        # recognised exactly like Location:/location:.
        emit(302, base + "/payload-small", header="LOCATION" if flavor != "wget2" else "LoCaTiOn")
    elif "redir-https" in url:
        emit(302, base + "/payload-small")
    elif "redir-http" in url:
        emit(302, "http://insecure.example/payload")
    elif "redir-abs-path" in url:
        emit(302, "/vaelworks/vaeljs/releases/download/v0.0.0-alpha.11/payload-small")
    elif "redir-bare-rel" in url:
        emit(302, "payload-small")
    else:
        emit(200)
    sys.stdout.flush()
    sys.stderr.flush()
    os._exit(0)

# A body fetch for the downgrade target must never happen; leave a marker.
if "insecure.example" in url:
    marker = os.environ.get("WGET_MARKER", "")
    if marker:
        with open(marker, "w") as handle:
            handle.write("body-fetched\n")
    sys.stdout.buffer.write(b"evil-payload\n")
    sys.stdout.buffer.flush()
    written = 13
    finish(0)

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
for tool in wc tr rm head sed; do
  ln -s "$(command -v "${tool}")" "${wget_bin}/${tool}"
done

run_wget_case() {
  local url="$1"
  local max_bytes="$2"
  local expect="$3"
  local flavor="${4:-wget1}"
  local dest="${TMP}/wget-dest"
  local bytes="${TMP}/wget-bytes"
  local rc=0
  local written=0
  rm -f -- "${dest}" "${bytes}"
  (
    export WGET_FLAVOR="${flavor}"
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

if ! run_wget_case "https://github.com/vaelworks/vaeljs/releases/download/v0.0.0-alpha.11/payload-small" 1024 ok wget1; then
  fail "wget1 indented small harness failed"
fi
if ! run_wget_case "https://github.com/vaelworks/vaeljs/releases/download/v0.0.0-alpha.11/payload-small" 1024 ok wget2; then
  fail "wget2 small harness failed"
fi
if ! run_wget_case "https://github.com/vaelworks/vaeljs/releases/download/v0.0.0-alpha.11/payload-exact" 1024 ok wget1; then
  fail "wget exact harness failed"
fi
if ! run_wget_case "https://github.com/vaelworks/vaeljs/releases/download/v0.0.0-alpha.11/payload-huge" 1024 reject wget1; then
  fail "wget huge harness failed"
fi

# Manual redirect loop: HTTPS -> HTTP downgrade must be rejected before any
# body fetch; HTTPS and relative redirects are followed (bounded hops).
run_wget_redirect_case() {
  local url="$1"
  local expect="$2"
  local flavor="${3:-wget1}"
  local dest="${TMP}/wget-redir-dest"
  local bytes="${TMP}/wget-redir-bytes"
  local marker="${TMP}/wget-redir-marker"
  rm -f -- "${dest}" "${bytes}" "${marker}"
  (
    export WGET_FLAVOR="${flavor}"
    export WGET_BYTES_FILE="${bytes}"
    export WGET_MARKER="${marker}"
    export PATH="${wget_bin}"
    hash -r
    if download "${url}" "${dest}" 1024 5; then
      printf '0\n' > "${TMP}/wget-redir-rc"
    else
      printf '1\n' > "${TMP}/wget-redir-rc"
    fi
  ) || {
    fail "wget redirect case harness failed"
    return 0
  }
  local rc
  rc=$(tr -d '[:space:]' < "${TMP}/wget-redir-rc")
  if [[ "${expect}" == "ok" ]]; then
    if [[ "${rc}" -ne 0 || ! -f "${dest}" ]]; then
      fail "wget redirect (${url}) was rejected but should succeed"
    else
      ok "wget https redirect followed to a valid payload"
    fi
  else
    if [[ "${rc}" -eq 0 || -f "${dest}" || -e "${marker}" ]]; then
      fail "wget HTTPS->HTTP redirect was not rejected before body fetch (rc=${rc}, marker=$(test -e "${marker}" && echo present || echo absent))"
    else
      ok "wget HTTPS->HTTP redirect rejected before body fetch"
    fi
  fi
}

# Both real header flavours x absolute-https / absolute-path / bare-relative
# redirects succeed (bounded hops); the HTTP downgrade is rejected before
# any body fetch in both flavours.
for wget_flavor in wget1 wget2; do
  if ! run_wget_redirect_case "https://github.com/vaelworks/vaeljs/releases/download/v0.0.0-alpha.11/redir-http" reject "${wget_flavor}"; then
    fail "wget ${wget_flavor} redir-http harness failed"
  fi
  if ! run_wget_redirect_case "https://github.com/vaelworks/vaeljs/releases/download/v0.0.0-alpha.11/redir-https" ok "${wget_flavor}"; then
    fail "wget ${wget_flavor} redir-https harness failed"
  fi
  if ! run_wget_redirect_case "https://github.com/vaelworks/vaeljs/releases/download/v0.0.0-alpha.11/redir-abs-path" ok "${wget_flavor}"; then
    fail "wget ${wget_flavor} redir-abs-path harness failed"
  fi
  if ! run_wget_redirect_case "https://github.com/vaelworks/vaeljs/releases/download/v0.0.0-alpha.11/redir-bare-rel" ok "${wget_flavor}"; then
    fail "wget ${wget_flavor} redir-bare-rel harness failed"
  fi
  if ! run_wget_redirect_case "https://github.com/vaelworks/vaeljs/releases/download/v0.0.0-alpha.11/redir-mixedcase" ok "${wget_flavor}"; then
    fail "wget ${wget_flavor} redir-mixedcase (LOCATION:) harness failed"
  fi
done
# Direct unit checks of the origin/base extraction (no duplicated host).
if [[ "$(resolve_https_redirect 'https://github.com/a/b/file' 'rel')" == "https://github.com/a/b/rel" ]] && [[ "$(resolve_https_redirect 'https://example.com:8443/a/file' '/x')" == "https://example.com:8443/x" ]] && [[ "$(resolve_https_redirect 'https://host/file' 'rel')" == "https://host/rel" ]]; then
  ok "install.sh resolve_https_redirect origin+base_dir without hostname duplication"
else
  fail "install.sh resolve_https_redirect origin/base extraction wrong"
fi
# RFC 3986 reference kinds: ?query replaces the current query (fragment
# dropped), #frag replaces only the fragment (query retained), an
# origin-only current URL with ?query must not leak that query into the
# computed origin, and //host/path is a network-path reference.
if [[ "$(resolve_https_redirect 'https://github.com/a/b/file?old=1#frag' '?new=2')" == "https://github.com/a/b/file?new=2" ]] \
  && [[ "$(resolve_https_redirect 'https://github.com/a/b/file?old=1#frag' '#new')" == "https://github.com/a/b/file?old=1#new" ]] \
  && [[ "$(resolve_https_redirect 'https://example.com?old=1' '/x')" == "https://example.com/x" ]] \
  && [[ "$(resolve_https_redirect 'https://example.com?old=1' 'rel')" == "https://example.com/rel" ]] \
  && [[ "$(resolve_https_redirect 'https://example.com?old=1' '?new=2')" == "https://example.com?new=2" ]] \
  && [[ "$(resolve_https_redirect 'https://example.com#old' 'rel')" == "https://example.com/rel" ]] \
  && [[ "$(resolve_https_redirect 'https://github.com/a/b/file' '//cdn.example.com/x')" == "https://cdn.example.com/x" ]] \
  && [[ "$(resolve_https_redirect 'https://example.com:8443/a/file?o=1' '?n=2')" == "https://example.com:8443/a/file?n=2" ]]; then
  ok "install.sh resolve_https_redirect handles ?query/#frag/origin-only-?query//host references"
else
  fail "install.sh resolve_https_redirect ?query/#frag/origin-only handling wrong"
fi
# Non-HTTPS results are always rejected, including scheme-relative tricks
# that drifted and bare scheme references.
if resolve_https_redirect 'https://github.com/a/b/file' 'http://insecure.example/x' >/dev/null 2>&1; then
  fail "install.sh resolve_https_redirect accepted an http Location"
else
  ok "install.sh resolve_https_redirect rejects non-https Location"
fi
# Optional real-wget smoke (network + real GNU Wget/Wget2 on PATH): opt-in
# via VAEL_WGET_REAL_SMOKE=1 so the default guard lane stays offline. The
# mock flavours above mirror the recorded real Wget 1.x (two-space indented)
# and real Wget2 2.3.0 (":status:"/"location:"/"HTTP response") wire formats.
if [[ "${VAEL_WGET_REAL_SMOKE:-}" == "1" ]] && command -v wget >/dev/null 2>&1; then
  if wget_manual_download "https://vaeljs.com/latest.txt" "${TMP}/wget-real-latest.txt" 1024 30 && [[ -s "${TMP}/wget-real-latest.txt" ]]; then
    ok "real wget ($(wget --version 2>/dev/null | head -n 1)) downloaded latest.txt via manual loop"
  else
    fail "real wget smoke download of latest.txt failed"
  fi
  if wget_manual_download "https://github.com/vaelworks/vaeljs/releases/download/v0.0.0-alpha.18/SHA256SUMS.txt" "${TMP}/wget-real-sums.txt" 1048576 30 && [[ -s "${TMP}/wget-real-sums.txt" ]]; then
    ok "real wget followed https 302 to release asset via manual loop"
  else
    fail "real wget smoke 302 download failed"
  fi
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
  # Legacy <= alpha.18 --check: glibc prints the actual legacy archive and
  # note; musl refuses (legacy archives are glibc-only).
  legacy_glibc_out=$(
    unset XDG_BIN_HOME XDG_DATA_HOME VAEL_INSTALL_DIR
    ARCH=amd64 VAEL_LIBC=glibc VAEL_VERSION=v0.0.0-alpha.18 bash "${INSTALL_SH}" --check 2>/dev/null
  ) && legacy_glibc_rc=0 || legacy_glibc_rc=$?
  if [[ "${legacy_glibc_rc}" -eq 0 ]] && grep -q 'archive: vjs-v0.0.0-alpha.18-linux-amd64.tar.gz' <<<"${legacy_glibc_out}" && grep -q 'legacy glibc naming' <<<"${legacy_glibc_out}"; then
    ok "install.sh --check alpha.18 glibc prints legacy archive + note"
  else
    fail "install.sh --check alpha.18 glibc unexpected (rc=${legacy_glibc_rc}): ${legacy_glibc_out}"
  fi
  legacy_musl_out=$(
    unset XDG_BIN_HOME XDG_DATA_HOME VAEL_INSTALL_DIR
    ARCH=amd64 VAEL_LIBC=musl VAEL_VERSION=v0.0.0-alpha.18 bash "${INSTALL_SH}" --check 2>&1
  ) && legacy_musl_rc=0 || legacy_musl_rc=$?
  if [[ "${legacy_musl_rc}" -ne 0 ]] && grep -q 'archive: vjs-v0.0.0-alpha.18-linux-amd64.tar.gz' <<<"${legacy_musl_out}" && grep -q 'musl binaries require v0.0.0-alpha.19 or later' <<<"${legacy_musl_out}"; then
    ok "install.sh --check alpha.18 musl refuses with alpha.19 guidance"
  else
    fail "install.sh --check alpha.18 musl not refused cleanly (rc=${legacy_musl_rc}): ${legacy_musl_out}"
  fi
  # Canonical legacy predicate: octal-safe and overflow-free.
  if version_uses_legacy_linux_slug "v0.0.0-alpha.018" && version_uses_legacy_linux_slug "v0.0.0-alpha.0" && ! version_uses_legacy_linux_slug "v0.0.0-alpha.099" && ! version_uses_legacy_linux_slug "v0.0.0-alpha.99999999999999999999999"; then
    ok "install.sh legacy predicate octal-safe + overflow-free"
  else
    fail "install.sh legacy predicate canonicalisation failed"
  fi
  # Manifest-validity primitives the musl-safe fallback relies on: absent
  # (0) vs duplicate vs malformed are distinguished.
  printf '%s  %s\n' "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" "vjs-v0.0.0-alpha.18-linux-amd64.tar.gz" > "${TMP}/sums-test.txt"
  printf '%s  %s\n' "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" "vjs-v0.0.0-alpha.18-linux-amd64.tar.gz" >> "${TMP}/sums-test.txt"
  if [[ "$(lookup_hash_count "${TMP}/sums-test.txt" 'vjs-v0.0.0-alpha.18-linux-amd64-glibc.tar.gz')" == "0" ]] && [[ "$(lookup_hash_count "${TMP}/sums-test.txt" 'vjs-v0.0.0-alpha.18-linux-amd64.tar.gz')" == "2" ]]; then
    ok "install.sh lookup_hash_count distinguishes absent (0) vs duplicate (2)"
  else
    fail "install.sh lookup_hash_count absent/duplicate mismatch"
  fi
  if lookup_hash "${TMP}/sums-test.txt" 'vjs-v0.0.0-alpha.18-linux-amd64.tar.gz' >/dev/null 2>&1; then
    fail "install.sh lookup_hash accepted a duplicate entry"
  else
    ok "install.sh lookup_hash rejects duplicate entries"
  fi
  printf 'not-a-checksum-line\n' >> "${TMP}/sums-test.txt"
  if lookup_hash_count "${TMP}/sums-test.txt" 'vjs-v0.0.0-alpha.18-linux-amd64.tar.gz' >/dev/null 2>&1; then
    fail "install.sh lookup_hash_count accepted a malformed manifest"
  else
    ok "install.sh lookup_hash_count rejects malformed manifests"
  fi
  # Symlinked data_dir/types rejection (install_types must not rm/cp through it).
  mkdir -p "${TMP}/link-target" "${TMP}/link-src/types"
  printf 'types\n' > "${TMP}/link-src/types/index.d.ts"
  ln -s "${TMP}/link-target" "${TMP}/types-link"
  if assert_no_symlink_components "${TMP}/types-link" >/dev/null 2>&1; then
    fail "install.sh accepted a symlinked types path component"
  else
    ok "install.sh rejects symlinked types path component"
  fi
  if install_types "${TMP}/link-src/types" "${TMP}/types-link/vjs" >/dev/null 2>&1; then
    fail "install.sh install_types followed a symlinked types parent"
  else
    ok "install.sh install_types refuses symlinked types parent"
  fi
  # Scratch-overlap rejection: TMPDIR == XDG_BIN_HOME (and via a symlink
  # alias) must fail the self-test cleanly before creating scratch there.
  overlap_bin="${TMP}/overlap-bin"
  mkdir -p "${overlap_bin}"
  if TMPDIR="${overlap_bin}" XDG_BIN_HOME="${overlap_bin}" bash "${INSTALL_SH}" --self-test >"${TMP}/overlap.out" 2>&1; then
    fail "install.sh --self-test accepted TMPDIR inside XDG_BIN_HOME"
  elif grep -q 'scratch overlaps install dirs' "${TMP}/overlap.out" && [[ -z "$(find "${overlap_bin}" -mindepth 1 -print -quit)" ]]; then
    ok "install.sh --self-test rejects TMPDIR==XDG_BIN_HOME scratch overlap cleanly"
  else
    fail "install.sh --self-test overlap rejection was not clean: $(cat "${TMP}/overlap.out")"
  fi
  ln -s "${overlap_bin}" "${TMP}/overlap-alias"
  if TMPDIR="${TMP}/overlap-alias" XDG_BIN_HOME="${overlap_bin}" bash "${INSTALL_SH}" --self-test >"${TMP}/overlap2.out" 2>&1; then
    fail "install.sh --self-test accepted TMPDIR aliasing XDG_BIN_HOME"
  elif grep -q 'scratch overlaps install dirs' "${TMP}/overlap2.out"; then
    ok "install.sh --self-test rejects TMPDIR symlinked onto XDG_BIN_HOME"
  else
    fail "install.sh --self-test alias overlap rejection was not clean: $(cat "${TMP}/overlap2.out")"
  fi
  # Root refusal: install.sh reads Bash ${EUID} directly (no external
  # `id` on PATH to fail or spoof) and fails closed when EUID is unset or
  # non-numeric. Simulated uid 0 uses a user namespace (unshare -r yields
  # a real EUID=0): install.sh must refuse before touching any destination
  # directory (the XDG bin dir must not be created), unless
  # VAEL_ALLOW_ROOT=1 (or legacy VAEL_ALLOW_ROOT_INSTALL=1) is set.
  root_dest="${TMP}/root-dest"
  if grep -q 'id -u' "${INSTALL_SH}"; then
    fail "install.sh root check still shells out to external id -u"
  elif grep -q 'EUID' "${INSTALL_SH}"; then
    ok "install.sh root check uses Bash EUID directly (no external id)"
  else
    fail "install.sh root check does not reference EUID"
  fi
  # Fail-closed branch: evaluate the exact production function with the
  # EUID source swapped for a non-numeric sentinel; it must refuse even
  # though the sentinel is not "0".
  sed -n '/^assert_root_install_permitted() {/,/^}/p' "${INSTALL_SH}" | sed 's/\${EUID:-}/${VAEL_TEST_UID:-}/' > "${TMP}/root-failclosed.sh"
  printf '\nassert_root_install_permitted\n' >> "${TMP}/root-failclosed.sh"
  if VAEL_TEST_UID='not-a-uid' bash "${TMP}/root-failclosed.sh" >/dev/null 2>&1; then
    fail "install.sh root check accepted a non-numeric EUID (must fail closed)"
  else
    ok "install.sh root check fails closed on non-numeric EUID"
  fi
  if command -v unshare >/dev/null 2>&1 && unshare -r bash -c '[[ "${EUID}" == "0" ]]' >/dev/null 2>&1; then
    if XDG_BIN_HOME="${root_dest}" unshare -r bash "${INSTALL_SH}" --check >"${TMP}/root.out" 2>&1; then
      fail "install.sh --check accepted a root (EUID=0) run"
    elif grep -q 'refusing to run install.sh as root' "${TMP}/root.out" && [[ ! -e "${root_dest}" ]]; then
      ok "install.sh refuses root by default before touching destination dirs"
    else
      fail "install.sh root refusal was not clean: $(cat "${TMP}/root.out")"
    fi
    if VAEL_ALLOW_ROOT=1 XDG_BIN_HOME="${root_dest}" unshare -r bash "${INSTALL_SH}" --check >"${TMP}/root2.out" 2>&1 && grep -q 'bin_dir: ' "${TMP}/root2.out"; then
      ok "install.sh root run allowed with VAEL_ALLOW_ROOT=1"
    else
      fail "install.sh root run allowed with VAEL_ALLOW_ROOT=1 --check failed: $(cat "${TMP}/root2.out")"
    fi
    if VAEL_ALLOW_ROOT_INSTALL=1 XDG_BIN_HOME="${root_dest}" unshare -r bash "${INSTALL_SH}" --check >"${TMP}/root3.out" 2>&1 && grep -q 'bin_dir: ' "${TMP}/root3.out"; then
      ok "install.sh root run allowed with legacy VAEL_ALLOW_ROOT_INSTALL=1"
    else
      fail "install.sh root run allowed with legacy VAEL_ALLOW_ROOT_INSTALL=1 --check failed: $(cat "${TMP}/root3.out")"
    fi
  else
    ok "install.sh root EUID=0 behaviour not exercised (unshare user namespaces unavailable); EUID statics + fail-closed branch above cover the check"
  fi
  if bash "${INSTALL_SH}" --check >/dev/null 2>&1; then
    ok "install.sh non-root --check unaffected by root guard"
  else
    fail "install.sh non-root --check failed"
  fi
  # Transport hardening statics: curl -q first + proto-redir, wget manual loop.
  if grep -q 'curl -q -fsSL' "${INSTALL_SH}" && grep -q -- "--proto-redir '=https'" "${INSTALL_SH}" && grep -q -- '--max-redirect=0' "${INSTALL_SH}" && grep -q 'resolve_https_redirect' "${INSTALL_SH}" && grep -q -- '--no-config' "${INSTALL_SH}" && grep -q 'VAEL_ALLOW_ROOT' "${INSTALL_SH}"; then
    ok "install.sh curl -q/proto-redir + wget manual https redirect loop present"
  else
    fail "install.sh transport hardening markers missing"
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

try {
  Add-Type -AssemblyName System.IO.Compression
  $zipRoot = Join-Path ([IO.Path]::GetTempPath()) ('vael-zipcap-' + [guid]::NewGuid().ToString('n'))
  New-Item -ItemType Directory -Path $zipRoot | Out-Null
  $zipPath = Join-Path $zipRoot 'oversized.zip'
  $zipStream = [IO.File]::Create($zipPath)
  $archive = New-Object System.IO.Compression.ZipArchive($zipStream, [System.IO.Compression.ZipArchiveMode]::Create)
  try {
    foreach ($pair in @(@('vjs.exe', 64), @('LICENSE.md', 4), @('types/index.d.ts', 4))) {
      $entry = $archive.CreateEntry($pair[0])
      $writer = New-Object IO.StreamWriter($entry.Open())
      try { $writer.Write(('x' * [int]$pair[1])) } finally { $writer.Dispose() }
    }
  } finally {
    $archive.Dispose()
    $zipStream.Dispose()
  }
  $zipExtract = Join-Path $zipRoot 'extract'
  $savedZipCap = $MaxExtractedBytes
  try {
    $MaxExtractedBytes = 16
    $zipThrew = $false
    try { Expand-VerifiedZip -ArchivePath $zipPath -ExtractDir $zipExtract -BinName 'vjs' } catch { $zipThrew = $true }
    Assert-True $zipThrew "install.ps1 zip declared-size cap rejects before writing payload"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $zipExtract 'vjs.exe'))) "install.ps1 oversized zip wrote no payload file"
  } finally {
    $MaxExtractedBytes = $savedZipCap
    Remove-Item -LiteralPath $zipRoot -Recurse -Force
  }
} catch {
  if ($_.Exception.Message -match 'FAIL:') { throw }
  throw "FAIL: install.ps1 zip cap harness failed: $($_.Exception.Message)"
}

# ZIP preflight: duplicate destinations and file/directory collisions are
# rejected BEFORE any payload file is written; a well-formed zip (including
# an explicit types/ dir entry after types/index.d.ts) still extracts.
function New-TestZip {
  param([string]$ZipPath, [string[]]$Names)
  $zipStream = [IO.File]::Create($ZipPath)
  $archive = New-Object System.IO.Compression.ZipArchive($zipStream, [System.IO.Compression.ZipArchiveMode]::Create)
  try {
    foreach ($entryName in $Names) {
      $entry = $archive.CreateEntry($entryName)
      if (-not $entryName.EndsWith('/')) {
        $writer = New-Object IO.StreamWriter($entry.Open())
        try { $writer.Write('x') } finally { $writer.Dispose() }
      }
    }
  } finally {
    $archive.Dispose()
    $zipStream.Dispose()
  }
}
function Assert-ZipRejected {
  param([string]$Label, [string[]]$Names)
  $zipRoot = Join-Path ([IO.Path]::GetTempPath()) ('vael-zipdup-' + [guid]::NewGuid().ToString('n'))
  New-Item -ItemType Directory -Path $zipRoot | Out-Null
  try {
    $zipPath = Join-Path $zipRoot 'bad.zip'
    New-TestZip -ZipPath $zipPath -Names $Names
    $zipExtract = Join-Path $zipRoot 'extract'
    $zipThrew = $false
    try { Expand-VerifiedZip -ArchivePath $zipPath -ExtractDir $zipExtract -BinName 'vjs' } catch { $zipThrew = $true }
    Assert-True $zipThrew "install.ps1 zip preflight rejects $Label"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $zipExtract 'vjs.exe'))) "install.ps1 zip preflight for $Label wrote no payload file"
  } finally {
    Remove-Item -LiteralPath $zipRoot -Recurse -Force
  }
}
try {
  Assert-ZipRejected -Label 'duplicate file destination' -Names @('vjs.exe', 'vjs.exe', 'LICENSE.md', 'types/index.d.ts')
  Assert-ZipRejected -Label 'file used as parent directory' -Names @('vjs.exe', 'LICENSE.md', 'types/index.d.ts', 'types/index.d.ts/child')
  Assert-ZipRejected -Label 'file that is an ancestor of an earlier entry' -Names @('vjs.exe', 'LICENSE.md', 'types/index.d.ts/child', 'types/index.d.ts')
  $zipOkRoot = Join-Path ([IO.Path]::GetTempPath()) ('vael-zipok-' + [guid]::NewGuid().ToString('n'))
  New-Item -ItemType Directory -Path $zipOkRoot | Out-Null
  try {
    $zipPath = Join-Path $zipOkRoot 'ok.zip'
    New-TestZip -ZipPath $zipPath -Names @('vjs.exe', 'LICENSE.md', 'types/index.d.ts', 'types/')
    $zipExtract = Join-Path $zipOkRoot 'extract'
    Expand-VerifiedZip -ArchivePath $zipPath -ExtractDir $zipExtract -BinName 'vjs'
    Assert-True (Test-Path -LiteralPath (Join-Path $zipExtract 'vjs.exe')) "install.ps1 zip with explicit dir entry after file still extracts"
  } finally {
    Remove-Item -LiteralPath $zipOkRoot -Recurse -Force
  }
  # Case-distinct destinations (types/Foo.d.ts vs types/foo.d.ts) must NOT
  # collide on case-sensitive Unix filesystems — PowerShell @{} keys are
  # case-insensitive everywhere, so the production dictionaries must carry
  # the platform comparer (Ordinal on Unix). On Windows they DO collide.
  if (Test-OnWindows) {
    Assert-ZipRejected -Label 'case-distinct destinations on case-insensitive Windows' -Names @('vjs.exe', 'LICENSE.md', 'types/Foo.d.ts', 'types/foo.d.ts')
  } else {
    $zipCaseRoot = Join-Path ([IO.Path]::GetTempPath()) ('vael-zipcase-' + [guid]::NewGuid().ToString('n'))
    New-Item -ItemType Directory -Path $zipCaseRoot | Out-Null
    try {
      $zipPath = Join-Path $zipCaseRoot 'case.zip'
      New-TestZip -ZipPath $zipPath -Names @('vjs.exe', 'LICENSE.md', 'types/Foo.d.ts', 'types/foo.d.ts')
      $zipExtract = Join-Path $zipCaseRoot 'extract'
      Expand-VerifiedZip -ArchivePath $zipPath -ExtractDir $zipExtract -BinName 'vjs'
      Assert-True (Test-Path -LiteralPath (Join-Path $zipExtract 'types/Foo.d.ts')) "install.ps1 zip case-distinct types/Foo.d.ts extracts on Unix"
      Assert-True (Test-Path -LiteralPath (Join-Path $zipExtract 'types/foo.d.ts')) "install.ps1 zip case-distinct types/foo.d.ts does not collide on Unix"
    } finally {
      Remove-Item -LiteralPath $zipCaseRoot -Recurse -Force
    }
  }
} catch {
  if ($_.Exception.Message -match 'FAIL:') { throw }
  throw "FAIL: install.ps1 zip duplicate/collision harness failed: $($_.Exception.Message)"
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
Assert-True (Test-LegacyLinuxSlugTag 'v0.0.0-alpha.018') "install.ps1 legacy predicate octal-safe alpha.018"
Assert-True (-not (Test-LegacyLinuxSlugTag 'v0.0.0-alpha.099')) "install.ps1 legacy predicate alpha.099 not legacy"
Assert-True (-not (Test-LegacyLinuxSlugTag 'v0.0.0-alpha.99999999999999999999999')) "install.ps1 legacy predicate overflow-free oversized suffix"

# Production checksum verifier: matching passes, wrong checksum rejected.
$csPayload = Join-Path ([IO.Path]::GetTempPath()) ('vael-cs-' + [guid]::NewGuid().ToString('n'))
[IO.File]::WriteAllText($csPayload, "payload`n")
try {
  $csHash = (Get-FileHash -LiteralPath $csPayload -Algorithm SHA256).Hash.ToLowerInvariant()
  Assert-ExpectedChecksum -Path $csPayload -Expected $csHash -Label 'guard-payload'
  Write-Output 'ok: install.ps1 Assert-ExpectedChecksum accepts matching checksum'
  $csThrew = $false
  try { Assert-ExpectedChecksum -Path $csPayload -Expected ('0' * 64) -Label 'guard-payload' } catch { $csThrew = $true }
  Assert-True $csThrew "install.ps1 Assert-ExpectedChecksum rejects wrong checksum"
  # Manifest validity primitives: absent vs duplicate vs malformed.
  $csSums = Join-Path ([IO.Path]::GetTempPath()) ('vael-sums-' + [guid]::NewGuid().ToString('n'))
  [IO.File]::WriteAllText($csSums, ("$csHash  vjs-v0.0.0-alpha.18-linux-amd64.tar.gz`n$csHash  vjs-v0.0.0-alpha.18-linux-amd64.tar.gz`n"))
  Assert-True ((Get-HashEntryCount -SumsPath $csSums -ArchiveName 'vjs-v0.0.0-alpha.18-linux-amd64-glibc.tar.gz') -eq 0) "install.ps1 Get-HashEntryCount absent is 0"
  Assert-True ((Get-HashEntryCount -SumsPath $csSums -ArchiveName 'vjs-v0.0.0-alpha.18-linux-amd64.tar.gz') -eq 2) "install.ps1 Get-HashEntryCount duplicate is 2"
  $dupThrew = $false
  try { Get-ExpectedHash -SumsPath $csSums -ArchiveName 'vjs-v0.0.0-alpha.18-linux-amd64.tar.gz' | Out-Null } catch { $dupThrew = $true }
  Assert-True $dupThrew "install.ps1 Get-ExpectedHash rejects duplicates"
  [IO.File]::AppendAllText($csSums, "not-a-checksum-line`n")
  $malThrew = $false
  try { Get-HashEntryCount -SumsPath $csSums -ArchiveName 'vjs-v0.0.0-alpha.18-linux-amd64.tar.gz' | Out-Null } catch { $malThrew = $true }
  Assert-True $malThrew "install.ps1 manifest parser rejects malformed lines"
  Remove-Item -LiteralPath $csSums -Force
} finally {
  if (Test-Path -LiteralPath $csPayload) { Remove-Item -LiteralPath $csPayload -Force }
}

# Redirect resolution: https only, relative references against the origin.
$redirBase = [Uri]'https://github.com/vaelworks/vaeljs/releases/download/v1/file.tar.gz'
Assert-True ((Resolve-HttpsRedirect -Current $redirBase -Location 'https://objects.example.com/file.tar.gz').AbsoluteUri -eq 'https://objects.example.com/file.tar.gz') "install.ps1 redirect accepts absolute https"
$redirThrew = $false
try { Resolve-HttpsRedirect -Current $redirBase -Location 'http://insecure.example/file.tar.gz' | Out-Null } catch { $redirThrew = $true }
Assert-True $redirThrew "install.ps1 redirect rejects https->http downgrade"
Assert-True ((Resolve-HttpsRedirect -Current $redirBase -Location '/other/file.tar.gz').AbsoluteUri -eq 'https://github.com/other/file.tar.gz') "install.ps1 redirect resolves absolute-path relative reference"
Assert-True ((Resolve-HttpsRedirect -Current $redirBase -Location 'other.tar.gz').AbsoluteUri -eq 'https://github.com/vaelworks/vaeljs/releases/download/v1/other.tar.gz') "install.ps1 redirect resolves relative reference"

# Unix PATH hint quoting: single-quote data, shell-active chars stay inert.
$evilPath = '/tmp/$(touch /tmp/pwned)/o''clock/bin'
$quotedEvil = ConvertTo-ShSingleQuoted -Value $evilPath
$expectedQuoted = "'" + $evilPath.Replace("'", "'\''") + "'"
Assert-True ($quotedEvil -eq $expectedQuoted) "install.ps1 sh single-quote escaping neutralises shell-active path"

# Windows PATH representability: ';', '%' and control chars refused.
Assert-True (-not (Test-PathEntryRepresentable -Entry 'C:\a;b\bin')) "install.ps1 PATH guard rejects semicolon"
Assert-True (-not (Test-PathEntryRepresentable -Entry 'C:\%FOO%\bin')) "install.ps1 PATH guard rejects percent"
Assert-True (-not (Test-PathEntryRepresentable -Entry ("C:\bin`n"))) "install.ps1 PATH guard rejects control characters"
Assert-True (Test-PathEntryRepresentable -Entry 'C:\Users\dev\.local\bin') "install.ps1 PATH guard accepts plain path"
$pathGuardThrew = $false
try { Add-UserPathEntry -Entry 'C:\a;b\bin' } catch { $pathGuardThrew = $true }
Assert-True $pathGuardThrew "install.ps1 Add-UserPathEntry refuses semicolon entry before writing"

# Scratch-overlap refusal (TMPDIR/TEMP pointing at the bin dir).
$overlapScratchRoot = Join-Path ([IO.Path]::GetTempPath()) ('vael-overlap-bin-' + [guid]::NewGuid().ToString('n'))
$savedOverlapXdg = $env:XDG_BIN_HOME
try {
  $env:XDG_BIN_HOME = $overlapScratchRoot
  $overlapThrew = $false
  try { Assert-ScratchOutsideInstallDirs -ScratchRoot $overlapScratchRoot } catch { $overlapThrew = $true }
  Assert-True $overlapThrew "install.ps1 scratch overlap with bin dir rejected"
} finally {
  $env:XDG_BIN_HOME = $savedOverlapXdg
}

# Physical-path overlap: a symlinked scratch alias of the bin dir (and vice
# versa) must be rejected just like the exact-path case above. GetFullPath
# alone is lexical and would miss the alias.
$aliasRealBin = Join-Path ([IO.Path]::GetTempPath()) ('vael-alias-real-' + [guid]::NewGuid().ToString('n'))
New-Item -ItemType Directory -Path $aliasRealBin | Out-Null
$aliasLink = Join-Path ([IO.Path]::GetTempPath()) ('vael-alias-link-' + [guid]::NewGuid().ToString('n'))
try {
  New-Item -ItemType SymbolicLink -Path $aliasLink -Target $aliasRealBin | Out-Null
  Assert-True ((Resolve-PhysicalPath -Path $aliasLink) -eq (Resolve-PhysicalPath -Path $aliasRealBin)) "install.ps1 Resolve-PhysicalPath resolves symlink alias to target"
  $env:XDG_BIN_HOME = $aliasRealBin
  $aliasThrew = $false
  try { Assert-ScratchOutsideInstallDirs -ScratchRoot $aliasLink } catch { $aliasThrew = $true }
  Assert-True $aliasThrew "install.ps1 symlinked scratch alias of bin dir rejected"
  $env:XDG_BIN_HOME = $aliasLink
  $aliasThrew2 = $false
  try { Assert-ScratchOutsideInstallDirs -ScratchRoot $aliasRealBin } catch { $aliasThrew2 = $true }
  Assert-True $aliasThrew2 "install.ps1 scratch rejected when bin dir is a symlink alias of it"
} finally {
  $env:XDG_BIN_HOME = $savedOverlapXdg
  Remove-Item -LiteralPath $aliasLink -Force -ErrorAction SilentlyContinue
  Remove-Item -LiteralPath $aliasRealBin -Recurse -Force -ErrorAction SilentlyContinue
}

# Physical-path overlap: an INTERMEDIATE symlink ancestor with a
# non-existing tail must still resolve through the link (regression: the
# untyped Split separator array returned one unsplit component, so the
# ancestor was never inspected and the alias was missed).
$aliasRealDir = Join-Path ([IO.Path]::GetTempPath()) ('vael-alias-realdir-' + [guid]::NewGuid().ToString('n'))
New-Item -ItemType Directory -Path $aliasRealDir | Out-Null
$aliasMidLink = Join-Path ([IO.Path]::GetTempPath()) ('vael-alias-mid-' + [guid]::NewGuid().ToString('n'))
try {
  New-Item -ItemType SymbolicLink -Path $aliasMidLink -Target $aliasRealDir | Out-Null
  $viaAlias = Join-Path $aliasMidLink 'not-yet/deeper'
  $viaReal = Join-Path $aliasRealDir 'not-yet/deeper'
  Assert-True (-not (Test-Path -LiteralPath $viaAlias)) "install.ps1 intermediate-symlink fixture tail does not exist"
  Assert-True ((Resolve-PhysicalPath -Path $viaAlias) -eq (Resolve-PhysicalPath -Path $viaReal)) "install.ps1 Resolve-PhysicalPath resolves intermediate symlink ancestor with non-existing tail"
  Assert-True (Test-PathOverlap -A $viaAlias -B $aliasRealDir) "install.ps1 overlap detected through intermediate symlink ancestor with non-existing tail"
} finally {
  Remove-Item -LiteralPath $aliasMidLink -Force -ErrorAction SilentlyContinue
  Remove-Item -LiteralPath $aliasRealDir -Recurse -Force -ErrorAction SilentlyContinue
}

# Overall download deadline: the Stopwatch helper used in the copy loop
# rejects an already-elapsed watch against a zero budget and allows a
# fresh watch within budget.
$elapsedWatch = [System.Diagnostics.Stopwatch]::StartNew()
Start-Sleep -Milliseconds 20
$deadlineThrew = $false
try { Assert-DownloadWithinDeadline -Watch $elapsedWatch -MaxSeconds 0 } catch { $deadlineThrew = $true }
Assert-True $deadlineThrew "install.ps1 download deadline rejects elapsed stopwatch"
Assert-DownloadWithinDeadline -Watch $elapsedWatch -MaxSeconds 300
Write-Output 'ok: install.ps1 download deadline allows fresh stopwatch'

# Transport statics: no auto-redirect, no raw double-quoted PATH hint.
$installerText = [IO.File]::ReadAllText($InstallPs1)
Assert-True ($installerText.Contains('AllowAutoRedirect = $false')) "install.ps1 disables auto-redirect (manual https validation)"
Assert-True ($installerText.Contains('Stopwatch') -and $installerText.Contains('Assert-DownloadWithinDeadline')) "install.ps1 download copy loop enforces overall Stopwatch deadline"
Assert-True ($installerText.Contains('duplicate destination') -and $installerText.Contains('file/directory destination collision')) "install.ps1 zip preflight rejects duplicate/colliding destinations"
Assert-True ($installerText.Contains('[char[]]@($sep')) "install.ps1 Resolve-PhysicalPath splits on a typed char[] separator array"
Assert-True ($installerText.Contains('Dictionary[string, bool]') -and $installerText.Contains('[StringComparer]::Ordinal') -and $installerText.Contains('[StringComparer]::OrdinalIgnoreCase')) "install.ps1 zip collision dictionaries carry the platform comparer"
Assert-True ($installerText.Contains('$remainingMs') -and $installerText.Contains('Timeout = $remainingMs') -and $installerText.Contains('ReadTimeout = $remainingMs') -and $installerText.Contains('CanTimeout')) "install.ps1 blocking download operations bounded by remaining budget"
$eofIdx = $installerText.IndexOf('if ($read -le 0)')
Assert-True ($eofIdx -ge 0 -and $installerText.Substring($eofIdx, 220).Contains('Assert-DownloadWithinDeadline')) "install.ps1 EOF branch checks the deadline before reporting success"
Assert-True (-not $installerText.Contains('export PATH="{0}')) "install.ps1 no raw double-quoted PATH hint remains"
Assert-True ($installerText.Contains('function Assert-ExpectedChecksum')) "install.ps1 shared production checksum verifier present"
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
