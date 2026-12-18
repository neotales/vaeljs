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

/// Maps the `RT_VERSION` payload RVA to a file offset through the
/// RESOURCE section bounds established by [`resource_bounds`] — the
/// ONE shared mapping used by both the slice parser and the
/// seek-based parser.
///
/// The resource section is selected first (first section in table
/// order containing `rsrc_rva`, via [`resource_bounds`]), and the
/// payload offset is then derived purely as
/// `rsrc_file_offset + (data_rva - rsrc_rva)`, bounds-checked
/// against the resource region end. A generic first-matching-section
/// RVA scan is deliberately NOT used for the payload: with
/// overlapping sections it could select a different section than
/// the one that bounded the resource region, making the two parsers
/// produce different bytes (or different verdicts) for the same
/// malformed image.
fn resource_data_offset(
    rsrc_rva: u32,
    rsrc_base: usize,
    rsrc_end: usize,
    data_rva: u32,
    data_size: usize,
) -> Option<usize> {
    let delta = usize::try_from(data_rva.checked_sub(rsrc_rva)?).ok()?;
    let offset = rsrc_base.checked_add(delta)?;
    let end = offset.checked_add(data_size)?;
    if end > rsrc_end {
        return None;
    }
    Some(offset)
}

/// Bounds the resource directory region by ALL THREE authorities: the
/// declared `IMAGE_DATA_DIRECTORY[RESOURCE].Size`, the containing
/// section's `SizeOfRawData`, and the available slice/file length.
/// Returns `(file_offset, end)` with `end <= offset + declared_size`,
/// `end <= pointer_to_raw_data + size_of_raw_data`, and
/// `end <= available_len`. The full declared size must fit; partial
/// regions are rejected.
fn resource_bounds(
    sections: &[SectionHeader],
    rsrc_rva: u32,
    rsrc_size: u32,
    available_len: usize,
) -> Option<(usize, usize)> {
    let sec = sections.iter().find(|sec| {
        let span = sec.virtual_size.max(sec.size_of_raw_data);
        rsrc_rva >= sec.virtual_address
            && rsrc_rva
                .checked_sub(sec.virtual_address)
                .is_some_and(|delta| delta < span && delta < sec.size_of_raw_data)
    })?;
    let delta = (rsrc_rva - sec.virtual_address) as usize;
    let base = (sec.pointer_to_raw_data as usize).checked_add(delta)?;
    let declared_end = base.checked_add(rsrc_size as usize)?;
    let section_end =
        (sec.pointer_to_raw_data as usize).checked_add(sec.size_of_raw_data as usize)?;
    if declared_end > section_end || declared_end > available_len {
        return None;
    }
    Some((base, declared_end))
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
    let (rsrc_base, rsrc_end) = resource_bounds(&sections, rsrc_rva, rsrc_size, bytes.len())
        .ok_or(PeError::InvalidVersionResource(
            "resource directory exceeds section or file bounds",
        ))?;

    let (data_rva, data_size) = find_version_resource_data_entry(bytes, rsrc_base, rsrc_end)?;
    if data_size == 0 {
        return Err(PeError::MissingVersionResource);
    }
    let data_size_usize =
        usize::try_from(data_size).map_err(|_| PeError::TooLarge("version resource too large"))?;
    if data_size_usize > MAX_VERSION_RESOURCE_BYTES {
        return Err(PeError::TooLarge("RT_VERSION exceeds 1 MiB"));
    }
    // Shared resource-section-first mapping (see
    // `resource_data_offset`): the payload must lie inside the
    // bounded resource region (declared size, section raw size, and
    // file length), not merely inside some section or the slice.
    let data_offset =
        resource_data_offset(rsrc_rva, rsrc_base, rsrc_end, data_rva, data_size_usize).ok_or(
            PeError::InvalidVersionResource("RT_VERSION data outside resource bounds"),
        )?;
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

fn read_rsrc_dir_entries(
    bytes: &[u8],
    dir_offset: usize,
    limit: usize,
) -> Result<Vec<RsrcDirEntry>, PeError> {
    let limit = limit.min(bytes.len());
    if dir_offset.checked_add(16).is_none_or(|end| end > limit) {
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
    if entries_end > limit {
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

fn find_version_resource_data_entry(
    bytes: &[u8],
    rsrc_base: usize,
    limit: usize,
) -> Result<(u32, u32), PeError> {
    let limit = limit.min(bytes.len());
    let level1 = read_rsrc_dir_entries(bytes, rsrc_base, limit)?;
    let type_entry = level1
        .into_iter()
        .find(|e| (e.name_or_id & 0x8000_0000) == 0 && e.name_or_id == RT_VERSION)
        .ok_or(PeError::MissingVersionResource)?;

    let name_dir = subdir_offset(rsrc_base, type_entry.offset_to_data)?;
    let level2 = read_rsrc_dir_entries(bytes, name_dir, limit)?;
    let name_entry = level2
        .into_iter()
        .next()
        .ok_or(PeError::MissingVersionResource)?;

    let lang_dir = subdir_offset(rsrc_base, name_entry.offset_to_data)?;
    let level3 = read_rsrc_dir_entries(bytes, lang_dir, limit)?;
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
    if data_entry_off.checked_add(16).is_none_or(|end| end > limit) {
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
    /// Raw `wType` word: `1` = text (UTF-16-unit-counted value
    /// length), `0` = binary (byte-counted). String-table string
    /// nodes must enforce the UTF-16 interpretation regardless.
    w_type: u16,
    key: String,
    value_start: usize,
}

fn read_node_header(bytes: &[u8], start: usize, parent_end: usize) -> Result<NodeHeader, PeError> {
    if start + 6 > parent_end {
        return Err(PeError::InvalidVersionResource("truncated version node"));
    }
    let w_length = read_u16_le(bytes, start).unwrap_or(0) as usize;
    let w_value_length = read_u16_le(bytes, start + 2).unwrap_or(0) as usize;
    let w_type = read_u16_le(bytes, start + 4).unwrap_or(0);
    if w_length < 6 {
        return Err(PeError::InvalidVersionResource(
            "invalid version node length",
        ));
    }
    let end = start
        .checked_add(w_length)
        .ok_or(PeError::InvalidVersionResource("node length overflow"))?;
    // Reject (never clamp) a node whose declared length exceeds its
    // parent's bounds: clamping would silently parse bytes belonging
    // to a sibling/parent structure as this node's children.
    if end > parent_end {
        return Err(PeError::InvalidVersionResource(
            "version node length exceeds parent bounds",
        ));
    }
    let (key, after_key) = read_utf16z(bytes, start + 6, end)?;
    let value_start =
        align4(after_key).ok_or(PeError::InvalidVersionResource("alignment overflow"))?;
    if value_start > end {
        return Err(PeError::InvalidVersionResource(
            "version node value starts beyond node end",
        ));
    }
    // Reject (never clamp) an oversized `wValueLength`: for text
    // nodes (`wType == 1`, e.g. String values) the length counts
    // UTF-16 code units, so it scales to bytes by two; for binary
    // nodes (`wType == 0`, including the `VS_VERSIONINFO` root) it
    // already counts bytes. Either way the declared value bytes
    // must fit inside this node's own end.
    let value_bytes = if w_type == 1 {
        w_value_length.checked_mul(2)
    } else {
        Some(w_value_length)
    }
    .ok_or(PeError::InvalidVersionResource(
        "version node value length overflow",
    ))?;
    if value_start
        .checked_add(value_bytes)
        .is_none_or(|value_end| value_end > end)
    {
        return Err(PeError::InvalidVersionResource(
            "version node value length exceeds node bounds",
        ));
    }
    Ok(NodeHeader {
        end,
        value_length: w_value_length,
        w_type,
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
    // The root's binary payload (`VS_FIXEDFILEINFO`) is byte-counted:
    // when `wValueLength > 0` its `wType` MUST be 0 (binary), so the
    // byte-count length interpretation below matches `wType` strictly.
    if root.value_length > 0 && root.w_type != 0 {
        return Err(PeError::InvalidVersionResource(
            "VS_VERSION_INFO wType must be 0 (binary) when it carries a value",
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
            // String-table nodes MUST be text (`wType == 1`) with a
            // UTF-16-unit-counted `wValueLength`, enforced
            // REGARDLESS of the declared type: a `wType == 0` node
            // here (byte-counted length) or a `wValueLength * 2`
            // that overruns this node's own bounds is a hard error —
            // never silently clamp the unit count to the node size
            // and decode bytes belonging to padding/siblings.
            if item.w_type != 1 {
                return Err(PeError::InvalidVersionResource(
                    "version string node wType must be 1 (text)",
                ));
            }
            let value_bytes =
                item.value_length
                    .checked_mul(2)
                    .ok_or(PeError::InvalidVersionResource(
                        "version string value length overflow",
                    ))?;
            if value_bytes > item.end.saturating_sub(item.value_start) {
                return Err(PeError::InvalidVersionResource(
                    "version string value length exceeds node bounds",
                ));
            }
            let unit_count = item.value_length;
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
            // `Translation` payloads are binary (4-byte
            // lang+codepage pairs): `wType` MUST be 0 so its
            // byte-counted `wValueLength` is interpreted strictly.
            if item.w_type != 0 {
                return Err(PeError::InvalidVersionResource(
                    "Translation wType must be 0 (binary)",
                ));
            }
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

#[cfg(feature = "win32-pe")]
mod win32_extras {
    use std::collections::BTreeMap;
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};
    use std::path::Path;

    use super::{
        IMAGE_DIRECTORY_ENTRY_RESOURCE, IMAGE_DOS_SIGNATURE, IMAGE_NT_OPTIONAL_HDR32_MAGIC,
        IMAGE_NT_OPTIONAL_HDR64_MAGIC, IMAGE_NT_SIGNATURE, MAX_PE_BYTES, MAX_SECTIONS,
        MAX_VERSION_RESOURCE_BYTES, PeError, PeVersionInfo, SectionHeader,
        find_version_resource_data_entry, machine_to_arch, parse_pe_version, parse_vs_version_info,
        read_u16_le, read_u32_le, resource_bounds, resource_data_offset,
    };
    use crate::win32::Win32Error;

    /// Options controlling Windows Authenticode signature verification via
    /// [`verify_signature`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct VerifySignatureOptions {
        /// Whether to perform certificate revocation checks (`true` by default).
        pub revocation_check: bool,
        /// Whether to disable MD2/MD4 weak signature algorithms (`true` by default).
        pub disable_weak_hashes: bool,
    }

    impl Default for VerifySignatureOptions {
        fn default() -> Self {
            Self {
                revocation_check: true,
                disable_weak_hashes: true,
            }
        }
    }

    /// Result of Windows Authenticode signature verification.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SignatureInfo {
        /// `true` when `WinVerifyTrust` returned `ERROR_SUCCESS` (`0`).
        pub valid: bool,
        /// Raw `LONG` status returned by `WinVerifyTrust` (`0` = trusted).
        pub status_code: i32,
        /// Signer certificate subject common/display name, when embedded.
        pub subject: Option<String>,
        /// Signer certificate issuer display name, when embedded.
        pub issuer: Option<String>,
        /// Lowercase SHA-1 certificate thumbprint hex string, when embedded.
        pub thumbprint_sha1: Option<String>,
    }

    /// Returns `true` when running on Windows where `WinVerifyTrust` is available.
    ///
    /// Note: this gates only Authenticode *signature verification*.
    /// `parseVersionInfo` / `readVersionInfo` are portable pure-Rust
    /// parsers available on every OS; use [`can_verify_signature`]
    /// (currently the same condition) to guard signature checks
    /// explicitly.
    #[must_use]
    pub const fn is_available() -> bool {
        cfg!(all(target_os = "windows", feature = "win32"))
    }

    /// Returns `true` when Authenticode signature verification
    /// (`verify_signature`) is available on this host. Portable PE
    /// parsing never depends on this.
    #[must_use]
    pub const fn can_verify_signature() -> bool {
        cfg!(all(target_os = "windows", feature = "win32"))
    }

    fn map_io_error(err: &std::io::Error) -> Win32Error {
        match err.kind() {
            std::io::ErrorKind::NotFound => Win32Error::NotFound,
            std::io::ErrorKind::PermissionDenied => Win32Error::AccessDenied,
            std::io::ErrorKind::InvalidInput => Win32Error::InvalidArgument(err.to_string()),
            _ => Win32Error::System {
                code: err.raw_os_error().map_or(0, |c| c as u32),
                message: err.to_string(),
            },
        }
    }

    fn map_pe_error(err: PeError) -> Win32Error {
        match err {
            PeError::TooLarge(msg) => Win32Error::LimitExceeded(msg.to_owned()),
            PeError::MissingVersionResource => Win32Error::NotFound,
            PeError::InvalidHeader(msg) | PeError::InvalidVersionResource(msg) => {
                Win32Error::InvalidArgument(msg.to_owned())
            }
        }
    }

    fn read_exact_at(file: &mut File, offset: u64, buf: &mut [u8]) -> Result<(), PeError> {
        file.seek(SeekFrom::Start(offset))
            .map_err(|_| PeError::InvalidHeader("seek failed"))?;
        file.read_exact(buf)
            .map_err(|_| PeError::InvalidHeader("truncated PE file"))
    }

    /// Seek-based fast path: reads only the DOS/COFF/optional headers,
    /// the section table, and the `.rsrc` section (bounded by the data
    /// directory size) rather than the whole ≤64 MiB image.
    fn read_version_info_seeked(file: &mut File, meta_len: u64) -> Result<PeVersionInfo, PeError> {
        let meta = usize::try_from(meta_len)
            .map_err(|_| PeError::TooLarge("PE file exceeds 64 MiB limit"))?;
        if meta < 64 {
            return Err(PeError::InvalidHeader("truncated DOS header"));
        }
        let mut dos = [0u8; 64];
        read_exact_at(file, 0, &mut dos)?;
        if read_u16_le(&dos, 0) != Some(IMAGE_DOS_SIGNATURE) {
            return Err(PeError::InvalidHeader("missing MZ signature"));
        }
        let e_lfanew = usize::try_from(read_u32_le(&dos, 0x3C).unwrap_or(0))
            .map_err(|_| PeError::InvalidHeader("invalid e_lfanew"))?;
        if e_lfanew < 64 || e_lfanew.saturating_add(24) > meta {
            return Err(PeError::InvalidHeader("e_lfanew out of bounds"));
        }
        let mut nt = [0u8; 24];
        read_exact_at(file, e_lfanew as u64, &mut nt)?;
        if read_u32_le(&nt, 0) != Some(IMAGE_NT_SIGNATURE) {
            return Err(PeError::InvalidHeader("missing PE signature"));
        }
        let machine = read_u16_le(&nt, 4).unwrap_or(0);
        let num_sections = read_u16_le(&nt, 6).unwrap_or(0) as usize;
        if num_sections > MAX_SECTIONS {
            return Err(PeError::TooLarge("too many COFF sections"));
        }
        let size_of_optional = read_u16_le(&nt, 20).unwrap_or(0) as usize;
        let opt_off = e_lfanew + 24;
        if opt_off.saturating_add(size_of_optional) > meta || size_of_optional < 70 {
            return Err(PeError::InvalidHeader("truncated optional header"));
        }
        let mut opt = vec![0u8; size_of_optional];
        read_exact_at(file, opt_off as u64, &mut opt)?;
        let (data_dir_rel, num_rva_rel) = match read_u16_le(&opt, 0) {
            Some(IMAGE_NT_OPTIONAL_HDR32_MAGIC) => (96usize, 92usize),
            Some(IMAGE_NT_OPTIONAL_HDR64_MAGIC) => (112usize, 108usize),
            _ => return Err(PeError::InvalidHeader("unsupported PE optional magic")),
        };
        if size_of_optional < data_dir_rel {
            return Err(PeError::InvalidHeader("optional header too small"));
        }
        let subsystem = read_u16_le(&opt, 68).unwrap_or(0);
        let num_rva_and_sizes = read_u32_le(&opt, num_rva_rel).unwrap_or(0) as usize;
        let (rsrc_rva, rsrc_size) = if num_rva_and_sizes > IMAGE_DIRECTORY_ENTRY_RESOURCE {
            let dir_off = data_dir_rel + IMAGE_DIRECTORY_ENTRY_RESOURCE * 8;
            (
                read_u32_le(&opt, dir_off).unwrap_or(0),
                read_u32_le(&opt, dir_off + 4).unwrap_or(0),
            )
        } else {
            (0, 0)
        };
        if rsrc_rva == 0 || rsrc_size == 0 {
            return Err(PeError::MissingVersionResource);
        }
        let sec_off = opt_off + size_of_optional;
        let sec_bytes_len = num_sections
            .checked_mul(40)
            .ok_or(PeError::InvalidHeader("section table overflow"))?;
        if sec_off.saturating_add(sec_bytes_len) > meta {
            return Err(PeError::InvalidHeader("truncated section headers"));
        }
        let mut sec_bytes = vec![0u8; sec_bytes_len];
        if sec_bytes_len > 0 {
            read_exact_at(file, sec_off as u64, &mut sec_bytes)?;
        }
        let mut sections = Vec::with_capacity(num_sections);
        for i in 0..num_sections {
            let off = i * 40;
            sections.push(SectionHeader {
                virtual_size: read_u32_le(&sec_bytes, off + 8).unwrap_or(0),
                virtual_address: read_u32_le(&sec_bytes, off + 12).unwrap_or(0),
                size_of_raw_data: read_u32_le(&sec_bytes, off + 16).unwrap_or(0),
                pointer_to_raw_data: read_u32_le(&sec_bytes, off + 20).unwrap_or(0),
            });
        }
        // Bound the resource region by declared size, section raw
        // size, and file length — the same rule as the slice parser.
        let (rsrc_file_off, rsrc_end) = resource_bounds(&sections, rsrc_rva, rsrc_size, meta)
            .ok_or(PeError::InvalidVersionResource(
                "resource directory exceeds section or file bounds",
            ))?;
        let rsrc_len = rsrc_end - rsrc_file_off;
        if rsrc_len > MAX_PE_BYTES {
            return Err(PeError::InvalidHeader("truncated resource section"));
        }
        let mut section_bytes = vec![0u8; rsrc_len];
        read_exact_at(file, rsrc_file_off as u64, &mut section_bytes)?;

        // Resource-directory offsets are relative to the section start.
        let (data_rva, data_size) =
            find_version_resource_data_entry(&section_bytes, 0, section_bytes.len())?;
        if data_size == 0 {
            return Err(PeError::MissingVersionResource);
        }
        let data_size_usize = usize::try_from(data_size)
            .map_err(|_| PeError::TooLarge("version resource too large"))?;
        if data_size_usize > MAX_VERSION_RESOURCE_BYTES {
            return Err(PeError::TooLarge("RT_VERSION exceeds 1 MiB"));
        }
        // Same shared resource-section-first mapping as the slice
        // parser: derive the payload file offset from the resource
        // bounds, then translate it into the already-read resource
        // region buffer. Overlapping sections can therefore never
        // make the two parsers disagree.
        let data_offset =
            resource_data_offset(rsrc_rva, rsrc_file_off, rsrc_end, data_rva, data_size_usize)
                .ok_or(PeError::InvalidVersionResource(
                    "RT_VERSION data outside resource bounds",
                ))?;
        let rel = data_offset
            .checked_sub(rsrc_file_off)
            .ok_or(PeError::InvalidVersionResource("invalid data RVA"))?;
        let resource_bytes = section_bytes
            .get(rel..rel.saturating_add(data_size_usize))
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

    /// Opens `path` read-only WITHOUT ever blocking on a FIFO: on
    /// Unix the open uses `O_NONBLOCK | O_CLOEXEC`, and the opened
    /// handle is immediately `fstat`-checked via `metadata()` —
    /// non-regular files (FIFOs, sockets, devices, directories) are
    /// rejected with `InvalidInput` BEFORE any `read()`, so a FIFO
    /// can neither block a sync caller nor pin an async worker. On
    /// Windows the handle must additionally report
    /// `GetFileType == FILE_TYPE_DISK` (any Windows build).
    fn open_regular_file(path: &Path) -> Result<File, Win32Error> {
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
        }
        let file = opts.open(path).map_err(|e| map_io_error(&e))?;
        let meta = file.metadata().map_err(|e| map_io_error(&e))?;
        if !meta.file_type().is_file() {
            return Err(Win32Error::InvalidArgument(
                "PE path is not a regular file".to_owned(),
            ));
        }
        #[cfg(windows)]
        {
            // Explicit `GetFileType(handle) == FILE_TYPE_DISK` check
            // via the crate-root scoped helper (this module tree
            // forbids `unsafe_code` when the `win32` feature is off,
            // and `windows-sys` is not enabled in standalone
            // `win32-pe` builds): pipes, devices, and FIFOs are
            // rejected consistently with Unix.
            if !crate::windows_file_is_regular_disk(&file) {
                return Err(Win32Error::InvalidArgument(
                    "PE path is not a regular file".to_owned(),
                ));
            }
        }
        Ok(file)
    }

    /// Reads up to [`MAX_PE_BYTES`] from `path` and parses PE `VS_VERSIONINFO`
    /// metadata. Works on all operating systems.
    ///
    /// # Errors
    ///
    /// Returns [`Win32Error`] if `path` is invalid, unreadable, exceeds
    /// [`MAX_PE_BYTES`], or lacks valid PE version metadata.
    pub fn read_version_info(path: &Path) -> Result<PeVersionInfo, Win32Error> {
        let raw_str = path
            .to_str()
            .ok_or_else(|| Win32Error::InvalidArgument("PE path must be valid UTF-8".to_owned()))?;
        if raw_str.is_empty() || raw_str.contains('\0') {
            return Err(Win32Error::InvalidArgument(
                "PE path must be non-empty without NUL bytes".to_owned(),
            ));
        }

        let mut file = open_regular_file(path)?;
        let meta_len = file.metadata().map_err(|e| map_io_error(&e))?.len();
        if meta_len > MAX_PE_BYTES as u64 {
            return Err(Win32Error::LimitExceeded(
                "PE file exceeds 64 MiB limit".to_owned(),
            ));
        }

        // Fast path: seek to the headers and read only the `.rsrc`
        // section instead of the whole image. Any inconsistency falls
        // back to the bounded whole-file parse below.
        if let Ok(info) = read_version_info_seeked(&mut file, meta_len) {
            return Ok(info);
        }
        file.seek(SeekFrom::Start(0))
            .map_err(|e| map_io_error(&e))?;
        let mut buf = Vec::with_capacity(usize::try_from(meta_len).unwrap_or(0));
        let mut limited = (&mut file).take((MAX_PE_BYTES as u64) + 1);
        limited
            .read_to_end(&mut buf)
            .map_err(|e| map_io_error(&e))?;
        if buf.len() > MAX_PE_BYTES {
            return Err(Win32Error::LimitExceeded(
                "PE file exceeds 64 MiB limit".to_owned(),
            ));
        }
        parse_pe_version(&buf).map_err(map_pe_error)
    }

    /// Verifies the Windows Authenticode signature of `path` using
    /// `WinVerifyTrust`, keeping the `WTD_STATEACTION_VERIFY` state open
    /// while signer metadata is read from its provider data
    /// (`WTHelperProvDataFromStateData`), so metadata always describes
    /// the exact verified signature.
    ///
    /// # Errors
    ///
    /// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
    /// [`Win32Error::InvalidArgument`] if `path` is empty or contains NUL bytes.
    pub fn verify_signature(
        path: &Path,
        options: VerifySignatureOptions,
    ) -> Result<SignatureInfo, Win32Error> {
        let raw_str = path
            .to_str()
            .ok_or_else(|| Win32Error::InvalidArgument("PE path must be valid UTF-8".to_owned()))?;
        if raw_str.is_empty() || raw_str.contains('\0') {
            return Err(Win32Error::InvalidArgument(
                "PE path must be non-empty without NUL bytes".to_owned(),
            ));
        }
        #[cfg(all(target_os = "windows", feature = "win32"))]
        {
            win_impl::verify_signature(raw_str, options)
        }
        #[cfg(not(all(target_os = "windows", feature = "win32")))]
        {
            let _ = options;
            Err(Win32Error::UnsupportedPlatform)
        }
    }

    #[cfg(all(target_os = "windows", feature = "win32"))]
    #[allow(unsafe_code)]
    mod win_impl {
        use std::ptr;

        use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND};
        use windows_sys::Win32::Security::Cryptography::{
            CERT_CONTEXT, CERT_NAME_ISSUER_FLAG, CERT_NAME_SIMPLE_DISPLAY_TYPE,
            CERT_SHA1_HASH_PROP_ID, CertGetCertificateContextProperty, CertGetNameStringW,
        };
        use windows_sys::Win32::Security::WinTrust::{
            WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
            WTD_CHOICE_FILE, WTD_DISABLE_MD2_MD4, WTD_REVOCATION_CHECK_CHAIN,
            WTD_REVOCATION_CHECK_NONE, WTD_REVOKE_NONE, WTD_REVOKE_WHOLECHAIN,
            WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTD_UICONTEXT_EXECUTE,
            WinVerifyTrust,
        };

        use super::{SignatureInfo, VerifySignatureOptions, map_io_error};
        use crate::win32::{Win32Error, to_wide_nul};

        struct WvtStateGuard {
            action: windows_sys::core::GUID,
            data: WINTRUST_DATA,
            active: bool,
        }

        impl Drop for WvtStateGuard {
            fn drop(&mut self) {
                if self.active {
                    self.data.dwStateAction = WTD_STATEACTION_CLOSE;
                    // SAFETY: `action` and `data` were initialized for `WTD_STATEACTION_VERIFY`.
                    unsafe {
                        WinVerifyTrust(
                            ptr::null_mut(),
                            &raw mut self.action,
                            (&raw mut self.data).cast(),
                        );
                    }
                }
            }
        }

        fn cert_display_name(ctx: *const CERT_CONTEXT, flags: u32) -> Option<String> {
            // SAFETY: `ctx` is a valid `CERT_CONTEXT` pointer.
            let len = unsafe {
                CertGetNameStringW(
                    ctx,
                    CERT_NAME_SIMPLE_DISPLAY_TYPE,
                    flags,
                    ptr::null(),
                    ptr::null_mut(),
                    0,
                )
            };
            if len <= 1 {
                return None;
            }
            let cap = usize::try_from(len).ok()?.min(4096);
            let mut buf = vec![0u16; cap];
            // SAFETY: `buf` holds `cap` `u16` elements.
            let written = unsafe {
                CertGetNameStringW(
                    ctx,
                    CERT_NAME_SIMPLE_DISPLAY_TYPE,
                    flags,
                    ptr::null(),
                    buf.as_mut_ptr(),
                    u32::try_from(buf.len()).unwrap_or(0),
                )
            };
            if written <= 1 {
                return None;
            }
            let n = usize::try_from(written - 1).unwrap_or(0).min(buf.len());
            Some(String::from_utf16_lossy(&buf[..n]))
        }

        fn cert_sha1_thumbprint(ctx: *const CERT_CONTEXT) -> Option<String> {
            let mut hash = [0u8; 20];
            let mut cb = u32::try_from(hash.len()).unwrap_or(20);
            // SAFETY: `hash` has 20 writable bytes.
            let ok = unsafe {
                CertGetCertificateContextProperty(
                    ctx,
                    CERT_SHA1_HASH_PROP_ID,
                    hash.as_mut_ptr().cast(),
                    &raw mut cb,
                )
            };
            if ok == 0 || cb != 20 {
                return None;
            }
            let mut hex = String::with_capacity(40);
            for b in hash {
                use std::fmt::Write as _;
                let _ = write!(&mut hex, "{b:02x}");
            }
            Some(hex)
        }

        /// Extracts signer metadata from the EXACT provider data bound
        /// to the still-open `WTD_STATEACTION_VERIFY` state
        /// (`hWVTStateData`), never by re-opening the pathname: the
        /// signer certificate returned here is the one `WinVerifyTrust`
        /// actually verified for the opened file.
        fn extract_signer_details_from_state(
            state_data: windows_sys::Win32::Foundation::HANDLE,
        ) -> (Option<String>, Option<String>, Option<String>) {
            use windows_sys::Win32::Security::WinTrust::{
                WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain,
                WTHelperProvDataFromStateData,
            };

            if state_data.is_null() {
                return (None, None, None);
            }
            // SAFETY: `state_data` is the live `hWVTStateData` from the
            // `WTD_STATEACTION_VERIFY` call, closed only by the guard's
            // later `WTD_STATEACTION_CLOSE`.
            let prov_data = unsafe { WTHelperProvDataFromStateData(state_data) };
            if prov_data.is_null() {
                return (None, None, None);
            }
            // SAFETY: `prov_data` is a valid CRYPT_PROVIDER_DATA owned
            // by the open verification state.
            let signer = unsafe { WTHelperGetProvSignerFromChain(prov_data, 0, 0, 0) };
            if signer.is_null() {
                return (None, None, None);
            }
            // SAFETY: `signer` is a valid CRYPT_PROVIDER_SGNR from the chain.
            let prov_cert = unsafe { WTHelperGetProvCertFromChain(signer, 0) };
            if prov_cert.is_null() {
                return (None, None, None);
            }
            // SAFETY: `prov_cert` is a valid CRYPT_PROVIDER_CERT; `pCert`
            // is the PCCERT_CONTEXT of the verified signer certificate.
            // It is owned by the provider data and must NOT be freed here.
            let cert_ctx = unsafe { (*prov_cert).pCert };
            if cert_ctx.is_null() {
                return (None, None, None);
            }
            let subject = cert_display_name(cert_ctx, 0);
            let issuer = cert_display_name(cert_ctx, CERT_NAME_ISSUER_FLAG);
            let thumbprint_sha1 = cert_sha1_thumbprint(cert_ctx);
            (subject, issuer, thumbprint_sha1)
        }

        pub(super) fn verify_signature(
            path: &str,
            options: VerifySignatureOptions,
        ) -> Result<SignatureInfo, Win32Error> {
            std::fs::metadata(path).map_err(|e| map_io_error(&e))?;
            let wide_path = to_wide_nul(path)?;
            // Open the exact disk file and pass its HANDLE to
            // WinVerifyTrust (`WINTRUST_FILE_INFO.hFile`) after the
            // FILE_TYPE_DISK check, so verification binds to the
            // already-validated handle instead of re-resolving the
            // pathname at verify time (TOCTOU-safe). `file` stays
            // alive until after the guard closes the WVT state.
            let file = std::fs::File::open(path).map_err(|e| map_io_error(&e))?;
            if !crate::windows_file_is_regular_disk(&file) {
                return Err(Win32Error::InvalidArgument(
                    "PE path is not a regular file".to_owned(),
                ));
            }
            let h_file = {
                use std::os::windows::io::AsRawHandle as _;
                file.as_raw_handle()
            };
            let mut file_info = WINTRUST_FILE_INFO {
                cbStruct: u32::try_from(std::mem::size_of::<WINTRUST_FILE_INFO>()).unwrap_or(0),
                pcwszFilePath: wide_path.as_ptr(),
                hFile: h_file,
                pgKnownSubject: ptr::null_mut(),
            };
            let mut prov_flags = if options.revocation_check {
                WTD_REVOCATION_CHECK_CHAIN
            } else {
                WTD_REVOCATION_CHECK_NONE
            };
            if options.disable_weak_hashes {
                prov_flags |= WTD_DISABLE_MD2_MD4;
            }
            let data = WINTRUST_DATA {
                cbStruct: u32::try_from(std::mem::size_of::<WINTRUST_DATA>()).unwrap_or(0),
                pPolicyCallbackData: ptr::null_mut(),
                pSIPClientData: ptr::null_mut(),
                dwUIChoice: WTD_UI_NONE,
                fdwRevocationChecks: if options.revocation_check {
                    WTD_REVOKE_WHOLECHAIN
                } else {
                    WTD_REVOKE_NONE
                },
                dwUnionChoice: WTD_CHOICE_FILE,
                Anonymous: WINTRUST_DATA_0 {
                    pFile: &raw mut file_info,
                },
                dwStateAction: WTD_STATEACTION_VERIFY,
                hWVTStateData: ptr::null_mut(),
                pwszURLReference: ptr::null_mut(),
                dwProvFlags: prov_flags,
                dwUIContext: WTD_UICONTEXT_EXECUTE,
                pSignatureSettings: ptr::null_mut(),
            };
            let mut guard = WvtStateGuard {
                action: WINTRUST_ACTION_GENERIC_VERIFY_V2,
                data,
                active: true,
            };
            let hwnd: HWND = ptr::null_mut();
            // SAFETY: `guard.action`, `guard.data`, `file_info`, and `wide_path` all remain pinned on stack for the call and `Drop` closes `hWVTStateData`.
            let status_code = unsafe {
                WinVerifyTrust(hwnd, &raw mut guard.action, (&raw mut guard.data).cast())
            };
            // Inspect signer metadata while the VERIFY state is still
            // open (the guard closes it afterwards with
            // WTD_STATEACTION_CLOSE); the provider data is bound to
            // the exact file `WinVerifyTrust` verified.
            let (subject, issuer, thumbprint_sha1) =
                extract_signer_details_from_state(guard.data.hWVTStateData);
            Ok(SignatureInfo {
                valid: status_code == ERROR_SUCCESS as i32,
                status_code,
                subject,
                issuer,
                thumbprint_sha1,
            })
        }
    }
}

#[cfg(feature = "win32-pe")]
pub use win32_extras::{
    SignatureInfo, VerifySignatureOptions, can_verify_signature, is_available, read_version_info,
    verify_signature,
};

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

    #[test]
    fn version_node_length_exceeding_parent_is_rejected_not_clamped() {
        // A child node whose declared wLength runs past its parent's
        // end is a format error, never silently clamped to the
        // parent bound.
        let mut node = build_version_node("StringFileInfo", 1, &[], &[]);
        let parent_end = node.len();
        node[0..2].copy_from_slice(&u16::MAX.to_le_bytes());
        let err = match read_node_header(&node, 0, parent_end) {
            Ok(_) => panic!("oversized node length must be rejected"),
            Err(err) => err,
        };
        assert!(matches!(err, PeError::InvalidVersionResource(_)), "{err:?}");
        // The unmodified node parses with end == parent_end.
        let ok = build_version_node("StringFileInfo", 1, &[], &[]);
        let header = read_node_header(&ok, 0, ok.len()).expect("valid node parses");
        assert_eq!(header.end, ok.len());
    }

    #[test]
    fn version_node_oversized_value_length_is_rejected_not_clamped() {
        // Root (`wType` 0, byte-counted): declared value length far
        // beyond the node's own end is rejected, never clamped to
        // the node end or skipped past it.
        let root = build_version_node_raw("VS_VERSION_INFO", 0, 60_000, &[1, 2, 3, 4], &[]);
        let err = match read_node_header(&root, 0, root.len()) {
            Ok(_) => panic!("oversized root wValueLength must be rejected"),
            Err(err) => err,
        };
        assert!(matches!(err, PeError::InvalidVersionResource(_)), "{err:?}");
        // Text child (`wType` 1, UTF-16-unit-counted): the scaled
        // byte length must likewise fit inside the node.
        let mut val = Vec::new();
        push_utf16z(&mut val, "Ok");
        let child = build_version_node_raw("Status", 1, 60_000, &val, &[]);
        let err = match read_node_header(&child, 0, child.len()) {
            Ok(_) => panic!("oversized child wValueLength must be rejected"),
            Err(err) => err,
        };
        assert!(matches!(err, PeError::InvalidVersionResource(_)), "{err:?}");
        // A well-formed root + child still parse end-to-end.
        let blob = build_synthetic_vs_version_info();
        let pe = build_synthetic_pe(0x8664, 3, true, &blob);
        assert!(parse_pe_version(&pe).is_ok());
    }

    #[cfg(all(unix, feature = "win32-pe"))]
    #[test]
    fn read_version_info_rejects_fifo_without_blocking() {
        let dir = std::env::temp_dir().join(format!(
            "vael-pe-fifo-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let fifo = dir.join("probe.exe");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if made {
            let err = read_version_info(&fifo).expect_err("FIFO must be rejected before reading");
            assert!(
                matches!(err, crate::win32::Win32Error::InvalidArgument(_)),
                "expected InvalidArgument, got {err:?}"
            );
            let _ = std::fs::remove_file(&fifo);
        }
        let _ = std::fs::remove_dir(&dir);
    }
}
