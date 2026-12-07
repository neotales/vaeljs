//! Pure-Rust, zero-`unsafe`, bounded Portable Executable (`PE`) `VS_VERSIONINFO`
//! resource reader (`DOS` -> `PE/COFF` -> `OptionalHeader` -> `.rsrc` ->
//! `RT_VERSION (16)` -> `VS_FIXEDFILEINFO` + `StringFileInfo` + `VarFileInfo`).
//!
//! Runs identically on Windows, Linux, macOS, FreeBSD, and `wasm32` without
//! invoking any Win32 APIs.

use std::collections::BTreeMap;
use std::fmt;

/// Maximum PE image size accepted by [`parse_pe_version`] (`64 MiB`).
pub const MAX_PE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum number of COFF sections inspected.
const MAX_SECTIONS: usize = 128;
/// Maximum `.rsrc` directory entries scanned at any level.
const MAX_RSRC_ENTRIES: usize = 4096;
/// Maximum `RT_VERSION` payload size (`1 MiB`).
const MAX_VERSION_RESOURCE_BYTES: usize = 1024 * 1024;
/// Maximum string entries parsed inside `StringFileInfo`.
const MAX_STRING_ENTRIES: usize = 1024;

const IMAGE_DOS_SIGNATURE: u16 = 0x5A4D; // "MZ"
const IMAGE_NT_SIGNATURE: u32 = 0x0000_4550; // "PE\0\0"
const IMAGE_NT_OPTIONAL_HDR32_MAGIC: u16 = 0x010B;
const IMAGE_NT_OPTIONAL_HDR64_MAGIC: u16 = 0x020B;
const IMAGE_DIRECTORY_ENTRY_RESOURCE: usize = 2;
const RT_VERSION: u32 = 16;
const VS_FFI_SIGNATURE: u32 = 0xFEEF_04BD;
const LANG_EN_US: u32 = 0x0409;

/// Error returned while parsing a Portable Executable (`PE`) image or its
/// `VS_VERSIONINFO` resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeError {
    /// Input exceeds [`MAX_PE_BYTES`] or a section/resource exceeds safety bounds.
    TooLarge(&'static str),
    /// Input is truncated or has invalid DOS/PE/COFF headers.
    InvalidHeader(&'static str),
    /// Input has no `.rsrc` directory or no `RT_VERSION` resource.
    MissingVersionResource,
    /// `VS_VERSIONINFO` resource bytes are malformed.
    InvalidVersionResource(&'static str),
}

impl fmt::Display for PeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge(msg) => write!(f, "PE image limit exceeded: {msg}"),
            Self::InvalidHeader(msg) => write!(f, "invalid PE header: {msg}"),
            Self::MissingVersionResource => f.write_str("PE image has no RT_VERSION resource"),
            Self::InvalidVersionResource(msg) => {
                write!(f, "invalid VS_VERSIONINFO resource: {msg}")
            }
        }
    }
}

impl std::error::Error for PeError {}

/// Binary `VS_FIXEDFILEINFO` payload from a PE `VS_VERSIONINFO` resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VsFixedFileInfo {
    /// Structure signature (`0xFEEF04BD`).
    pub signature: u32,
    /// Binary version number of this structure.
    pub struc_version: u32,
    /// Most significant 32 bits of the file's binary version number.
    pub file_version_ms: u32,
    /// Least significant 32 bits of the file's binary version number.
    pub file_version_ls: u32,
    /// Most significant 32 bits of the binary version number of the product.
    pub product_version_ms: u32,
    /// Least significant 32 bits of the binary version number of the product.
    pub product_version_ls: u32,
    /// Bitmask specifying valid bits in [`Self::file_flags`].
    pub file_flags_mask: u32,
    /// Boolean attributes of the file (`VS_FF_*`).
    pub file_flags: u32,
    /// Operating system for which this file was designed (`VOS_*`).
    pub file_os: u32,
    /// General type of file (`VFT_*`).
    pub file_type: u32,
    /// Function of the file (`VFT2_*`).
    pub file_subtype: u32,
    /// Most significant 32 bits of the file's binary creation date/time stamp.
    pub file_date_ms: u32,
    /// Least significant 32 bits of the file's binary creation date/time stamp.
    pub file_date_ls: u32,
}

impl VsFixedFileInfo {
    /// Returns `(major, minor, build, revision)` extracted from `file_version_ms`
    /// and `file_version_ls`.
    #[must_use]
    pub const fn file_version_parts(&self) -> (u16, u16, u16, u16) {
        (
            (self.file_version_ms >> 16) as u16,
            (self.file_version_ms & 0xFFFF) as u16,
            (self.file_version_ls >> 16) as u16,
            (self.file_version_ls & 0xFFFF) as u16,
        )
    }

