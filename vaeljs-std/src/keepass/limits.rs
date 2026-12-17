//! Read-budget profiles for `vael:keepass`.
//!
//! Two profiles are exposed. `standard` is the default and is deliberately
//! tighter than the crate's library baseline. `trusted` is the crate's
//! `KdbxReadLimits::default()` ceiling. Both profiles enable
//! `allow_kdbx3`: neotales-keepass 0.1 refuses legacy KDBX 3 vaults by
//! default, and reading them was the pre-0.1 behavior VaelJS preserves. A
//! caller may only lower a profile; every field that raises a ceiling is
//! `VAEL_KEEPASS_INVALID`.

use neotales_keepass::KdbxReadLimits;

use super::error::{KeePassError, KeePassErrorCode};

/// Selected read-budget profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeePassLimitsProfile {
    /// Tightened default for ordinary local vaults.
    Standard,
    /// The crate's trusted-local ceiling (`KdbxReadLimits::default()`, plus
    /// legacy KDBX 3 reading; see the module docs).
    Trusted,
}

impl KeePassLimitsProfile {
    /// Parses the public option string.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "standard" => Some(Self::Standard),
            "trusted" => Some(Self::Trusted),
            _ => None,
        }
    }

    /// Returns this profile's ceilings.
    #[must_use]
    pub fn limits(self) -> Limits {
        match self {
            Self::Standard => Limits::standard(),
            Self::Trusted => Limits::trusted(),
        }
    }
}

/// Partial limit override. Every present field may only lower the profile.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KeePassLimits {
    /// Maximum complete input size.
    pub max_input_bytes: Option<u64>,
    /// Maximum outer-header size.
    pub max_header_bytes: Option<u64>,
    /// Maximum AES-KDF rounds.
    pub max_aes_kdf_rounds: Option<u64>,
    /// Maximum Argon2 memory in kibibytes.
    pub max_argon2_memory_kib: Option<u64>,
    /// Maximum Argon2 time cost.
    pub max_argon2_time: Option<u64>,
    /// Maximum Argon2 lanes.
    pub max_argon2_lanes: Option<u64>,
    /// Maximum Argon2 work.
    pub max_argon2_work_kib_passes: Option<u64>,
    /// Maximum decompressed payload bytes.
    pub max_decompressed_bytes: Option<u64>,
    /// Maximum block count.
    pub max_blocks: Option<u64>,
    /// Maximum individual block size.
    pub max_block_bytes: Option<u64>,
    /// Maximum XML characters.
    pub max_xml_chars: Option<u64>,
    /// Maximum XML depth.
    pub max_xml_depth: Option<u64>,
    /// Maximum binary-pool bytes.
    pub max_binary_bytes: Option<u64>,
    /// Maximum binary-pool record count.
    pub max_binary_records: Option<u64>,
    /// Maximum groups + live entries. History snapshots are excluded; they are
    /// bounded by `history_max_items` / `history_max_size`.
    pub max_entries: Option<u64>,
}

/// A resolved budget: the crate limits plus the adapter's entry cap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Limits passed to `KdbxFile::load` and `KdbxFile::save`.
    pub read: KdbxReadLimits,
    /// Adapter-level groups + live entries cap. History snapshots are not counted.
    pub max_entries: u64,
}

impl Limits {
    /// The tightened default profile.
    #[must_use]
    pub const fn standard() -> Self {
        Self {
            read: KdbxReadLimits {
                max_input_bytes: 32 * 1024 * 1024,
                max_header_bytes: 256 * 1024,
                max_aes_kdf_rounds: 2_000_000,
                max_argon2_memory_kib: 262_144,
                max_argon2_time: 16,
                max_argon2_lanes: 8,
                max_argon2_work_kib_passes: 1_048_576,
                max_decompressed_bytes: 32 * 1024 * 1024,
                max_blocks: 65_536,
                max_block_bytes: 1024 * 1024,
                max_xml_chars: 32 * 1024 * 1024,
                max_xml_depth: 64,
                // Fields added by neotales-keepass 0.1, tightened like the
                // rest of the standard profile (defaults are 500_000 nodes,
                // 64 attributes, 32 MiB per record, 16 MiB of custom icons,
                // and 1_024 public-custom-data entries).
                max_xml_nodes: 250_000,
                max_xml_attributes_per_element: 32,
                // Half of `max_input_bytes` so the binary pool, XML, and KDBX
                // framing of an accepted vault still fit in the save output cap.
                max_binary_bytes: 16 * 1024 * 1024,
                max_binary_record_bytes: 16 * 1024 * 1024,
                max_binary_records: 4096,
                max_custom_icons_bytes: 8 * 1024 * 1024,
                max_public_custom_data_entries: 512,
                allow_kdbx3: true,
            },
            max_entries: 100_000,
        }
    }

    /// The crate's trusted-local ceiling.
    #[must_use]
    pub fn trusted() -> Self {
        Self {
            read: KdbxReadLimits::default().with_kdbx3(true),
            max_entries: 1_000_000,
        }
    }

