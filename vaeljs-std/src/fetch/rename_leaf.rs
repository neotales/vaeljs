//! Pure helpers for the Windows handle-relative download commit
//! (`NtSetInformationFile(FileRenameInformation)`).
//!
//! These helpers are deliberately platform-independent (they operate on
//! UTF-16 code units and plain byte counts, never on Win32 types) so the
//! leaf validation and the rename-buffer length arithmetic are unit
//! tested on every OS, not only under Windows. The Windows caller in
//! `fetch_socket_windows` supplies the real `FILE_RENAME_INFO` offsets
//! and passes the checked lengths to the native call.

use std::io;

/// Rejects any leaf that is not an ordinary single filename component,
/// returning [`io::ErrorKind::InvalidInput`] for:
///
/// * the empty name, `"."`, and `".."`;
/// * any NUL code unit (`'\0'`);
/// * path separators `'/'` and `'\\'`;
/// * the Windows Alternate Data Stream colon `':'` (so `"foo:bar"` and
///   `"foo:$DATA"` can never address a named stream instead of the file).
///
/// Validation runs on the UTF-16 code units of the leaf, before either
/// Windows native call that would act on it (`NtCreateFile` for the
/// overwrite precheck and `NtSetInformationFile` for the rename), so an
/// invalid leaf can never reach the object manager anchored at the
/// parent `RootDirectory` handle.
// The production caller is the Windows-only `fetch_socket_windows`
// module; on other OSes this helper is exercised by the unit tests
// below, hence the cfg_attr allow.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn validate_rename_leaf_wide(units: &[u16]) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid destination file name");
    if units.is_empty() || units == [u16::from(b'.')] || units == [u16::from(b'.'), u16::from(b'.')]
    {
        return Err(invalid());
    }
    if units.iter().any(|&u| matches!(u, 0 | 0x2F | 0x5C | 0x3A)) {
        return Err(invalid());
    }
    Ok(())
}

/// Checked `FILE_RENAME_INFORMATION` buffer lengths for a leaf of
/// `name_code_units` UTF-16 code units, given the byte offset of the
/// variable-length `FileName` field within the struct and the total
/// `size_of` the native struct.
///
/// Returns `(file_name_length, length_to_pass, allocation_bytes)`:
///
/// * `file_name_length` is `name_code_units * 2` bytes, checked through
///   `checked_mul` and `u32::try_from` (never saturating);
/// * `length_to_pass` is `header_offset + file_name_length + 2` (the
///   trailing NUL code unit the caller writes) raised to at least the
///   full native struct size, and converted with `u32::try_from`. The
///   minimum matters on 64-bit Windows, where alignment padding makes
///   the struct larger than `offset + name_bytes` for short names:
///   passing the smaller length can fail in the kernel with
///   `STATUS_INFO_LENGTH_MISMATCH`;
/// * `allocation_bytes` equals `length_to_pass` as a `usize`, so the
///   caller allocates at least that many zeroed bytes.
///
/// Returns `None` on any arithmetic overflow instead of truncating.
// See `validate_rename_leaf_wide`: Windows-only production caller.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn rename_buffer_lengths(
    name_code_units: usize,
    header_offset: usize,
    struct_size: usize,
) -> Option<(u32, u32, usize)> {
    let name_bytes = name_code_units.checked_mul(2)?;
    let file_name_length = u32::try_from(name_bytes).ok()?;
    let total = header_offset.checked_add(name_bytes)?.checked_add(2)?;
    let length = total.max(struct_size);
    let length_u32 = u32::try_from(length).ok()?;
    Some((file_name_length, length_u32, length))
}

#[cfg(test)]
mod tests {
    use super::{rename_buffer_lengths, validate_rename_leaf_wide};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn rename_leaf_rejects_non_components() {
        for bad in ["", ".", "..", "a/b", "a\\b", "a\0b", "foo:bar", "foo:$DATA"] {
            let err =
                validate_rename_leaf_wide(&wide(bad)).expect_err("invalid leaf must be rejected");
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::InvalidInput,
                "leaf {bad:?} must be InvalidInput, got {err:?}"
            );
        }
    }

    #[test]
    fn rename_leaf_accepts_ordinary_names() {
        for good in ["a", "file.bin", "test", "ab"] {
            assert!(
                validate_rename_leaf_wide(&wide(good)).is_ok(),
                "ordinary leaf {good:?} must be accepted"
            );
        }
    }

    #[test]
    fn rename_buffer_length_meets_struct_minimum_for_short_names() {
        // 64-bit Windows layout described by the finding: the native
        // struct is 32 bytes while `offset + name_bytes` for 1-4 code
        // units is well below that. Use those exact synthetic values
        // (header offset 24, struct size 32) plus the 32-bit-shaped
        // values (offset 12, size 16) so the arithmetic is pinned on
        // every OS.
        for (header_offset, struct_size) in [(24usize, 32usize), (12usize, 16usize)] {
            for name in ["a", "ab", "abc", "test"] {
                let units = name.encode_utf16().count();
                let (file_name_length, length, allocation) =
                    rename_buffer_lengths(units, header_offset, struct_size)
                        .expect("short names must not overflow");
                assert_eq!(file_name_length, u32::try_from(units * 2).unwrap());
                assert!(
                    usize::try_from(length).unwrap() >= struct_size,
                    "length {length} for {name:?} must cover the whole native struct ({struct_size})"
                );
                assert!(allocation >= struct_size);
                assert_eq!(allocation, usize::try_from(length).unwrap());
            }
        }
        // Long names: length is exactly header + name bytes + trailing NUL.
        let (file_name_length, length, _) =
            rename_buffer_lengths(100, 24, 32).expect("valid lengths");
        assert_eq!(file_name_length, 200);
        assert_eq!(length, 24 + 200 + 2);
    }

    #[test]
    fn rename_buffer_length_rejects_overflow() {
        // checked_mul overflow.
        assert!(rename_buffer_lengths(usize::MAX / 2 + 1, 24, 32).is_none());
        // name_bytes fits usize but not u32.
        assert!(
            rename_buffer_lengths(usize::try_from(u32::MAX).unwrap() / 2 + 1, 24, 32).is_none()
        );
        // header addition overflow.
        assert!(rename_buffer_lengths(1, usize::MAX, 32).is_none());
    }
}