    /// Returns `(major, minor, build, revision)` extracted from
    /// `product_version_ms` and `product_version_ls`.
    #[must_use]
    pub const fn product_version_parts(&self) -> (u16, u16, u16, u16) {
        (
            (self.product_version_ms >> 16) as u16,
            (self.product_version_ms & 0xFFFF) as u16,
            (self.product_version_ls >> 16) as u16,
            (self.product_version_ls & 0xFFFF) as u16,
        )
    }

    /// Formats the binary file version as `"major.minor.build.revision"`.
    #[must_use]
    pub fn file_version_string(&self) -> String {
        let (maj, min, bld, rev) = self.file_version_parts();
        format!("{maj}.{min}.{bld}.{rev}")
    }

    /// Formats the binary product version as `"major.minor.build.revision"`.
    #[must_use]
    pub fn product_version_string(&self) -> String {
        let (maj, min, bld, rev) = self.product_version_parts();
        format!("{maj}.{min}.{bld}.{rev}")
    }
}

/// One language/codepage `StringTable` block inside `StringFileInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PeStringTable {
    /// Eight-hex-digit language + codepage identifier (for example `"040904B0"`).
    pub language_codepage: String,
    /// Key-value version strings in this table.
    pub entries: BTreeMap<String, String>,
}

/// Parsed PE header metadata and `VS_VERSIONINFO` resource contents.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PeVersionInfo {
    /// Raw COFF `Machine` identifier (e.g. `0x8664` for AMD64, `0xAA64` for ARM64).
    pub machine: u16,
    /// Normalized architecture string (`"amd64"`, `"arm64"`, `"386"`, `"arm"`, `"riscv64"`, or `"unknown"`).
    pub machine_arch: &'static str,
    /// Raw OptionalHeader `Subsystem` identifier (e.g. `2` = GUI, `3` = CUI, `1` = Native).
    pub subsystem: u16,
    /// Parsed `VS_FIXEDFILEINFO`, when present.
    pub fixed: Option<VsFixedFileInfo>,
    /// Merged `StringFileInfo` entries (first table wins on duplicate keys).
    pub strings: BTreeMap<String, String>,
    /// Individual language/codepage `StringTable` blocks.
    pub string_tables: Vec<PeStringTable>,
    /// `(language_id, codepage)` pairs from `VarFileInfo` -> `Translation`.
    pub translations: Vec<(u16, u16)>,
}

#[derive(Debug, Clone, Copy)]
struct SectionHeader {
    virtual_size: u32,
    virtual_address: u32,
    size_of_raw_data: u32,
    pointer_to_raw_data: u32,
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Maps a COFF `Machine` value to normalized architecture vocabulary.
#[must_use]
pub const fn machine_to_arch(machine: u16) -> &'static str {
    match machine {
        0x8664 => "amd64",
        0xAA64 => "arm64",
        0x014C => "386",
        0x01C0 | 0x01C2 | 0x01C4 => "arm",
        0x5064 => "riscv64",
        _ => "unknown",
    }
}

fn rva_to_offset(sections: &[SectionHeader], rva: u32) -> Option<usize> {
    for sec in sections {
        let span = sec.virtual_size.max(sec.size_of_raw_data);
        if rva >= sec.virtual_address && rva.checked_sub(sec.virtual_address)? < span {
            let delta = rva - sec.virtual_address;
            if delta < sec.size_of_raw_data {
                let raw = sec.pointer_to_raw_data.checked_add(delta)?;
                return usize::try_from(raw).ok();
            }
        }
    }
    None
}