    /// Applies lower-only overrides to this profile.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_INVALID` for a zero value, a value above the
    /// profile, or a combination the crate rejects.
    pub fn apply(self, overrides: &KeePassLimits) -> Result<Self, KeePassError> {
        let mut limits = self;
        lower_u64(
            "limits.maxInputBytes",
            overrides.max_input_bytes,
            &mut limits.read.max_input_bytes,
            self.read.max_input_bytes,
        )?;
        lower_usize(
            "limits.maxHeaderBytes",
            overrides.max_header_bytes,
            &mut limits.read.max_header_bytes,
            self.read.max_header_bytes,
        )?;
        lower_u64(
            "limits.maxAesKdfRounds",
            overrides.max_aes_kdf_rounds,
            &mut limits.read.max_aes_kdf_rounds,
            self.read.max_aes_kdf_rounds,
        )?;
        lower_u32(
            "limits.maxArgon2MemoryKib",
            overrides.max_argon2_memory_kib,
            &mut limits.read.max_argon2_memory_kib,
            self.read.max_argon2_memory_kib,
        )?;
        lower_u32(
            "limits.maxArgon2Time",
            overrides.max_argon2_time,
            &mut limits.read.max_argon2_time,
            self.read.max_argon2_time,
        )?;
        lower_u32(
            "limits.maxArgon2Lanes",
            overrides.max_argon2_lanes,
            &mut limits.read.max_argon2_lanes,
            self.read.max_argon2_lanes,
        )?;
        lower_u64(
            "limits.maxArgon2WorkKibPasses",
            overrides.max_argon2_work_kib_passes,
            &mut limits.read.max_argon2_work_kib_passes,
            self.read.max_argon2_work_kib_passes,
        )?;
        lower_u64(
            "limits.maxDecompressedBytes",
            overrides.max_decompressed_bytes,
            &mut limits.read.max_decompressed_bytes,
            self.read.max_decompressed_bytes,
        )?;
        lower_u64(
            "limits.maxBlocks",
            overrides.max_blocks,
            &mut limits.read.max_blocks,
            self.read.max_blocks,
        )?;
        lower_usize(
            "limits.maxBlockBytes",
            overrides.max_block_bytes,
            &mut limits.read.max_block_bytes,
            self.read.max_block_bytes,
        )?;
        lower_u64(
            "limits.maxXmlChars",
            overrides.max_xml_chars,
            &mut limits.read.max_xml_chars,
            self.read.max_xml_chars,
        )?;
        lower_usize(
            "limits.maxXmlDepth",
            overrides.max_xml_depth,
            &mut limits.read.max_xml_depth,
            self.read.max_xml_depth,
        )?;
        lower_u64(
            "limits.maxBinaryBytes",
            overrides.max_binary_bytes,
            &mut limits.read.max_binary_bytes,
            self.read.max_binary_bytes,
        )?;
        // `max_binary_record_bytes` is not exposed in `KeePassLimits`, and
        // `KdbxReadLimits::validate()` rejects a per-record cap above the
        // pool cap. Clamp it so lowering `maxBinaryBytes` below the
        // profile's per-record cap (16 MiB standard / 32 MiB trusted) stays
        // valid instead of failing validation.
        limits.read.max_binary_record_bytes = limits
            .read
            .max_binary_record_bytes
            .min(usize::try_from(limits.read.max_binary_bytes).unwrap_or(usize::MAX));
        lower_usize(
            "limits.maxBinaryRecords",
            overrides.max_binary_records,
            &mut limits.read.max_binary_records,
            self.read.max_binary_records,
        )?;
        let max_entries = self.max_entries;
        if let Some(value) = overrides.max_entries {
            check_lower("limits.maxEntries", value, max_entries)?;
            limits.max_entries = value;
        }
        limits.read.validate().map_err(KeePassError::from_kdbx)?;
        Ok(limits)
    }
}

fn check_lower(name: &str, value: u64, maximum: u64) -> Result<(), KeePassError> {
    if value == 0 || value > maximum {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            format!("{name} may only lower the selected profile"),
        ));
    }
    Ok(())
}

fn lower_u64(
    name: &str,
    value: Option<u64>,
    target: &mut u64,
    maximum: u64,
) -> Result<(), KeePassError> {
    if let Some(value) = value {
        check_lower(name, value, maximum)?;
        *target = value;
    }
    Ok(())
}

fn lower_usize(
    name: &str,
    value: Option<u64>,
    target: &mut usize,
    maximum: usize,
) -> Result<(), KeePassError> {
    if let Some(value) = value {
        check_lower(name, value, u64::try_from(maximum).unwrap_or(u64::MAX))?;
        let value = usize::try_from(value).map_err(|_| {
            KeePassError::new(
                KeePassErrorCode::Invalid,
                format!("{name} exceeds the platform size limit"),
            )
        })?;
        *target = value;
    }
    Ok(())
}

fn lower_u32(
    name: &str,
    value: Option<u64>,
    target: &mut u32,
    maximum: u32,
) -> Result<(), KeePassError> {
    if let Some(value) = value {
        check_lower(name, value, u64::from(maximum))?;
        *target = u32::try_from(value).map_err(|_| {
            KeePassError::new(
                KeePassErrorCode::Invalid,
                format!("{name} exceeds the field width"),
            )
        })?;
    }
    Ok(())
}

/// Largest accepted master password, notes, custom field value, or OTP URI.
pub const MAX_SECRET_BYTES: usize = 64 * 1024;
/// Largest accepted title, username, URL, group name, field key, attachment name, or tag.
pub const MAX_SHORT_TEXT_BYTES: usize = 8 * 1024;
/// Largest accepted path argument in bytes.
pub const MAX_PATH_BYTES: usize = 4096;
/// Largest accepted search query in characters.
pub const MAX_QUERY_CHARS: usize = 256;
/// Largest accepted key-file size in bytes.
pub const MAX_KEY_FILE_BYTES: usize = 64 * 1024;