/// Parses a Portable Executable (`PE32` or `PE32+`) byte slice and extracts
/// COFF machine/subsystem fields and the `RT_VERSION` (`VS_VERSIONINFO`)
/// resource.
///
/// # Errors
///
/// Returns [`PeError`] if the image exceeds [`MAX_PE_BYTES`], lacks valid
/// `MZ`/`PE` headers, has no `RT_VERSION` resource, or contains a malformed
/// `VS_VERSIONINFO` block.
pub fn parse_pe_version(bytes: &[u8]) -> Result<PeVersionInfo, PeError> {
    if bytes.len() > MAX_PE_BYTES {
        return Err(PeError::TooLarge("PE image exceeds 64 MiB"));
    }
    if bytes.len() < 64 {
        return Err(PeError::InvalidHeader("truncated DOS header"));
    }
    let dos_magic = read_u16_le(bytes, 0).ok_or(PeError::InvalidHeader("missing MZ signature"))?;
    if dos_magic != IMAGE_DOS_SIGNATURE {
        return Err(PeError::InvalidHeader("missing MZ signature"));
    }

    let e_lfanew = read_u32_le(bytes, 0x3C)
        .and_then(|v| usize::try_from(v).ok())
        .ok_or(PeError::InvalidHeader("invalid e_lfanew"))?;
    if e_lfanew < 64 || e_lfanew.checked_add(24).is_none_or(|end| end > bytes.len()) {
        return Err(PeError::InvalidHeader("e_lfanew out of bounds"));
    }

    let nt_sig =
        read_u32_le(bytes, e_lfanew).ok_or(PeError::InvalidHeader("missing PE signature"))?;
    if nt_sig != IMAGE_NT_SIGNATURE {
        return Err(PeError::InvalidHeader("missing PE\\0\\0 signature"));
    }

    let coff_offset = e_lfanew + 4;
    let machine =
        read_u16_le(bytes, coff_offset).ok_or(PeError::InvalidHeader("missing COFF machine"))?;
    let num_sections = read_u16_le(bytes, coff_offset + 2)
        .ok_or(PeError::InvalidHeader("missing section count"))? as usize;
    if num_sections > MAX_SECTIONS {
        return Err(PeError::TooLarge("too many COFF sections"));
    }
    let size_of_optional = read_u16_le(bytes, coff_offset + 16)
        .ok_or(PeError::InvalidHeader("missing SizeOfOptionalHeader"))?
        as usize;

    let opt_offset = coff_offset + 20;
    let opt_end = opt_offset
        .checked_add(size_of_optional)
        .ok_or(PeError::InvalidHeader("optional header overflow"))?;
    if opt_end > bytes.len() {
        return Err(PeError::InvalidHeader("truncated optional header"));
    }

    let opt_magic =
        read_u16_le(bytes, opt_offset).ok_or(PeError::InvalidHeader("missing optional magic"))?;
    let (data_dir_rel, num_rva_rel) = match opt_magic {
        IMAGE_NT_OPTIONAL_HDR32_MAGIC => (96usize, 92usize),
        IMAGE_NT_OPTIONAL_HDR64_MAGIC => (112usize, 108usize),
        _ => return Err(PeError::InvalidHeader("unsupported PE optional magic")),
    };
    if size_of_optional < data_dir_rel {
        return Err(PeError::InvalidHeader("optional header too small"));
    }

    let subsystem =
        read_u16_le(bytes, opt_offset + 68).ok_or(PeError::InvalidHeader("missing subsystem"))?;
    let num_rva_and_sizes = read_u32_le(bytes, opt_offset + num_rva_rel)
        .ok_or(PeError::InvalidHeader("missing NumberOfRvaAndSizes"))?
        as usize;

    let mut rsrc_rva = 0u32;
    let mut rsrc_size = 0u32;
    if num_rva_and_sizes > IMAGE_DIRECTORY_ENTRY_RESOURCE {
        let dir_entry_off = opt_offset + data_dir_rel + IMAGE_DIRECTORY_ENTRY_RESOURCE * 8;
        if dir_entry_off + 8 <= opt_end {
            rsrc_rva = read_u32_le(bytes, dir_entry_off).unwrap_or(0);
            rsrc_size = read_u32_le(bytes, dir_entry_off + 4).unwrap_or(0);
        }
    }

    let sec_table_off = opt_end;
    let sec_table_bytes = num_sections
        .checked_mul(40)
        .ok_or(PeError::InvalidHeader("section table overflow"))?;
    if sec_table_off
        .checked_add(sec_table_bytes)
        .is_none_or(|end| end > bytes.len())
    {
        return Err(PeError::InvalidHeader("truncated section headers"));
    }

    let mut sections = Vec::with_capacity(num_sections);
    for i in 0..num_sections {
        let off = sec_table_off + i * 40;
        sections.push(SectionHeader {
            virtual_size: read_u32_le(bytes, off + 8).unwrap_or(0),
            virtual_address: read_u32_le(bytes, off + 12).unwrap_or(0),
            size_of_raw_data: read_u32_le(bytes, off + 16).unwrap_or(0),
            pointer_to_raw_data: read_u32_le(bytes, off + 20).unwrap_or(0),
        });
    }

    if rsrc_rva == 0 || rsrc_size == 0 {
        return Err(PeError::MissingVersionResource);
    }
    let rsrc_base = rva_to_offset(&sections, rsrc_rva).ok_or(PeError::MissingVersionResource)?;

    let (data_rva, data_size) = find_version_resource_data_entry(bytes, rsrc_base)?;
    if data_size == 0 {
        return Err(PeError::MissingVersionResource);
    }
    let data_size_usize =
        usize::try_from(data_size).map_err(|_| PeError::TooLarge("version resource too large"))?;
    if data_size_usize > MAX_VERSION_RESOURCE_BYTES {
        return Err(PeError::TooLarge("RT_VERSION exceeds 1 MiB"));
    }
    let data_offset = rva_to_offset(&sections, data_rva)
        .ok_or(PeError::InvalidVersionResource("invalid data RVA"))?;
    let data_end = data_offset
        .checked_add(data_size_usize)
        .ok_or(PeError::InvalidVersionResource("data offset overflow"))?;
    let resource_bytes = bytes
        .get(data_offset..data_end)
        .ok_or(PeError::InvalidVersionResource("truncated RT_VERSION data"))?;

    let mut info = PeVersionInfo {
        machine,
        machine_arch: machine_to_arch(machine),
        subsystem,
        fixed: None,
        strings: BTreeMap::new(),
        string_tables: Vec::new(),
        translations: Vec::new(),
    };
    parse_vs_version_info(resource_bytes, &mut info)?;
    Ok(info)
}

#[derive(Debug, Clone, Copy)]
struct RsrcDirEntry {
    name_or_id: u32,
    offset_to_data: u32,
}

fn read_rsrc_dir_entries(bytes: &[u8], dir_offset: usize) -> Result<Vec<RsrcDirEntry>, PeError> {
    if dir_offset
        .checked_add(16)
        .is_none_or(|end| end > bytes.len())
    {
        return Err(PeError::InvalidVersionResource(
            "truncated resource directory",
        ));
    }
    let named_count = read_u16_le(bytes, dir_offset + 12).unwrap_or(0) as usize;
    let id_count = read_u16_le(bytes, dir_offset + 14).unwrap_or(0) as usize;
    let total = named_count.saturating_add(id_count);
    if total > MAX_RSRC_ENTRIES {
        return Err(PeError::TooLarge("too many resource directory entries"));
    }
    let entries_start = dir_offset + 16;
    let entries_end = entries_start
        .checked_add(total * 8)
        .ok_or(PeError::InvalidVersionResource("resource table overflow"))?;
    if entries_end > bytes.len() {
        return Err(PeError::InvalidVersionResource(
            "truncated resource entries",
        ));
    }
    let mut out = Vec::with_capacity(total);
    for i in 0..total {
        let off = entries_start + i * 8;
        out.push(RsrcDirEntry {
            name_or_id: read_u32_le(bytes, off).unwrap_or(0),
            offset_to_data: read_u32_le(bytes, off + 4).unwrap_or(0),
        });
    }
    Ok(out)
}

fn subdir_offset(rsrc_base: usize, offset_to_data: u32) -> Result<usize, PeError> {
    if (offset_to_data & 0x8000_0000) == 0 {
        return Err(PeError::InvalidVersionResource(
            "expected resource subdirectory",
        ));
    }
    let rel = usize::try_from(offset_to_data & 0x7FFF_FFFF)
        .map_err(|_| PeError::InvalidVersionResource("resource offset overflow"))?;
    rsrc_base
        .checked_add(rel)
        .ok_or(PeError::InvalidVersionResource("resource offset overflow"))
}

fn find_version_resource_data_entry(bytes: &[u8], rsrc_base: usize) -> Result<(u32, u32), PeError> {
    let level1 = read_rsrc_dir_entries(bytes, rsrc_base)?;
    let type_entry = level1
        .into_iter()
        .find(|e| (e.name_or_id & 0x8000_0000) == 0 && e.name_or_id == RT_VERSION)
        .ok_or(PeError::MissingVersionResource)?;

    let name_dir = subdir_offset(rsrc_base, type_entry.offset_to_data)?;
    let level2 = read_rsrc_dir_entries(bytes, name_dir)?;
    let name_entry = level2
        .into_iter()
        .next()
        .ok_or(PeError::MissingVersionResource)?;

    let lang_dir = subdir_offset(rsrc_base, name_entry.offset_to_data)?;
    let level3 = read_rsrc_dir_entries(bytes, lang_dir)?;
    let lang_entry = level3
        .iter()
        .copied()
        .find(|e| e.name_or_id == LANG_EN_US)
        .or_else(|| level3.into_iter().next())
        .ok_or(PeError::MissingVersionResource)?;

    if (lang_entry.offset_to_data & 0x8000_0000) != 0 {
        return Err(PeError::InvalidVersionResource(
            "expected resource data entry at leaf",
        ));
    }
    let data_entry_rel = usize::try_from(lang_entry.offset_to_data)
        .map_err(|_| PeError::InvalidVersionResource("data entry offset overflow"))?;
    let data_entry_off =
        rsrc_base
            .checked_add(data_entry_rel)
            .ok_or(PeError::InvalidVersionResource(
                "data entry offset overflow",
            ))?;
    if data_entry_off
        .checked_add(16)
        .is_none_or(|end| end > bytes.len())
    {
        return Err(PeError::InvalidVersionResource(
            "truncated resource data entry",
        ));
    }

    let rva = read_u32_le(bytes, data_entry_off)
        .ok_or(PeError::InvalidVersionResource("missing data RVA"))?;
    let size = read_u32_le(bytes, data_entry_off + 4)
        .ok_or(PeError::InvalidVersionResource("missing data size"))?;
    Ok((rva, size))
}

const fn align4(offset: usize) -> Option<usize> {
    match offset.checked_add(3) {
        Some(v) => Some(v & !3),
        None => None,
    }
}

fn read_utf16z(bytes: &[u8], start: usize, end: usize) -> Result<(String, usize), PeError> {
    let mut units = Vec::new();
    let mut pos = start;
    while pos + 1 < end {
        let u = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]);
        pos += 2;
        if u == 0 {
            return Ok((String::from_utf16_lossy(&units), pos));
        }
        units.push(u);
    }
    Err(PeError::InvalidVersionResource(
        "unterminated UTF-16 version key",
    ))
}

struct NodeHeader {
    end: usize,
    value_length: usize,
    key: String,
    value_start: usize,
}

fn read_node_header(bytes: &[u8], start: usize, parent_end: usize) -> Result<NodeHeader, PeError> {
    if start + 6 > parent_end {
        return Err(PeError::InvalidVersionResource("truncated version node"));
    }
    let w_length = read_u16_le(bytes, start).unwrap_or(0) as usize;
    let w_value_length = read_u16_le(bytes, start + 2).unwrap_or(0) as usize;
    let _w_type = read_u16_le(bytes, start + 4).unwrap_or(0);
    if w_length < 6 {
        return Err(PeError::InvalidVersionResource(
            "invalid version node length",
        ));
    }
    let end = start
        .checked_add(w_length)
        .ok_or(PeError::InvalidVersionResource("node length overflow"))?
        .min(parent_end);
    let (key, after_key) = read_utf16z(bytes, start + 6, end)?;
    let value_start = align4(after_key)
        .ok_or(PeError::InvalidVersionResource("alignment overflow"))?
        .min(end);
    Ok(NodeHeader {
        end,
        value_length: w_value_length,
        key,
        value_start,
    })
}

fn parse_vs_version_info(bytes: &[u8], out: &mut PeVersionInfo) -> Result<(), PeError> {
    let root = read_node_header(bytes, 0, bytes.len())?;
    if root.key != "VS_VERSION_INFO" {
        return Err(PeError::InvalidVersionResource(
            "root key is not VS_VERSION_INFO",
        ));
    }

    let mut cursor = root.value_start;
    if root.value_length >= 52 {
        let ffi_end = cursor
            .checked_add(52)
            .ok_or(PeError::InvalidVersionResource("fixed info overflow"))?;
        if ffi_end > root.end {
            return Err(PeError::InvalidVersionResource(
                "truncated VS_FIXEDFILEINFO",
            ));
        }
        let sig = read_u32_le(bytes, cursor).unwrap_or(0);
        if sig == VS_FFI_SIGNATURE {
            out.fixed = Some(VsFixedFileInfo {
                signature: sig,
                struc_version: read_u32_le(bytes, cursor + 4).unwrap_or(0),
                file_version_ms: read_u32_le(bytes, cursor + 8).unwrap_or(0),
                file_version_ls: read_u32_le(bytes, cursor + 12).unwrap_or(0),
                product_version_ms: read_u32_le(bytes, cursor + 16).unwrap_or(0),
                product_version_ls: read_u32_le(bytes, cursor + 20).unwrap_or(0),
                file_flags_mask: read_u32_le(bytes, cursor + 24).unwrap_or(0),
                file_flags: read_u32_le(bytes, cursor + 28).unwrap_or(0),
                file_os: read_u32_le(bytes, cursor + 32).unwrap_or(0),
                file_type: read_u32_le(bytes, cursor + 36).unwrap_or(0),
                file_subtype: read_u32_le(bytes, cursor + 40).unwrap_or(0),
                file_date_ms: read_u32_le(bytes, cursor + 44).unwrap_or(0),
                file_date_ls: read_u32_le(bytes, cursor + 48).unwrap_or(0),
            });
        }
    }
    if root.value_length > 0 {
        cursor = align4(
            cursor
                .checked_add(root.value_length)
                .ok_or(PeError::InvalidVersionResource("fixed info overflow"))?,
        )
        .ok_or(PeError::InvalidVersionResource("alignment overflow"))?;
    }

    let mut total_entries = 0usize;
    while cursor < root.end {
        let child = read_node_header(bytes, cursor, root.end)?;
        match child.key.as_str() {
            "StringFileInfo" => {
                parse_string_file_info(
                    bytes,
                    child.value_start,
                    child.end,
                    out,
                    &mut total_entries,
                )?;
            }
            "VarFileInfo" => {
                parse_var_file_info(bytes, child.value_start, child.end, out)?;
            }
            _ => {}
        }
        let Some(next) = align4(child.end) else {
            break;
        };
        if next <= cursor {
            break;
        }
        cursor = next;
    }

    Ok(())
}

fn parse_string_file_info(
    bytes: &[u8],
    start: usize,
    end: usize,
    out: &mut PeVersionInfo,
    total_entries: &mut usize,
) -> Result<(), PeError> {
    let mut cursor = start;
    while cursor < end {
        *total_entries += 1;
        if *total_entries > MAX_STRING_ENTRIES {
            return Err(PeError::TooLarge("too many StringFileInfo entries"));
        }
        let table = read_node_header(bytes, cursor, end)?;
        let mut entries = BTreeMap::new();
        let mut entry_cursor = table.value_start;
        while entry_cursor < table.end {
            *total_entries += 1;
            if *total_entries > MAX_STRING_ENTRIES {
                return Err(PeError::TooLarge("too many StringFileInfo entries"));
            }
            let item = read_node_header(bytes, entry_cursor, table.end)?;
            // `wValueLength` for String nodes is measured in UTF-16 code units.
            let max_units = (item.end.saturating_sub(item.value_start)) / 2;
            let unit_count = item.value_length.min(max_units);
            let mut units = Vec::with_capacity(unit_count);
            for i in 0..unit_count {
                let off = item.value_start + i * 2;
                let u = u16::from_le_bytes([bytes[off], bytes[off + 1]]);
                if u == 0 {
                    break;
                }
                units.push(u);
            }
            let val = String::from_utf16_lossy(&units);
            if !out.strings.contains_key(&item.key) {
                out.strings.insert(item.key.clone(), val.clone());
            }
            entries.insert(item.key, val);

            let Some(next) = align4(item.end) else {
                break;
            };
            if next <= entry_cursor {
                break;
            }
            entry_cursor = next;
        }
        out.string_tables.push(PeStringTable {
            language_codepage: table.key,
            entries,
        });
        let Some(next) = align4(table.end) else {
            break;
        };
        if next <= cursor {
            break;
        }
        cursor = next;
    }
    Ok(())
}

fn parse_var_file_info(
    bytes: &[u8],
    start: usize,
    end: usize,
    out: &mut PeVersionInfo,
) -> Result<(), PeError> {
    let mut cursor = start;
    while cursor < end {
        let item = read_node_header(bytes, cursor, end)?;
        if item.key == "Translation" {
            let val_end = item
                .value_start
                .saturating_add(item.value_length)
                .min(item.end);
            let mut pos = item.value_start;
            while pos + 4 <= val_end && out.translations.len() < 128 {
                let lang = read_u16_le(bytes, pos).unwrap_or(0);
                let cp = read_u16_le(bytes, pos + 2).unwrap_or(0);
                out.translations.push((lang, cp));
                pos += 4;
            }
        }
        let Some(next) = align4(item.end) else {
            break;
        };
        if next <= cursor {
            break;
        }
        cursor = next;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_u16(buf: &mut Vec<u8>, v: u16) {
        buf.extend_from_slice(&v.to_le_bytes());
    }

    fn push_u32(buf: &mut Vec<u8>, v: u32) {
        buf.extend_from_slice(&v.to_le_bytes());
    }

    fn push_utf16z(buf: &mut Vec<u8>, s: &str) {
        for u in s.encode_utf16() {
            push_u16(buf, u);
        }
        push_u16(buf, 0);
    }

    fn pad4(buf: &mut Vec<u8>) {
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
    }

    fn build_version_node(key: &str, w_type: u16, value: &[u8], children: &[u8]) -> Vec<u8> {
        build_version_node_raw(key, w_type, value.len() as u16, value, children)
    }

    fn build_version_node_raw(
        key: &str,
        w_type: u16,
        w_value_len: u16,
        value: &[u8],
        children: &[u8],
    ) -> Vec<u8> {
        let mut buf = Vec::new();
        push_u16(&mut buf, 0); // placeholder wLength
        push_u16(&mut buf, w_value_len);
        push_u16(&mut buf, w_type);
        push_utf16z(&mut buf, key);
        pad4(&mut buf);
        buf.extend_from_slice(value);
        if !value.is_empty() {
            pad4(&mut buf);
        }
        buf.extend_from_slice(children);
        let len = u16::try_from(buf.len()).expect("node length fits u16");
        buf[0..2].copy_from_slice(&len.to_le_bytes());
        buf
    }

    fn build_synthetic_vs_version_info() -> Vec<u8> {
        let mut s_children = Vec::new();
        for (k, v) in [
            ("CompanyName", "Microsoft Corporation"),
            ("FileDescription", "Windows NT BASE API Client DLL"),
            ("FileVersion", "10.0.22621.4317 (WinBuild.160101.0800)"),
            ("ProductName", "Microsoft® Windows® Operating System"),
            ("ProductVersion", "10.0.22621.4317"),
        ] {
            let mut val = Vec::new();
            push_utf16z(&mut val, v);
            let units = u16::try_from(v.encode_utf16().count() + 1).expect("units");
            let node = build_version_node_raw(k, 1, units, &val, &[]);
            s_children.extend_from_slice(&node);
            pad4(&mut s_children);
        }
        let table = build_version_node("040904B0", 1, &[], &s_children);
        let sfi = build_version_node("StringFileInfo", 1, &[], &table);

        let mut trans_val = Vec::new();
        push_u16(&mut trans_val, 0x0409);
        push_u16(&mut trans_val, 0x04B0);
        let trans = build_version_node("Translation", 0, &trans_val, &[]);
        let vfi = build_version_node("VarFileInfo", 1, &[], &trans);

        let mut children = Vec::new();
        children.extend_from_slice(&sfi);
        pad4(&mut children);
        children.extend_from_slice(&vfi);

        let mut ffi = Vec::new();
        push_u32(&mut ffi, VS_FFI_SIGNATURE);
        push_u32(&mut ffi, 0x0001_0000);
        push_u32(&mut ffi, 10 << 16);
        push_u32(&mut ffi, (22621 << 16) | 4317);
        push_u32(&mut ffi, 10 << 16);
        push_u32(&mut ffi, (22621 << 16) | 4317);
        push_u32(&mut ffi, 0x3F);
        push_u32(&mut ffi, 0);
        push_u32(&mut ffi, 0x0004_0004);
        push_u32(&mut ffi, 2);
        push_u32(&mut ffi, 0);
        push_u32(&mut ffi, 0);
        push_u32(&mut ffi, 0);

        build_version_node("VS_VERSION_INFO", 0, &ffi, &children)
    }

    fn build_synthetic_pe(
        machine: u16,
        subsystem: u16,
        is_pe64: bool,
        version_blob: &[u8],
    ) -> Vec<u8> {
        let mut img = vec![0u8; 0x200];
        img[0..2].copy_from_slice(&IMAGE_DOS_SIGNATURE.to_le_bytes());
        let e_lfanew = 0x80usize;
        img[0x3C..0x40].copy_from_slice(&(e_lfanew as u32).to_le_bytes());
        img[e_lfanew..e_lfanew + 4].copy_from_slice(&IMAGE_NT_SIGNATURE.to_le_bytes());

        let coff = e_lfanew + 4;
        img[coff..coff + 2].copy_from_slice(&machine.to_le_bytes());
        img[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes()); // 1 section (.rsrc)
        let opt_size: u16 = if is_pe64 { 240 } else { 224 };
        img[coff + 16..coff + 18].copy_from_slice(&opt_size.to_le_bytes());

        let opt = coff + 20;
        let magic = if is_pe64 {
            IMAGE_NT_OPTIONAL_HDR64_MAGIC
        } else {
            IMAGE_NT_OPTIONAL_HDR32_MAGIC
        };
        img[opt..opt + 2].copy_from_slice(&magic.to_le_bytes());
        img[opt + 68..opt + 70].copy_from_slice(&subsystem.to_le_bytes());
        let (dir_rel, num_rel) = if is_pe64 { (112, 108) } else { (96, 92) };
        img[opt + num_rel..opt + num_rel + 4].copy_from_slice(&16u32.to_le_bytes());

        let rsrc_rva = 0x2000u32;
        let rsrc_raw = 0x400usize;
        let dir_off = opt + dir_rel + IMAGE_DIRECTORY_ENTRY_RESOURCE * 8;
        img[dir_off..dir_off + 4].copy_from_slice(&rsrc_rva.to_le_bytes());

        // Build .rsrc section:
        // 0x00: dir L1 (16 + 8 = 24 bytes) -> RT_VERSION (16) -> L2 at 0x18
        // 0x18: dir L2 (16 + 8 = 24 bytes) -> ID 1 -> L3 at 0x30
        // 0x30: dir L3 (16 + 8 = 24 bytes) -> Lang 0x0409 -> DataEntry at 0x48
        // 0x48: DataEntry (16 bytes) -> RVA = rsrc_rva + 0x60, Size = version_blob.len()
        // 0x60: version_blob
        let mut rsrc = Vec::new();
        // L1
        rsrc.extend_from_slice(&[0u8; 12]);
        push_u16(&mut rsrc, 0);
        push_u16(&mut rsrc, 1);
        push_u32(&mut rsrc, RT_VERSION);
        push_u32(&mut rsrc, 0x8000_0000 | 0x18);
        // L2
        rsrc.extend_from_slice(&[0u8; 12]);
        push_u16(&mut rsrc, 0);
        push_u16(&mut rsrc, 1);
        push_u32(&mut rsrc, 1);
        push_u32(&mut rsrc, 0x8000_0000 | 0x30);
        // L3
        rsrc.extend_from_slice(&[0u8; 12]);
        push_u16(&mut rsrc, 0);
        push_u16(&mut rsrc, 1);
        push_u32(&mut rsrc, LANG_EN_US);
        push_u32(&mut rsrc, 0x48);
        // DataEntry
        push_u32(&mut rsrc, rsrc_rva + 0x60);
        push_u32(&mut rsrc, version_blob.len() as u32);
        push_u32(&mut rsrc, 0);
        push_u32(&mut rsrc, 0);
        rsrc.resize(0x60, 0);
        rsrc.extend_from_slice(version_blob);

        img[dir_off + 4..dir_off + 8].copy_from_slice(&(rsrc.len() as u32).to_le_bytes());

        // Section header
        let sec = opt + opt_size as usize;
        img.resize(rsrc_raw.max(sec + 40), 0);
        img[sec..sec + 5].copy_from_slice(b".rsrc");
        img[sec + 8..sec + 12].copy_from_slice(&(rsrc.len() as u32).to_le_bytes());
        img[sec + 12..sec + 16].copy_from_slice(&rsrc_rva.to_le_bytes());
        img[sec + 16..sec + 20].copy_from_slice(&(rsrc.len() as u32).to_le_bytes());
        img[sec + 20..sec + 24].copy_from_slice(&(rsrc_raw as u32).to_le_bytes());

        img.resize(rsrc_raw + rsrc.len(), 0);
        img[rsrc_raw..rsrc_raw + rsrc.len()].copy_from_slice(&rsrc);
        img
    }

    #[test]
    fn parses_synthetic_pe64_and_pe32_version_info() {
        let blob = build_synthetic_vs_version_info();
        let pe64 = build_synthetic_pe(0x8664, 3, true, &blob);
        let parsed = parse_pe_version(&pe64).expect("parse PE64");
        assert_eq!(parsed.machine, 0x8664);
        assert_eq!(parsed.machine_arch, "amd64");
        assert_eq!(parsed.subsystem, 3);
        let fixed = parsed.fixed.expect("VS_FIXEDFILEINFO");
        assert_eq!(fixed.file_version_parts(), (10, 0, 22621, 4317));
        assert_eq!(fixed.file_version_string(), "10.0.22621.4317");
        assert_eq!(fixed.product_version_string(), "10.0.22621.4317");
        assert_eq!(
            parsed.strings.get("ProductVersion").map(String::as_str),
            Some("10.0.22621.4317")
        );
        assert_eq!(
            parsed.strings.get("CompanyName").map(String::as_str),
            Some("Microsoft Corporation")
        );
        assert_eq!(parsed.translations, vec![(0x0409, 0x04B0)]);

        let pe32 = build_synthetic_pe(0x014C, 2, false, &blob);
        let parsed32 = parse_pe_version(&pe32).expect("parse PE32");
        assert_eq!(parsed32.machine_arch, "386");
        assert_eq!(parsed32.subsystem, 2);
        assert_eq!(
            parsed32.fixed.expect("ffi").file_version_parts(),
            (10, 0, 22621, 4317)
        );
    }

    #[test]
    fn rejects_truncated_and_corrupt_pe_images() {
        assert!(matches!(
            parse_pe_version(b"MZ"),
            Err(PeError::InvalidHeader(_))
        ));
        let mut bad = vec![0u8; 256];
        bad[0..2].copy_from_slice(b"MZ");
        bad[0x3C..0x40].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert!(matches!(
            parse_pe_version(&bad),
            Err(PeError::InvalidHeader(_))
        ));
    }

    #[test]
    fn advances_past_short_root_value_and_bounds_empty_string_tables() {
        // Short root value (< 52 bytes) still advances cleanly to StringFileInfo.
        let mut s_children = Vec::new();
        let mut val = Vec::new();
        push_utf16z(&mut val, "Ok");
        let node = build_version_node_raw("Status", 1, 3, &val, &[]);
        s_children.extend_from_slice(&node);
        let table = build_version_node("040904B0", 1, &[], &s_children);
        let sfi = build_version_node("StringFileInfo", 1, &[], &table);
        let blob = build_version_node("VS_VERSION_INFO", 0, &[1, 2, 3, 4], &sfi);
        let pe = build_synthetic_pe(0x8664, 3, true, &blob);
        let parsed = parse_pe_version(&pe).expect("parse short root value");
        assert!(parsed.fixed.is_none());
        assert_eq!(parsed.strings.get("Status").map(String::as_str), Some("Ok"));

        // Empty StringTable headers count toward MAX_STRING_ENTRIES.
        let empty_table = build_version_node("040904B0", 1, &[], &[]);
        let mut many_tables = Vec::new();
        for _ in 0..=MAX_STRING_ENTRIES {
            many_tables.extend_from_slice(&empty_table);
            pad4(&mut many_tables);
        }
        let mut info = PeVersionInfo::default();
        let mut total_entries = 0usize;
        let err = parse_string_file_info(
            &many_tables,
            0,
            many_tables.len(),
            &mut info,
            &mut total_entries,
        )
        .expect_err("expected MAX_STRING_ENTRIES limit");
        assert!(matches!(err, PeError::TooLarge(_)));
    }
}
