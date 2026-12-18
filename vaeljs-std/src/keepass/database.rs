//! Engine-neutral KeePass document operations for `vael:keepass`.
//!
//! This module owns the document model, redacted snapshots, reveal helpers,
//! tree edits, recycle/purge policy, history trimming, binary-pool compaction,
//! merge, search, and byte `open`/`save`. It has no path strings and no engine
//! types. Retained credentials and bound paths live on
//! [`super::HandleEntry`], not on the vault document itself.

use std::collections::BTreeMap;
use std::fmt;
use std::io::Cursor;
use std::time::{SystemTime, UNIX_EPOCH};

use neotales_keepass::{
    Attachment, BinaryPool, Comparison, DeletedObject, Entry, Field, Group, Kdbx3WriteOptions,
    KdbxCompression, KdbxCredentials, KdbxFile, KdbxKdf, KdbxOuterCipher, KdbxSourceFormat,
    KdbxTimestamp, KdbxUuid, KdbxWriteOptions, KeePassDatabase, KeePassMeta, KeePassTimes,
    MergeStrategy, PathOptions, ProtectedValue,
};
use zeroize::Zeroize;

use super::error::{KeePassError, KeePassErrorCode};
use super::limits::{
    Limits, MAX_PATH_BYTES, MAX_QUERY_CHARS, MAX_SECRET_BYTES, MAX_SHORT_TEXT_BYTES,
};
use super::otp::{self, OtpConfig};
use super::uuid;
use neotales_keepass::{
    OtpAlgorithm, OtpDigits, OtpEncoder, OtpKind, OtpUri, OtpUriParams, PathError,
};

/// Standard entry field keys that are projected onto `Entry` properties.
const STANDARD_KEYS: [&str; 5] = ["Title", "UserName", "Password", "URL", "Notes"];

/// Placeholder title used in snapshots and paths when `meta.protectTitle` is set.
const PROTECTED_TITLE: &str = "[protected]";

/// A redacted protected field.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProtectedField {
    /// Plaintext length in bytes.
    pub length: usize,
}

/// A plain custom field.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlainField {
    /// Field key.
    pub key: String,
    /// Field value.
    pub value: String,
}

/// A snapshot custom field: either plain or protected.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FieldInfo {
    /// A non-protected field with its value.
    Plain {
        /// Field key.
        key: String,
        /// Field value.
        value: String,
    },
    /// A protected field with only its length.
    Protected {
        /// Field key.
        key: String,
        /// Plaintext length.
        length: usize,
    },
}

/// Attachment metadata. Bytes are available through `revealAttachment`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttachmentInfo {
    /// Filename.
    pub name: String,
    /// Whether the inner stream protects the bytes.
    pub protected: bool,
    /// Plaintext length.
    pub length: usize,
}

/// KeePass timestamps in Unix milliseconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeePassTimesInfo {
    /// Creation time.
    pub created: i64,
    /// Last modification time.
    pub modified: i64,
    /// Last access time.
    pub accessed: i64,
    /// Expiry time, or `None` when disabled.
    pub expires: Option<i64>,
    /// Usage count.
    pub usage_count: u64,
    /// Location-change time.
    pub location_changed: i64,
}

/// A redacted entry snapshot.
#[derive(Clone, Debug)]
pub struct EntryInfo {
    /// Always `"entry"`.
    pub kind: &'static str,
    /// Entry UUID as lowercase hex.
    pub uuid: String,
    /// Parent group UUID as lowercase hex.
    pub parent_uuid: String,
    /// Root-relative path using `/`.
    pub path: String,
    /// Title. Always present.
    pub title: String,
    /// Username, omitted when `meta.protectUsername` is set.
    pub username: Option<String>,
    /// Password length only.
    pub password: ProtectedField,
    /// URL, omitted when `meta.protectUrl` is set.
    pub url: Option<String>,
    /// Notes, omitted when `meta.protectNotes` is set.
    pub notes: Option<String>,
    /// Tags.
    pub tags: Vec<String>,
    /// Standard icon id.
    pub icon_id: u32,
    /// Custom icon UUID or `None`.
    pub custom_icon_id: Option<String>,
    /// Timestamps.
    pub times: KeePassTimesInfo,
    /// Custom fields only.
    pub fields: Vec<FieldInfo>,
    /// Attachment metadata.
    pub attachments: Vec<AttachmentInfo>,
    /// Number of history snapshots.
    pub history_count: usize,
    /// Whether fallback OTP reading would find a field.
    pub has_otp: bool,
    /// Whether the whole document is losslessly saveable.
    pub can_save_losslessly: bool,
}

/// A group snapshot.
#[derive(Clone, Debug)]
pub struct GroupInfo {
    /// Always `"group"`.
    pub kind: &'static str,
    /// Group UUID as lowercase hex.
    pub uuid: String,
    /// Parent group UUID, or `None` for the root.
    pub parent_uuid: Option<String>,
    /// Root-relative path using `/`; empty for the root.
    pub path: String,
    /// Group name.
    pub name: String,
    /// Group notes.
    pub notes: String,
    /// Tags.
    pub tags: Vec<String>,
    /// Standard icon id.
    pub icon_id: u32,
    /// Custom icon UUID or `None`.
    pub custom_icon_id: Option<String>,
    /// Expansion state.
    pub is_expanded: bool,
    /// Timestamps.
    pub times: KeePassTimesInfo,
    /// Direct entry count.
    pub entry_count: usize,
    /// Direct child group count.
    pub group_count: usize,
}

/// Database metadata without secrets.
#[derive(Clone, Debug)]
pub struct DatabaseMeta {
    /// Database name.
    pub name: String,
    /// Database description.
    pub description: String,
    /// Generator string.
    pub generator: String,
    /// Whether the recycle bin is enabled.
    pub recycle_bin_enabled: bool,
    /// Recycle-bin UUID or `None`.
    pub recycle_bin_uuid: Option<String>,
    /// History item limit, or `None` for unlimited.
    pub history_max_items: Option<i64>,
    /// History byte limit, or `None` for unlimited.
    pub history_max_size: Option<i64>,
    /// Whether titles are protected in memory.
    pub protect_title: bool,
    /// Whether usernames are protected in memory.
    pub protect_username: bool,
    /// Whether passwords are protected in memory.
    pub protect_password: bool,
    /// Whether URLs are protected in memory.
    pub protect_url: bool,
    /// Whether notes are protected in memory.
    pub protect_notes: bool,
    /// Whether the document is losslessly saveable.
    pub can_save_losslessly: bool,
    /// KDF captured at load, or `None`.
    pub loaded_kdf: Option<&'static str>,
    /// Cipher captured at load, or `None`.
    pub loaded_cipher: Option<&'static str>,
    /// Compression captured at load, or `None`.
    pub loaded_compression: Option<&'static str>,
    /// Loaded container version (`"3.1"`, `"4.0"`, `"4.1"`), or `None` for a new vault.
    pub loaded_version: Option<&'static str>,
}

/// A non-secret search hit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchHit {
    /// `"entry"` or `"group"`.
    pub kind: &'static str,
    /// Node UUID as lowercase hex.
    pub uuid: String,
    /// Root-relative path.
    pub path: String,
    /// Field that matched.
    pub field: &'static str,
}

/// A new entry's caller-supplied values.
#[derive(Clone, Default)]
pub struct EntryInput {
    /// Title.
    pub title: String,
    /// Username.
    pub username: Option<String>,
    /// Password.
    pub password: Option<String>,
    /// URL.
    pub url: Option<String>,
    /// Notes.
    pub notes: Option<String>,
    /// Tags.
    pub tags: Option<Vec<String>>,
    /// Standard icon id.
    pub icon_id: Option<u32>,
    /// Expiry in Unix milliseconds; `Some(None)` disables it.
    pub expires: Option<Option<f64>>,
    /// Custom fields.
    pub fields: Vec<FieldInput>,
}

impl fmt::Debug for EntryInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EntryInput")
            .field("title", &self.title)
            .field("username", &self.username)
            .field("password", &redacted(self.password.as_deref()))
            .field("url", &self.url)
            .field("notes", &redacted(self.notes.as_deref()))
            .field("tags", &self.tags)
            .field("icon_id", &self.icon_id)
            .field("expires", &self.expires)
            .field("fields", &self.fields)
            .finish()
    }
}

/// Formats a secret value as its presence and length, never the value.
fn redacted(value: Option<&str>) -> Option<String> {
    value.map(|text| format!("<redacted:{} bytes>", text.len()))
}

/// A custom field supplied on entry creation.
#[derive(Clone)]
pub struct FieldInput {
    /// Field key.
    pub key: String,
    /// Field value.
    pub value: String,
    /// Whether to protect the value on disk.
    pub protected: bool,
}

impl fmt::Debug for FieldInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FieldInput")
            .field("key", &self.key)
            .field("value", &redacted(Some(self.value.as_str())))
            .field("protected", &self.protected)
            .finish()
    }
}

/// An entry patch. Omitted properties keep their stored value.
#[derive(Clone, Default)]
pub struct EntryPatch {
    /// Title.
    pub title: Option<String>,
    /// Username.
    pub username: Option<String>,
    /// Password.
    pub password: Option<String>,
    /// URL.
    pub url: Option<String>,
    /// Notes.
    pub notes: Option<String>,
    /// Tags.
    pub tags: Option<Vec<String>>,
    /// Standard icon id.
    pub icon_id: Option<u32>,
    /// Expiry in Unix milliseconds; `Some(None)` disables it.
    pub expires: Option<Option<f64>>,
}

impl fmt::Debug for EntryPatch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EntryPatch")
            .field("title", &self.title)
            .field("username", &self.username)
            .field("password", &redacted(self.password.as_deref()))
            .field("url", &self.url)
            .field("notes", &redacted(self.notes.as_deref()))
            .field("tags", &self.tags)
            .field("icon_id", &self.icon_id)
            .field("expires", &self.expires)
            .finish()
    }
}

/// A new group's caller-supplied values.
#[derive(Clone, Debug, Default)]
pub struct GroupInput {
    /// Name.
    pub name: String,
    /// Notes.
    pub notes: Option<String>,
    /// Tags.
    pub tags: Option<Vec<String>>,
    /// Standard icon id.
    pub icon_id: Option<u32>,
}

/// Save preset selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub enum SavePreset {
    /// Reuse loaded writer settings, or `recommended()` when the document was created here.
    #[default]
    Preserve,
    /// KDBX 4.1, Argon2id, AES-256-CBC, GZip, 64 MiB, time 2, one lane.
    Recommended,
    /// Save as unauthenticated KDBX 3.1 (AES-KDF / AES-CBC) via `save_kdbx3`.
    Kdbx3,
    /// The crate's legacy-compatible `KdbxWriteOptions::compatibility()`
    /// (AES-KDF, GZip). In 0.1 `KdbxWriteOptions::default()` became an alias
    /// for `recommended()` (Argon2id), so the old alpha default is spelled
    /// out through `compatibility()` here.
    Compatible,
}

/// Explicit writer overrides applied after the preset.
#[derive(Clone, Copy, Debug, Default)]
pub struct SaveOverrides {
    /// Outer cipher.
    pub cipher: Option<KdbxOuterCipher>,
    /// KDF.
    pub kdf: Option<KdbxKdf>,
    /// Compression.
    pub compression: Option<KdbxCompression>,
    /// Argon2 memory in kibibytes.
    pub argon2_memory_kib: Option<u32>,
    /// Argon2 time cost.
    pub argon2_time: Option<u32>,
    /// Argon2 lanes.
    pub argon2_lanes: Option<u32>,
    /// AES-KDF rounds.
    pub aes_kdf_rounds: Option<u64>,
}

impl SaveOverrides {
    /// Returns whether any override is present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cipher.is_none()
            && self.kdf.is_none()
            && self.compression.is_none()
            && self.argon2_memory_kib.is_none()
            && self.argon2_time.is_none()
            && self.argon2_lanes.is_none()
            && self.aes_kdf_rounds.is_none()
    }
}

/// Save options.
#[derive(Clone, Copy, Debug, Default)]
pub struct SaveOptions {
    /// Preset selection.
    pub preset: SavePreset,
    /// Explicit overrides.
    pub overrides: SaveOverrides,
}

/// Delete mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeleteMode {
    /// Move the node under the recycle bin when possible.
    Recycle,
    /// Detach the node and write deleted-object records.
    Purge,
}

/// Delete options.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeleteOptions {
    /// Explicit mode; `None` selects the policy default.
    pub mode: Option<DeleteMode>,
}

/// Path comparison mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathComparison {
    /// ASCII case-insensitive (default).
    AsciiCaseInsensitive,
    /// Exact UTF-8.
    Ordinal,
}

impl PathComparison {
    fn to_crate(self) -> Comparison {
        match self {
            Self::AsciiCaseInsensitive => Comparison::CaseInsensitive,
            Self::Ordinal => Comparison::Ordinal,
        }
    }
}

/// List options.
#[derive(Clone, Copy, Debug)]
pub struct ListOptions {
    /// Starting group, or the root.
    pub group: Option<KdbxUuid>,
    /// Whether to recurse. Defaults to true.
    pub recursive: bool,
}

/// Merge strategy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MergeStrategyOption {
    /// Keep the target object.
    KeepTarget,
    /// Replace matching target objects.
    PreferSource,
    /// Keep the newest modification.
    Newest,
}

impl MergeStrategyOption {
    fn to_crate(self) -> MergeStrategy {
        match self {
            Self::KeepTarget => MergeStrategy::KeepTarget,
            Self::PreferSource => MergeStrategy::PreferSource,
            Self::Newest => MergeStrategy::NewestModification,
        }
    }
}

/// A live KeePass document plus the read budget selected at create/open.
pub struct Vault {
    /// The document.
    pub db: KeePassDatabase,
    /// Read budget used for load and save.
    pub limits: Limits,
    /// Writer settings captured at load or stored by a successful save.
    /// Tracked here because neotales-keepass 0.1 keeps
    /// `KeePassDatabase::write_options` private (`source_write_options()`).
    write_options: Option<KdbxWriteOptions>,
    /// `"3.1"` / `"4.1"` captured at open, or `None` for a vault created here.
    loaded_version: Option<&'static str>,
    /// AES-KDF rounds captured from a KDBX 3 header, if the file had field 6.
    kdbx3_rounds: Option<u64>,
    /// Compression captured from a KDBX 3 header field 3.
    kdbx3_compression: Option<KdbxCompression>,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut groups = 0usize;
        let mut entries = 0usize;
        self.db.walk(|_| groups += 1, |_| entries += 1);
        formatter
            .debug_struct("KeePassDatabase")
            .field("groups", &groups)
            .field("entries", &entries)
            .field("secrets", &"<redacted>")
            .finish()
    }
}

fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
        })
}

fn now_timestamp() -> KdbxTimestamp {
    // 0.1 `from_unix_seconds` is checked and returns `Option`; the current
    // time is always in calendar range, but never panic on the fallback.
    KdbxTimestamp::from_unix_seconds(now_seconds()).unwrap_or_default()
}

fn timestamp_from_millis(value: f64) -> KdbxTimestamp {
    let millis = value.trunc();
    let millis = if millis >= 9_007_199_254_740_991.0 {
        9_007_199_254_740_991_i64
    } else if millis <= -9_007_199_254_740_991.0 {
        -9_007_199_254_740_991_i64
    } else {
        millis as i64
    };
    // 0.1 timestamps are checked `Option`s bounded to the KDBX calendar
    // range (year 1..=9999); clamp the Unix seconds into the corresponding
    // Unix-epoch range instead of wrapping like the alpha's unchecked
    // constructor. `KdbxTimestamp::MIN/MAX_SECONDS` are KDBX-epoch seconds
    // (0001-01-01 epoch), so subtract the 62_135_596_800-second offset to
    // the Unix epoch (`-62_135_596_800..=253_402_300_799`).
    const UNIX_EPOCH_OFFSET_SECONDS: i64 = 62_135_596_800;
    let seconds = (millis / 1000).clamp(
        KdbxTimestamp::MIN_SECONDS - UNIX_EPOCH_OFFSET_SECONDS,
        KdbxTimestamp::MAX_SECONDS - UNIX_EPOCH_OFFSET_SECONDS,
    );
    KdbxTimestamp::from_unix_seconds(seconds).unwrap_or_default()
}

fn times_from_millis(times: &KeePassTimes) -> KeePassTimesInfo {
    KeePassTimesInfo {
        // 0.1 `unix_seconds()` is a checked `Option` (overflow yields
        // `None`); an unrepresentable stored value reads as the epoch.
        created: times
            .created
            .unix_seconds()
            .unwrap_or_default()
            .saturating_mul(1000),
        modified: times
            .modified
            .unix_seconds()
            .unwrap_or_default()
            .saturating_mul(1000),
        accessed: times
            .accessed
            .unix_seconds()
            .unwrap_or_default()
            .saturating_mul(1000),
        expires: times.expires_enabled.then(|| {
            times
                .expires
                .unix_seconds()
                .unwrap_or_default()
                .saturating_mul(1000)
        }),
        usage_count: times.usage_count,
        location_changed: times
            .location_changed
            .unix_seconds()
            .unwrap_or_default()
            .saturating_mul(1000),
    }
}

fn check_short(name: &str, value: &str) -> Result<(), KeePassError> {
    if value.len() > MAX_SHORT_TEXT_BYTES {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            format!("{name} exceeds the byte limit"),
        ));
    }
    Ok(())
}

fn check_secret(name: &str, value: &str) -> Result<(), KeePassError> {
    if value.len() > MAX_SECRET_BYTES {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            format!("{name} exceeds the byte limit"),
        ));
    }
    Ok(())
}

fn check_path_argument(path: &str) -> Result<(), KeePassError> {
    if path.len() > MAX_PATH_BYTES {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            "invalid KDBX path",
        ));
    }
    Ok(())
}

fn check_tags(tags: &[String]) -> Result<(), KeePassError> {
    for tag in tags {
        if tag.is_empty()
            || tag.contains(';')
            || tag.contains('/')
            || tag.len() > MAX_SHORT_TEXT_BYTES
        {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "invalid KDBX tag",
            ));
        }
    }
    Ok(())
}

fn check_group_name(name: &str) -> Result<(), KeePassError> {
    if name.is_empty() || name.contains('/') || name.len() > MAX_SHORT_TEXT_BYTES {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            "invalid KDBX group name",
        ));
    }
    Ok(())
}

fn protected_password(password: String) -> Result<ProtectedValue, KeePassError> {
    ProtectedValue::from_text_protected(password).map_err(KeePassError::from_memory_protection)
}

fn protected_field(key: String, value: String, protected: bool) -> Result<Field, KeePassError> {
    // `Field` keys are encapsulated in neotales-keepass 0.1; construct with
    // the key up front instead of assigning it after the fact.
    if protected {
        Ok(Field::from_protected(key, protected_password(value)?))
    } else {
        Ok(Field::new(key, value))
    }
}

fn new_group(name: &str) -> Result<Group, KeePassError> {
    Ok(Group {
        id: uuid::random()?,
        name: name.to_owned(),
        notes: String::new(),
        icon_id: 48,
        custom_icon_id: KdbxUuid::ZERO,
        times: KeePassTimes {
            created: now_timestamp(),
            modified: now_timestamp(),
            accessed: now_timestamp(),
            location_changed: now_timestamp(),
            ..KeePassTimes::default()
        },
        is_expanded: true,
        enable_auto_type: None,
        enable_searching: None,
        default_auto_type_sequence: String::new(),
        last_top_visible_entry_id: KdbxUuid::ZERO,
        previous_parent_group_id: KdbxUuid::ZERO,
        custom_data: Default::default(),
        groups: Vec::new(),
        entries: Vec::new(),
        tags: Vec::new(),
    })
}

fn new_entry(title: String) -> Result<Entry, KeePassError> {
    // neotales-keepass 0.1 stores the standard fields in one ordered field
    // list behind accessors, and `Entry::new` is the only public
    // constructor. Its id is replaced with one from `uuid::random` so the
    // stored id still comes from the fallible local entropy path; the
    // empty standard fields are created explicitly, mirroring the alpha
    // model's always-present string properties.
    let mut entry = Entry::new(title);
    entry.id = uuid::random()?;
    entry.set_username_plaintext(String::new());
    entry.set_password(ProtectedValue::from_text(String::new()));
    entry.set_url_plaintext(String::new());
    entry.set_notes_plaintext(String::new());
    entry.times = KeePassTimes {
        created: now_timestamp(),
        modified: now_timestamp(),
        accessed: now_timestamp(),
        location_changed: now_timestamp(),
        ..KeePassTimes::default()
    };
    Ok(entry)
}

/// Creates a new document with a random root id and `generator: "vaeljs"`.
fn new_database() -> Result<KeePassDatabase, KeePassError> {
    let root = new_group("Root")?;
    // `KeePassDatabase` fields are encapsulated in neotales-keepass 0.1
    // (`can_save_losslessly`/`write_options` are private, and
    // `public_custom_data` is now the typed `VariantDictionary`), so the
    // document starts from `Default` with the fallible local root swapped in.
    let mut db = KeePassDatabase::default();
    db.root = root;
    db.meta.generator = "vaeljs".to_owned();
    db.meta.protect_password = true;
    // KeePass keeps a bounded history by default; an unlimited history grows the
    // process and the saved file on every edit. 10 items / 6 MiB matches the
    // KeePass defaults rather than the crate's `None` (unlimited).
    db.meta.history_max_items = Some(10);
    db.meta.history_max_size = Some(6 * 1024 * 1024);
    Ok(db)
}

fn find_group(group: &Group, id: KdbxUuid) -> Option<&Group> {
    if group.id == id {
        return Some(group);
    }
    group.groups.iter().find_map(|child| find_group(child, id))
}

fn find_group_mut(group: &mut Group, id: KdbxUuid) -> Option<&mut Group> {
    if group.id == id {
        return Some(group);
    }
    for child in &mut group.groups {
        if let Some(found) = find_group_mut(child, id) {
            return Some(found);
        }
    }
    None
}

fn find_entry_mut(group: &mut Group, id: KdbxUuid) -> Option<&mut Entry> {
    if let Some(index) = group.entries.iter().position(|entry| entry.id == id) {
        return group.entries.get_mut(index);
    }
    for child in &mut group.groups {
        if let Some(found) = find_entry_mut(child, id) {
            return Some(found);
        }
    }
    None
}

fn find_parent_group_id(group: &Group, id: KdbxUuid) -> Option<KdbxUuid> {
    if group.groups.iter().any(|child| child.id == id) {
        return Some(group.id);
    }
    group
        .groups
        .iter()
        .find_map(|child| find_parent_group_id(child, id))
}

fn find_entry_parent_id(group: &Group, id: KdbxUuid) -> Option<KdbxUuid> {
    if group.entries.iter().any(|entry| entry.id == id) {
        return Some(group.id);
    }
    group
        .groups
        .iter()
        .find_map(|child| find_entry_parent_id(child, id))
}

fn is_descendant(group: &Group, ancestor: KdbxUuid) -> bool {
    group
        .groups
        .iter()
        .any(|child| child.id == ancestor || is_descendant(child, ancestor))
}

fn take_entry(group: &mut Group, id: KdbxUuid) -> Option<Entry> {
    if let Some(index) = group.entries.iter().position(|entry| entry.id == id) {
        return Some(group.entries.remove(index));
    }
    for child in &mut group.groups {
        if let Some(entry) = take_entry(child, id) {
            return Some(entry);
        }
    }
    None
}

fn take_group(group: &mut Group, id: KdbxUuid) -> Option<Group> {
    if let Some(index) = group.groups.iter().position(|child| child.id == id) {
        return Some(group.groups.remove(index));
    }
    for child in &mut group.groups {
        if let Some(found) = take_group(child, id) {
            return Some(found);
        }
    }
    None
}

fn collect_deleted_group(group: &Group, now: KdbxTimestamp, out: &mut Vec<DeletedObject>) {
    out.push(DeletedObject {
        id: group.id,
        deleted_at: now,
    });
    for entry in &group.entries {
        out.push(DeletedObject {
            id: entry.id,
            deleted_at: now,
        });
    }
    for child in &group.groups {
        collect_deleted_group(child, now, out);
    }
}

fn group_path(db: &KeePassDatabase, id: KdbxUuid) -> Option<String> {
    fn visit(group: &Group, id: KdbxUuid, prefix: &mut Vec<String>) -> Option<()> {
        if group.id == id {
            return Some(());
        }
        for child in &group.groups {
            prefix.push(child.name.clone());
            if visit(child, id, prefix).is_some() {
                return Some(());
            }
            prefix.pop();
        }
        None
    }
    if db.root.id == id {
        return Some(String::new());
    }
    let mut prefix = Vec::new();
    visit(&db.root, id, &mut prefix)?;
    Some(prefix.join("/"))
}

fn entry_path_with_title(db: &KeePassDatabase, entry: &Entry, title: &str) -> Option<String> {
    fn visit(group: &Group, id: KdbxUuid, prefix: &mut Vec<String>) -> Option<()> {
        if group.entries.iter().any(|candidate| candidate.id == id) {
            return Some(());
        }
        for child in &group.groups {
            prefix.push(child.name.clone());
            if visit(child, id, prefix).is_some() {
                return Some(());
            }
            prefix.pop();
        }
        None
    }
    let mut prefix = Vec::new();
    visit(&db.root, entry.id, &mut prefix)?;
    prefix.push(title.to_owned());
    Some(prefix.join("/"))
}

/// Returns whether the KeePass `Title` string field is marked protected.
///
/// The revealable title text exists regardless of these flags, so
/// snapshots must check the field itself before exposing it.
fn title_field_protected(entry: &Entry) -> bool {
    entry
        .fields()
        .iter()
        .any(|field| field.key() == "Title" && (field.protected || field.protect_in_memory))
}

/// Reveals a standard field for a snapshot: present text, `Some("")` when
/// the field is absent (the alpha model always carried empty strings), and
/// `None` when revealing fails so the snapshot redacts instead.
fn snapshot_standard_text(entry: &Entry, key: &str) -> Option<String> {
    match entry.with_revealed_field(key, |text| text.to_owned()) {
        Ok(Some(text)) => Some(text),
        Ok(None) => Some(String::new()),
        Err(_) => None,
    }
}

/// A standard field marked protected on the entry itself, even when the
/// database-wide memory-protection flag is off.
fn standard_field_protected(entry: &Entry, key: &str) -> bool {
    entry
        .fields()
        .iter()
        .any(|field| field.key() == key && (field.protected || field.protect_in_memory))
}

fn exposed_standard_text(entry: &Entry, key: &str, globally_protected: bool) -> Option<String> {
    if globally_protected || standard_field_protected(entry, key) {
        None
    } else {
        snapshot_standard_text(entry, key)
    }
}

/// Returns the title a snapshot may expose.
///
/// `meta.protectTitle` is a KeePass memory-protection hint the crate does not
/// apply to the `title` string, and a protected `Title` field is the same
/// secret. Either one redacts the title and the path segment built from it.
fn entry_display_title(db: &KeePassDatabase, entry: &Entry) -> String {
    if db.meta.protect_title || title_field_protected(entry) {
        PROTECTED_TITLE.to_owned()
    } else {
        snapshot_standard_text(entry, "Title").unwrap_or_default()
    }
}

fn entry_snapshot(
    db: &KeePassDatabase,
    parent: &Group,
    entry: &Entry,
) -> Result<EntryInfo, KeePassError> {
    entry_snapshot_at(db, parent, entry, None)
}

fn entry_snapshot_at(
    db: &KeePassDatabase,
    parent: &Group,
    entry: &Entry,
    path: Option<String>,
) -> Result<EntryInfo, KeePassError> {
    let fields = entry
        .fields()
        .iter()
        .filter(|field| !STANDARD_KEYS.contains(&field.key()))
        .map(|field| {
            // OTP seeds are secrets regardless of the XML `Protected` flag:
            // KeePass 2.x `TimeOtp-*` / `HmacOtp-*` / `TOTP*` fallback fields
            // are often stored unprotected, and the crate reads them.
            if field.protected || field.protect_in_memory || otp::is_otp_field(field.key()) {
                Ok(FieldInfo::Protected {
                    key: field.key().to_owned(),
                    length: field.value.len(),
                })
            } else {
                let value = field.value.reveal_text().map_err(|_| {
                    KeePassError::new(KeePassErrorCode::Malformed, "field is not UTF-8")
                })?;
                Ok(FieldInfo::Plain {
                    key: field.key().to_owned(),
                    value: value.as_str().to_owned(),
                })
            }
        })
        .collect::<Result<Vec<_>, KeePassError>>()?;
    let attachments = entry
        .attachments
        .iter()
        .map(|attachment| AttachmentInfo {
            name: attachment.name.clone(),
            protected: db
                .binary_pool
                .get(attachment.reference)
                .is_some_and(|record| record.protected),
            length: db
                .binary_pool
                .get(attachment.reference)
                .map_or(0, |record| record.len()),
        })
        .collect();
    let title = entry_display_title(db, entry);
    let path = path.unwrap_or_else(|| entry_path_with_title(db, entry, &title).unwrap_or_default());
    entry_info_from_parts(db, parent, entry, title, path, fields, attachments)
}

fn entry_info_from_parts(
    db: &KeePassDatabase,
    parent: &Group,
    entry: &Entry,
    title: String,
    path: String,
    fields: Vec<FieldInfo>,
    attachments: Vec<AttachmentInfo>,
) -> Result<EntryInfo, KeePassError> {
    Ok(EntryInfo {
        kind: "entry",
        uuid: uuid::format(&entry.id),
        parent_uuid: uuid::format(&parent.id),
        path,
        title,
        username: exposed_standard_text(entry, "UserName", db.meta.protect_username),
        password: ProtectedField {
            length: entry.password().map_or(0, |value| value.len()),
        },
        url: exposed_standard_text(entry, "URL", db.meta.protect_url),
        notes: exposed_standard_text(entry, "Notes", db.meta.protect_notes),
        tags: entry.tags.clone(),
        icon_id: entry.icon_id,
        custom_icon_id: uuid::format_optional(entry.custom_icon_id),
        times: times_from_millis(&entry.times),
        fields,
        attachments,
        history_count: entry.history.len(),
        has_otp: otp::has_otp_field(entry),
        can_save_losslessly: db.can_save_losslessly(),
    })
}

fn group_snapshot(db: &KeePassDatabase, group: &Group) -> GroupInfo {
    let parent_uuid = find_parent_group_id(&db.root, group.id).map(|id| uuid::format(&id));
    group_snapshot_known(
        group,
        parent_uuid,
        group_path(db, group.id).unwrap_or_default(),
    )
}

fn group_snapshot_known(group: &Group, parent_uuid: Option<String>, path: String) -> GroupInfo {
    GroupInfo {
        kind: "group",
        uuid: uuid::format(&group.id),
        parent_uuid,
        path,
        name: group.name.clone(),
        notes: group.notes.clone(),
        tags: group.tags.clone(),
        icon_id: group.icon_id,
        custom_icon_id: uuid::format_optional(group.custom_icon_id),
        is_expanded: group.is_expanded,
        times: times_from_millis(&group.times),
        entry_count: group.entries.len(),
        group_count: group.groups.len(),
    }
}

fn write_options_from_existing(
    existing: Option<neotales_keepass::KdbxWriteOptions>,
    options: &SaveOptions,
) -> neotales_keepass::KdbxWriteOptions {
    let mut write = match options.preset {
        SavePreset::Preserve => {
            existing.unwrap_or_else(neotales_keepass::KdbxWriteOptions::recommended)
        }
        SavePreset::Recommended => neotales_keepass::KdbxWriteOptions::recommended(),
        SavePreset::Compatible => neotales_keepass::KdbxWriteOptions::compatibility(),
        SavePreset::Kdbx3 => neotales_keepass::KdbxWriteOptions::compatibility(),
    };
    let overrides = &options.overrides;
    if let Some(cipher) = overrides.cipher {
        write.cipher = cipher;
    }
    if let Some(kdf) = overrides.kdf {
        write.kdf = kdf;
    }
    if let Some(compression) = overrides.compression {
        write.compression = compression;
    }
    if let Some(value) = overrides.argon2_memory_kib {
        write.argon2_memory_kib = value;
    }
    if let Some(value) = overrides.argon2_time {
        write.argon2_time = value;
    }
    if let Some(value) = overrides.argon2_lanes {
        write.argon2_lanes = value;
    }
    if let Some(value) = overrides.aes_kdf_rounds {
        write.aes_kdf_rounds = value;
    }
    write
}

/// Container format actually written by a successful save.
///
/// `Kdbx3` is the legacy 3.1 stream. `Kdbx4` is the 4.1 stream emitted by
/// `KdbxFile::save`. Callers apply [`KdbxVersion::as_str`] only after that
/// write returns, and must not collapse every non-3.1 label to `"4.1"`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum KdbxVersion {
    /// Written by `KdbxFile::save_kdbx3`.
    Kdbx3,
    /// Written by `KdbxFile::save`.
    Kdbx4,
}

impl KdbxVersion {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Kdbx3 => "3.1",
            Self::Kdbx4 => "4.1",
        }
    }
}

fn static_loaded_version(version: &str) -> Option<&'static str> {
    match version {
        "3.1" => Some("3.1"),
        "4.0" => Some("4.0"),
        "4.1" => Some("4.1"),
        _ => None,
    }
}

/// A completed save: the KDBX bytes and the writer settings that changed.
///
/// The settings are `Some` only when the caller selected a preset or an
/// override, so an async save can store them on the live handle without
/// replacing the live document with the worker's snapshot.
pub struct SaveResult {
    bytes: Vec<u8>,
    write_options: Option<KdbxWriteOptions>,
    /// Active format after this save, when the caller should persist it.
    loaded_version: Option<&'static str>,
    kdbx3_rounds: Option<u64>,
    kdbx3_compression: Option<KdbxCompression>,
}

impl SaveResult {
    /// Splits the result into bytes and the writer settings to store.
    #[must_use]
    pub fn into_parts(self) -> (Vec<u8>, Option<KdbxWriteOptions>) {
        (self.bytes, self.write_options)
    }

    /// Bytes, writer settings, and the format state a live handle should keep.
    #[must_use]
    #[allow(clippy::type_complexity)]
    pub fn into_saved(
        self,
    ) -> (
        Vec<u8>,
        Option<KdbxWriteOptions>,
        Option<&'static str>,
        Option<u64>,
        Option<KdbxCompression>,
    ) {
        (
            self.bytes,
            self.write_options,
            self.loaded_version,
            self.kdbx3_rounds,
            self.kdbx3_compression,
        )
    }

    /// The saved KDBX bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl Vault {
    /// Creates an empty document.
    ///
    /// Does not run a KDF.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_RANDOM` when the root id cannot be drawn.
    pub fn create(
        limits: Limits,
        name: Option<String>,
        description: Option<String>,
    ) -> Result<Self, KeePassError> {
        let mut db = new_database()?;
        if let Some(name) = name {
            check_short("options.name", &name)?;
            db.meta.name = name;
        }
        if let Some(description) = description {
            check_short("options.description", &description)?;
            db.meta.description = description;
        }
        Ok(Self {
            db,
            limits,
            write_options: None,
            loaded_version: None,
            kdbx3_rounds: None,
            kdbx3_compression: None,
        })
    }

    /// Loads a KDBX byte stream.
    ///
    /// # Errors
    ///
    /// Returns the mapped crate error. A wrong password and a tampered header
    /// both produce `VAEL_KEEPASS_AUTH` with the same message.
    pub fn open(
        bytes: &[u8],
        credentials: &mut KdbxCredentials,
        limits: Limits,
    ) -> Result<Self, KeePassError> {
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limits.read.max_input_bytes {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "KDBX input exceeds the configured limit",
            ));
        }
        let db = KdbxFile::load(Cursor::new(bytes), credentials, &limits.read)
            .map_err(KeePassError::from_kdbx)?;
        if count_nodes(&db) > limits.max_entries {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "KDBX entry count exceeds the configured limit",
            ));
        }
        let loaded_version =
            loaded_version_from_header(bytes).or_else(|| match db.source_format() {
                Some(KdbxSourceFormat::Kdbx3) => Some("3.1"),
                Some(KdbxSourceFormat::Kdbx4) => Some("4.1"),
                _ => None,
            });
        let mut db = db;
        enforce_loaded_bounds(&mut db, &limits)?;
        let write_options = db.source_write_options();
        let (kdbx3_rounds, kdbx3_compression) = if loaded_version == Some("3.1") {
            kdbx3_header_params(bytes)
        } else {
            (None, None)
        };
        Ok(Self {
            db,
            limits,
            write_options,
            loaded_version,
            kdbx3_rounds,
            kdbx3_compression,
        })
    }

    /// Saves the document as KDBX 4.1 bytes.
    ///
    /// Compacts the live binary pool before writing, so an attachment removed
    /// since the last save cannot reappear. (neotales-keepass 0.1 keeps a
    /// single binary pool across KDBX 3/4, so compaction is now sufficient.)
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_LOSSY` before calling the crate when the document
    /// cannot be saved losslessly, and the mapped crate error otherwise.
    pub fn save(
        &mut self,
        credentials: &mut KdbxCredentials,
        options: &SaveOptions,
    ) -> Result<Vec<u8>, KeePassError> {
        let result = self.save_with_result(credentials, options)?;
        let (bytes, write_options, version, rounds, compression) = result.into_saved();
        self.apply_saved_format(write_options, version, rounds, compression);
        Ok(bytes)
    }

    /// Serializes the document without mutating this vault's format state.
    ///
    /// The returned [`SaveResult`] carries the bytes plus the format state
    /// the save *would* install (`loaded_version`, KDBX 3 rounds/compression,
    /// and any changed writer settings). Callers that write the bytes to a
    /// file must apply that state only after the write succeeds (see
    /// [`Vault::apply_saved_format`]), so a failed
    /// `saveAsSync(badPath, undefined, { preset: "kdbx3" })` can never
    /// downgrade a live KDBX 4.1 vault before the write is even attempted.
    /// Binary-pool compaction still runs on `self` (it only removes
    /// attachments already deleted from the document).
    ///
    /// # Errors
    ///
    /// See [`Vault::save`].
    pub fn serialize_preview(
        &mut self,
        credentials: &mut KdbxCredentials,
        options: &SaveOptions,
    ) -> Result<SaveResult, KeePassError> {
        self.save_with_result(credentials, options)
    }

    /// Saves the document and reports whether the writer settings changed.
    ///
    /// Used by the async bindings so they can store the effective writer
    /// settings on the live handle after a successful worker return without
    /// overwriting concurrent edits with the stale snapshot. This method
    /// does **not** mutate `self`'s format state; apply the result with
    /// [`Vault::apply_saved_format`] once the bytes are durably written
    /// (or returned). [`Vault::save`] is the applying form for callers
    /// whose success condition is serialization itself.
    ///
    /// # Errors
    ///
    /// See [`Vault::save`].
    pub fn save_with_result(
        &mut self,
        credentials: &mut KdbxCredentials,
        options: &SaveOptions,
    ) -> Result<SaveResult, KeePassError> {
        if !self.db.can_save_losslessly() {
            return Err(KeePassError::new(
                KeePassErrorCode::Lossy,
                "document cannot be saved losslessly",
            ));
        }
        compact_pool(&mut self.db)?;
        let saving_kdbx3 = options.preset == SavePreset::Kdbx3
            || (options.preset == SavePreset::Preserve && self.loaded_version == Some("3.1"));
        if saving_kdbx3 {
            if kdbx4_only_override(&options.overrides) {
                return Err(KeePassError::new(
                    KeePassErrorCode::Invalid,
                    "KDBX 3.1 cannot apply Argon2 or ChaCha20 overrides",
                ));
            }
            let mut kdbx3 = Kdbx3WriteOptions::default();
            if options.preset == SavePreset::Preserve {
                if let Some(rounds) = self.kdbx3_rounds {
                    kdbx3.aes_kdf_rounds = rounds;
                }
                if let Some(compression) = self.kdbx3_compression {
                    kdbx3.compression = compression;
                }
            }
            if let Some(rounds) = options.overrides.aes_kdf_rounds {
                kdbx3.aes_kdf_rounds = rounds;
            }
            if let Some(compression) = options.overrides.compression {
                kdbx3.compression = compression;
            }
            let mut output = Vec::new();
            KdbxFile::save_kdbx3(&self.db, &mut output, credentials, kdbx3, &self.limits.read)
                .map_err(KeePassError::from_kdbx)?;
            let version = KdbxVersion::Kdbx3;
            return Ok(SaveResult {
                bytes: output,
                write_options: None,
                loaded_version: Some(version.as_str()),
                kdbx3_rounds: Some(kdbx3.aes_kdf_rounds),
                kdbx3_compression: Some(kdbx3.compression),
            });
        }
        let write = write_options_from_existing(self.write_options_or_source(), options);
        let mut output = Vec::new();
        KdbxFile::save(&self.db, &mut output, credentials, write, &self.limits.read)
            .map_err(KeePassError::from_kdbx)?;
        // The 4.1 label and any changed writer settings are reported in
        // the result only; the caller applies them after the bytes are
        // durably written or returned, never here.
        let version = KdbxVersion::Kdbx4;
        let store_write_options =
            if options.preset != SavePreset::Preserve || !options.overrides.is_empty() {
                Some(write)
            } else {
                None
            };
        Ok(SaveResult {
            bytes: output,
            write_options: store_write_options,
            loaded_version: Some(version.as_str()),
            kdbx3_rounds: None,
            kdbx3_compression: None,
        })
    }

    /// Compacts the live binary pool before an off-thread snapshot is cloned.
    ///
    /// This runs under the handle lock so a deleted attachment is removed from
    /// the live `binary_pool` before the snapshot is taken.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` when an attachment references a missing
    /// pool record.
    pub fn prepare_snapshot(&mut self) -> Result<(), KeePassError> {
        compact_pool(&mut self.db)
    }

    /// Approximate in-memory size of the document an async save worker will hold.
    ///
    /// Counts binary-pool bytes, group and entry text, history snapshots, and a
    /// fixed framing allowance so a pending save is never charged as zero.
    #[must_use]
    pub fn estimated_job_bytes(&self) -> usize {
        let mut total = usize::try_from(pool_bytes(&self.db)).unwrap_or(usize::MAX);
        total = total
            .saturating_add(self.db.meta.name.len())
            .saturating_add(self.db.meta.description.len())
            .saturating_add(self.db.meta.generator.len())
            .saturating_add(512);
        fn walk_group(group: &Group, total: &mut usize) {
            *total = total
                .saturating_add(group.name.len())
                .saturating_add(group.notes.len());
            for tag in &group.tags {
                *total = total.saturating_add(tag.len());
            }
            for entry in &group.entries {
                *total = total.saturating_add(
                    usize::try_from(entry_approx_size(entry)).unwrap_or(usize::MAX),
                );
                for snapshot in &entry.history {
                    *total = total.saturating_add(
                        usize::try_from(entry_approx_size(snapshot)).unwrap_or(usize::MAX),
                    );
                }
            }
            for child in &group.groups {
                walk_group(child, total);
            }
        }
        walk_group(&self.db.root, &mut total);
        total
    }

    /// Returns the entry's canonical `otpauth://` URI in a zeroizing buffer.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` when the entry or its OTP field is
    /// absent, and `VAEL_KEEPASS_MALFORMED` when a present field is invalid.
    pub fn reveal_otp_uri(&self, uuid: &str) -> Result<zeroize::Zeroizing<String>, KeePassError> {
        let id = uuid::parse(uuid)?;
        let entry = self.db.find_entry(id).ok_or_else(KeePassError::not_found)?;
        let parsed = otp::read_entry_otp(entry)?;
        Ok(otp::reveal_otp_uri(&parsed))
    }

    /// Stores writer settings produced by a successful save on this handle.
    ///
    /// The live document itself is not replaced, so concurrent mutations made
    /// while the save ran are preserved.
    pub fn store_write_options(&mut self, write: KdbxWriteOptions) {
        self.write_options = Some(write);
    }

    /// Applies the full format state of a save whose bytes were durably
    /// written (or returned): changed writer settings plus the
    /// `loaded_version` / KDBX 3 parameters from [`SaveResult::into_saved`].
    ///
    /// File-saving callers must call this only after `write_vault`
    /// succeeds; calling it earlier would let a failed write permanently
    /// restamp the live vault (e.g. downgrade KDBX 4.1 to 3.1).
    pub fn apply_saved_format(
        &mut self,
        write_options: Option<KdbxWriteOptions>,
        version: Option<&str>,
        rounds: Option<u64>,
        compression: Option<KdbxCompression>,
    ) {
        if let Some(write_options) = write_options {
            self.store_write_options(write_options);
        }
        self.store_saved_format(version, rounds, compression);
    }

    /// Applies the format state from a save that ran on a snapshot.
    pub fn store_saved_format(
        &mut self,
        version: Option<&str>,
        rounds: Option<u64>,
        compression: Option<KdbxCompression>,
    ) {
        if let Some(version) = version
            && let Some(exact) = static_loaded_version(version)
        {
            self.loaded_version = Some(exact);
        }
        if rounds.is_some() {
            self.kdbx3_rounds = rounds;
        }
        if compression.is_some() {
            self.kdbx3_compression = compression;
        }
        if matches!(self.loaded_version, Some("4.0" | "4.1")) {
            self.kdbx3_rounds = None;
            self.kdbx3_compression = None;
        }
    }

    /// Effective captured writer options: the stored value, or the source
    /// options the crate captured at load.
    fn write_options_or_source(&self) -> Option<KdbxWriteOptions> {
        self.write_options
            .or_else(|| self.db.source_write_options())
    }

    /// Wipes secrets held by this document.
    pub fn zeroize(&mut self) {
        self.db.zeroize();
    }

    /// Returns metadata without secrets.
    #[must_use]
    pub fn meta(&self) -> DatabaseMeta {
        let (kdf, cipher, compression) = match self.write_options_or_source() {
            Some(options) => (
                Some(match options.kdf {
                    KdbxKdf::Aes => "aes",
                    KdbxKdf::Argon2d => "argon2d",
                    KdbxKdf::Argon2id => "argon2id",
                }),
                Some(match options.cipher {
                    KdbxOuterCipher::Aes => "aes",
                    KdbxOuterCipher::ChaCha20 => "chacha20",
                }),
                Some(match options.compression {
                    KdbxCompression::None => "none",
                    KdbxCompression::GZip => "gzip",
                }),
            ),
            None if self.loaded_version == Some("3.1") => (Some("aes"), Some("aes"), Some("none")),
            None => (None, None, None),
        };
        DatabaseMeta {
            name: self.db.meta.name.clone(),
            description: self.db.meta.description.clone(),
            generator: self.db.meta.generator.clone(),
            recycle_bin_enabled: self.db.meta.recycle_bin_enabled,
            recycle_bin_uuid: uuid::format_optional(self.db.meta.recycle_bin_uuid),
            history_max_items: self.db.meta.history_max_items,
            history_max_size: self.db.meta.history_max_size,
            protect_title: self.db.meta.protect_title,
            protect_username: self.db.meta.protect_username,
            protect_password: self.db.meta.protect_password,
            protect_url: self.db.meta.protect_url,
            protect_notes: self.db.meta.protect_notes,
            can_save_losslessly: self.db.can_save_losslessly(),
            loaded_kdf: kdf,
            loaded_cipher: cipher,
            loaded_compression: compression,
            loaded_version: self.loaded_version,
        }
    }

    /// Returns the root group snapshot.
    #[must_use]
    pub fn root_group(&self) -> GroupInfo {
        group_snapshot(&self.db, &self.db.root)
    }

    /// Finds an entry by root-relative path.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_INVALID` for an empty or ambiguous path.
    pub fn find_entry_by_path(
        &self,
        path: &str,
        comparison: PathComparison,
    ) -> Result<Option<EntryInfo>, KeePassError> {
        check_path_argument(path)?;
        let options = PathOptions {
            delimiter: '/',
            comparison: comparison.to_crate(),
        };
        let entry = self
            .db
            .find_entry_by_path(path, options)
            .map_err(KeePassError::from_path)?;
        let Some(entry) = entry else {
            return Ok(None);
        };
        let parent_id =
            find_entry_parent_id(&self.db.root, entry.id).ok_or_else(KeePassError::internal)?;
        let parent = find_group(&self.db.root, parent_id).ok_or_else(KeePassError::internal)?;
        Ok(Some(entry_snapshot(&self.db, parent, entry)?))
    }

    /// Finds a group by root-relative path. An empty path returns the root.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_INVALID` for an ambiguous path.
    pub fn find_group_by_path(
        &self,
        path: &str,
        comparison: PathComparison,
    ) -> Result<Option<GroupInfo>, KeePassError> {
        check_path_argument(path)?;
        let options = PathOptions {
            delimiter: '/',
            comparison: comparison.to_crate(),
        };
        let group = self
            .db
            .find_group_by_path(path, options)
            .map_err(|error: PathError| KeePassError::from_path(error))?;
        Ok(group.map(|group| group_snapshot(&self.db, group)))
    }

    /// Finds an entry or group by UUID. Entry wins.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_INVALID` for a bad UUID string.
    pub fn find_by_uuid(&self, uuid: &str) -> Result<Option<FindResult>, KeePassError> {
        let id = uuid::parse(uuid)?;
        if let Some(entry) = self.db.find_entry(id) {
            let parent_id =
                find_entry_parent_id(&self.db.root, id).ok_or_else(KeePassError::internal)?;
            let parent = find_group(&self.db.root, parent_id).ok_or_else(KeePassError::internal)?;
            return Ok(Some(FindResult::Entry(entry_snapshot(
                &self.db, parent, entry,
            )?)));
        }
        Ok(self
            .db
            .find_group(id)
            .map(|group| FindResult::Group(group_snapshot(&self.db, group))))
    }

    /// Lists entries in pre-order under the selected group.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` when the starting group is absent.
    pub fn list_entries(&self, options: ListOptions) -> Result<Vec<EntryInfo>, KeePassError> {
        let start = self.list_start(options.group)?;
        let mut out = Vec::new();
        for_each_listed_entry(
            &self.db,
            start,
            options.recursive,
            |db, group, entry, ancestors| {
                let title = entry_display_title(db, entry);
                let path = join_path(ancestors, Some(title.as_str()));
                out.push(entry_snapshot_at(db, group, entry, Some(path))?);
                Ok(())
            },
        )?;
        Ok(out)
    }

    /// Streams `listEntries` into a bounded JSON envelope without building the
    /// entry vector first.
    ///
    /// Ancestor names stay on a `Vec<&str>` stack. Each field is measured and
    /// rejected before it is appended, so the payload, including
    /// `{ "ok": true, "value": ... }`, never exceeds 64 MiB.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` when the starting group is absent and
    /// `VAEL_KEEPASS_LIMIT` when the next field would exceed the cap.
    pub fn list_entries_json(&self, options: ListOptions) -> Result<String, KeePassError> {
        let start = self.list_start(options.group)?;
        let mut writer = super::json::BoundedJsonWriter::begin_ok_array()?;
        for_each_listed_entry(
            &self.db,
            start,
            options.recursive,
            |db, group, entry, ancestors| {
                write_live_entry(&mut writer, db, group, entry, ancestors, None)
            },
        )?;
        writer.finish()
    }

    /// Lists descendant groups, excluding the starting group.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` when the starting group is absent.
    pub fn list_groups(&self, options: ListOptions) -> Result<Vec<GroupInfo>, KeePassError> {
        let start = self.list_start(options.group)?;
        let mut out = Vec::new();
        for_each_listed_group(
            &self.db.root,
            start,
            options.recursive,
            |parent, child, ancestors| {
                out.push(group_snapshot_known(
                    child,
                    Some(uuid::format(&parent.id)),
                    join_path(ancestors, None),
                ));
            },
        );
        Ok(out)
    }

    /// Streams `listGroups` into the bounded JSON envelope.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` when the starting group is absent and
    /// `VAEL_KEEPASS_LIMIT` when the next field would exceed the cap.
    pub fn list_groups_json(&self, options: ListOptions) -> Result<String, KeePassError> {
        let start = self.list_start(options.group)?;
        let mut writer = super::json::BoundedJsonWriter::begin_ok_array()?;
        let mut failed = None;
        for_each_listed_group(
            &self.db.root,
            start,
            options.recursive,
            |parent, child, ancestors| {
                if failed.is_some() {
                    return;
                }
                if let Err(error) = write_live_group(&mut writer, parent, child, ancestors) {
                    failed = Some(error);
                }
            },
        );
        if let Some(error) = failed {
            return Err(error);
        }
        writer.finish()
    }

    /// Searches non-secret fields.
    ///
    /// [`PathComparison::AsciiCaseInsensitive`] matches an ASCII-lowercased
    /// substring. [`PathComparison::Ordinal`] matches the query bytes exactly,
    /// including case.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_INVALID` when the query is empty or too long.
    pub fn search(
        &self,
        query: &str,
        comparison: PathComparison,
    ) -> Result<Vec<SearchHit>, KeePassError> {
        if query.is_empty() || query.chars().count() > MAX_QUERY_CHARS {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "search query must be 1 to 256 characters",
            ));
        }
        let ordinal = comparison == PathComparison::Ordinal;
        let folded;
        let needle = if ordinal {
            query
        } else {
            folded = query.to_ascii_lowercase();
            folded.as_str()
        };
        let mut hits = Vec::new();
        search_group(
            &self.db,
            &self.db.root,
            &mut Vec::new(),
            true,
            needle,
            ordinal,
            &mut |hit| {
                hits.push(hit);
                Ok(())
            },
        )?;
        Ok(hits)
    }

    /// Streams `searchEntries` into the bounded JSON envelope.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_INVALID` for an empty or oversized query and
    /// `VAEL_KEEPASS_LIMIT` when the next hit would exceed the cap.
    pub fn search_json(
        &self,
        query: &str,
        comparison: PathComparison,
    ) -> Result<String, KeePassError> {
        if query.is_empty() || query.chars().count() > MAX_QUERY_CHARS {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "search query must be 1 to 256 characters",
            ));
        }
        let ordinal = comparison == PathComparison::Ordinal;
        let folded;
        let needle = if ordinal {
            query
        } else {
            folded = query.to_ascii_lowercase();
            folded.as_str()
        };
        let mut writer = super::json::BoundedJsonWriter::begin_ok_array()?;
        search_group(
            &self.db,
            &self.db.root,
            &mut Vec::new(),
            true,
            needle,
            ordinal,
            &mut |hit| write_search_hit_bounded(&mut writer, &hit),
        )?;
        writer.finish()
    }

    /// Creates a group under `parent_uuid`.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` for a missing parent and
    /// `VAEL_KEEPASS_INVALID` for an empty name or one containing `/`.
    pub fn create_group(
        &mut self,
        parent_uuid: &str,
        input: &GroupInput,
    ) -> Result<GroupInfo, KeePassError> {
        check_group_name(&input.name)?;
        self.ensure_node_budget(1)?;
        let parent_id = uuid::parse(parent_uuid)?;
        self.ensure_depth(parent_id, 1)?;
        let mut group = new_group(&input.name)?;
        if let Some(notes) = &input.notes {
            check_short("input.notes", notes)?;
            group.notes = notes.clone();
        }
        if let Some(tags) = &input.tags {
            check_tags(tags)?;
            group.tags = tags.clone();
        }
        if let Some(icon_id) = input.icon_id {
            group.icon_id = icon_id;
        }
        let id = group.id;
        let parent =
            find_group_mut(&mut self.db.root, parent_id).ok_or_else(KeePassError::not_found)?;
        parent.groups.push(group);
        let created = find_group(&self.db.root, id).ok_or_else(KeePassError::internal)?;
        Ok(group_snapshot(&self.db, created))
    }

    /// Renames a group.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` for a missing group and
    /// `VAEL_KEEPASS_INVALID` for an invalid name.
    pub fn rename_group(&mut self, uuid: &str, name: &str) -> Result<GroupInfo, KeePassError> {
        check_group_name(name)?;
        let id = uuid::parse(uuid)?;
        let group = find_group_mut(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        group.name = name.to_owned();
        group.times.modified = now_timestamp();
        let group = find_group(&self.db.root, id).ok_or_else(KeePassError::internal)?;
        Ok(group_snapshot(&self.db, group))
    }

    /// Creates an entry under `group_uuid`.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` for a missing group,
    /// `VAEL_KEEPASS_INVALID` for an over-long value, and
    /// `VAEL_KEEPASS_RANDOM` when protected-value protection cannot draw entropy.
    pub fn create_entry(
        &mut self,
        group_uuid: &str,
        input: &EntryInput,
    ) -> Result<EntryInfo, KeePassError> {
        check_short("input.title", &input.title)?;
        check_short("input.username", input.username.as_deref().unwrap_or(""))?;
        check_secret("input.password", input.password.as_deref().unwrap_or(""))?;
        check_short("input.url", input.url.as_deref().unwrap_or(""))?;
        check_secret("input.notes", input.notes.as_deref().unwrap_or(""))?;
        if let Some(tags) = &input.tags {
            check_tags(tags)?;
        }
        self.ensure_node_budget(1)?;
        let group_id = uuid::parse(group_uuid)?;
        let mut entry = new_entry(input.title.clone())?;
        if let Some(username) = &input.username {
            entry.set_username_plaintext(username.clone());
        }
        if let Some(password) = &input.password {
            entry.set_password(protected_password(password.clone())?);
        }
        if let Some(url) = &input.url {
            entry.set_url_plaintext(url.clone());
        }
        if let Some(notes) = &input.notes {
            entry.set_notes_plaintext(notes.clone());
        }
        if let Some(tags) = &input.tags {
            entry.tags = tags.clone();
        }
        if let Some(icon_id) = input.icon_id {
            entry.icon_id = icon_id;
        }
        if let Some(expires) = input.expires {
            apply_expiry(&mut entry.times, expires);
        }
        for field in &input.fields {
            check_short("input.fields.key", &field.key)?;
            check_secret("input.fields.value", &field.value)?;
            if STANDARD_KEYS.contains(&field.key.as_str()) {
                return Err(KeePassError::new(
                    KeePassErrorCode::Invalid,
                    "use updateEntry for standard fields",
                ));
            }
            let built = protected_field(field.key.clone(), field.value.clone(), field.protected)?;
            entry.set_field(built);
        }
        let id = entry.id;
        let group =
            find_group_mut(&mut self.db.root, group_id).ok_or_else(KeePassError::not_found)?;
        group.entries.push(entry);
        let parent = find_group(&self.db.root, group_id).ok_or_else(KeePassError::internal)?;
        let entry = parent
            .entries
            .iter()
            .find(|candidate| candidate.id == id)
            .ok_or_else(KeePassError::internal)?;
        entry_snapshot(&self.db, parent, entry)
    }

    /// Applies a patch to an entry, pushing one history snapshot when a stored
    /// field changes.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND`, `VAEL_KEEPASS_INVALID` for an invalid
    /// value or history limit, and `VAEL_KEEPASS_RANDOM` when protection fails.
    pub fn update_entry(
        &mut self,
        uuid: &str,
        patch: &EntryPatch,
    ) -> Result<EntryInfo, KeePassError> {
        if let Some(title) = &patch.title {
            check_short("patch.title", title)?;
        }
        if let Some(username) = &patch.username {
            check_short("patch.username", username)?;
        }
        if let Some(password) = &patch.password {
            check_secret("patch.password", password)?;
        }
        if let Some(url) = &patch.url {
            check_short("patch.url", url)?;
        }
        if let Some(notes) = &patch.notes {
            check_secret("patch.notes", notes)?;
        }
        if let Some(tags) = &patch.tags {
            check_tags(tags)?;
        }
        let id = uuid::parse(uuid)?;
        let meta = self.db.meta.clone();
        let entry = find_entry_mut(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        let mut changed = false;
        if let Some(title) = &patch.title {
            changed |= entry.title() != Some(title.as_str());
        }
        if let Some(username) = &patch.username {
            changed |= entry.username() != Some(username.as_str());
        }
        if let Some(password) = &patch.password {
            let equal = entry.password().is_some_and(|value| {
                secrets_equal(value, &ProtectedValue::from_text(password.clone())).unwrap_or(false)
            });
            changed |= !equal;
        }
        if let Some(url) = &patch.url {
            changed |= entry.url() != Some(url.as_str());
        }
        if let Some(notes) = &patch.notes {
            changed |= entry.notes() != Some(notes.as_str());
        }
        if let Some(tags) = &patch.tags {
            changed |= entry.tags != *tags;
        }
        if let Some(icon_id) = patch.icon_id {
            changed |= entry.icon_id != icon_id;
        }
        if let Some(expires) = patch.expires {
            let expected = expires.map(timestamp_from_millis);
            let current = entry.times.expires_enabled.then_some(entry.times.expires);
            changed |= expected != current;
        }
        if changed {
            push_history(entry, &meta)?;
            apply_patch(entry, patch)?;
        }
        let parent_id =
            find_entry_parent_id(&self.db.root, id).ok_or_else(KeePassError::internal)?;
        let parent = find_group(&self.db.root, parent_id).ok_or_else(KeePassError::internal)?;
        let entry = parent
            .entries
            .iter()
            .find(|candidate| candidate.id == id)
            .ok_or_else(KeePassError::internal)?;
        entry_snapshot(&self.db, parent, entry)
    }

    /// Upserts a custom field.
    ///
    /// # Errors
    ///
    /// Rejects standard keys, an over-long key or value, and a missing entry.
    pub fn set_field(
        &mut self,
        uuid: &str,
        key: &str,
        value: &str,
        protected: bool,
    ) -> Result<(), KeePassError> {
        check_field_key(key)?;
        check_secret("field.value", value)?;
        let id = uuid::parse(uuid)?;
        let meta = self.db.meta.clone();
        let entry = find_entry_mut(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        let new_value = protected_field(key.to_owned(), value.to_owned(), protected)?;
        let changed = match entry.field(key) {
            Some(existing) => {
                !secrets_equal(&existing.value, &new_value.value).unwrap_or(false)
                    || existing.protected != protected
            }
            None => true,
        };
        if changed {
            push_history(entry, &meta)?;
            entry.set_field(new_value);
            entry.times.modified = now_timestamp();
        }
        Ok(())
    }

    /// Removes a custom field.
    ///
    /// # Errors
    ///
    /// Rejects standard keys and returns `VAEL_KEEPASS_NOT_FOUND` for a missing
    /// field or entry.
    pub fn remove_field(&mut self, uuid: &str, key: &str) -> Result<(), KeePassError> {
        check_field_key(key)?;
        let id = uuid::parse(uuid)?;
        let meta = self.db.meta.clone();
        let entry = find_entry_mut(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        if entry.field(key).is_none() {
            return Err(KeePassError::not_found());
        }
        push_history(entry, &meta)?;
        entry.remove_field(key);
        entry.times.modified = now_timestamp();
        Ok(())
    }

    /// Adds or replaces an attachment.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_LIMIT` when the pool byte or record cap would be
    /// exceeded, and `VAEL_KEEPASS_NOT_FOUND` for a missing entry.
    pub fn set_attachment(
        &mut self,
        uuid: &str,
        name: &str,
        data: Vec<u8>,
        protected: bool,
    ) -> Result<(), KeePassError> {
        check_short("name", name)?;
        let id = uuid::parse(uuid)?;
        if self.db.find_entry(id).is_none() {
            return Err(KeePassError::not_found());
        }
        // Drop unreferenced pool records before the cap check so a replacement
        // is not rejected merely because a previous edit left a dead slot.
        // History snapshots keep their previous records until history is trimmed.
        compact_pool(&mut self.db)?;
        let added = u64::try_from(data.len()).unwrap_or(u64::MAX);
        if added > u64::try_from(self.limits.read.max_binary_record_bytes).unwrap_or(u64::MAX) {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "attachment record exceeds the configured limit",
            ));
        }
        let replaced = self.db.find_entry(id).and_then(|entry| {
            entry
                .attachments
                .iter()
                .find(|attachment| attachment.name == name)
                .map(|attachment| attachment.reference)
        });
        // Discount the replaced record only when this entry is its sole
        // reference and history will not keep a snapshot of it. A history
        // snapshot is taken before the live attachment is replaced, so an
        // enabled history limit keeps the old record alive.
        let history_retains = self.db.meta.history_max_items != Some(0);
        let exclusive = !history_retains
            && replaced.is_some_and(|reference| binary_refcount(&self.db, reference) == 1);
        let replaced_len = if exclusive {
            replaced
                .and_then(|reference| self.db.binary_pool.get(reference))
                .map_or(0, |record| u64::try_from(record.len()).unwrap_or(u64::MAX))
        } else {
            0
        };
        let current = pool_bytes(&self.db);
        let next = current.saturating_sub(replaced_len).saturating_add(added);
        if next > self.limits.read.max_binary_bytes || next > attachment_save_budget(&self.limits) {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "attachment bytes exceed the configured limit",
            ));
        }
        let records = self.db.binary_pool.len();
        let record_budget = if exclusive {
            records.saturating_sub(1)
        } else {
            records
        };
        if record_budget >= self.limits.read.max_binary_records {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "attachment record count exceeds the configured limit",
            ));
        }
        let reference = self
            .db
            .binary_pool
            .add(data, protected)
            .map_err(KeePassError::from_memory_protection)?;
        let meta = self.db.meta.clone();
        let entry = find_entry_mut(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        push_history(entry, &meta)?;
        if let Some(existing) = entry
            .attachments
            .iter_mut()
            .find(|attachment| attachment.name == name)
        {
            existing.reference = reference;
        } else {
            entry.attachments.push(Attachment {
                name: name.to_owned(),
                reference,
            });
        }
        entry.times.modified = now_timestamp();
        Ok(())
    }

    /// Removes an attachment and compacts the binary pool.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` for a missing entry or attachment.
    pub fn remove_attachment(&mut self, uuid: &str, name: &str) -> Result<(), KeePassError> {
        let id = uuid::parse(uuid)?;
        let meta = self.db.meta.clone();
        let entry = find_entry_mut(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        let Some(index) = entry
            .attachments
            .iter()
            .position(|attachment| attachment.name == name)
        else {
            return Err(KeePassError::not_found());
        };
        push_history(entry, &meta)?;
        entry.attachments.remove(index);
        for snapshot in &mut entry.history {
            snapshot
                .attachments
                .retain(|attachment| attachment.name != name);
        }
        entry.times.modified = now_timestamp();
        compact_pool(&mut self.db)
    }

    /// Reveals an entry password.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` or a mapped protection failure.
    pub fn reveal_password(&self, uuid: &str) -> Result<String, KeePassError> {
        let id = uuid::parse(uuid)?;
        let entry = self.db.find_entry(id).ok_or_else(KeePassError::not_found)?;
        // The alpha model always carried a password value; an absent
        // Password field in 0.1 reveals as empty to preserve that surface.
        match entry.password() {
            Some(value) => reveal_text(value),
            None => Ok(String::new()),
        }
    }

    /// Reveals a standard or custom field.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` for a missing entry or field and
    /// `VAEL_KEEPASS_MALFORMED` when the value is not UTF-8.
    pub fn reveal_field(&self, uuid: &str, key: &str) -> Result<String, KeePassError> {
        let id = uuid::parse(uuid)?;
        let entry = self.db.find_entry(id).ok_or_else(KeePassError::not_found)?;
        match key {
            "Title" | "UserName" | "Password" | "URL" | "Notes" => reveal_entry_field(entry, key),
            _ => {
                let field = entry.field(key).ok_or_else(KeePassError::not_found)?;
                reveal_text(&field.value)
            }
        }
    }

    /// Reveals attachment bytes.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` for a missing entry or attachment.
    pub fn reveal_attachment(&self, uuid: &str, name: &str) -> Result<Vec<u8>, KeePassError> {
        let id = uuid::parse(uuid)?;
        let entry = self.db.find_entry(id).ok_or_else(KeePassError::not_found)?;
        let attachment = entry
            .attachments
            .iter()
            .find(|attachment| attachment.name == name)
            .ok_or_else(KeePassError::not_found)?;
        let record = self
            .db
            .binary_pool
            .get(attachment.reference)
            .ok_or_else(KeePassError::not_found)?;
        record
            .with_revealed_bytes(|bytes| bytes.to_vec())
            .map_err(KeePassError::from_memory_protection)
    }

    /// Returns redacted history snapshots, oldest first.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` for a missing entry.
    pub fn history(&self, uuid: &str) -> Result<Vec<EntryInfo>, KeePassError> {
        let id = uuid::parse(uuid)?;
        let entry = self.db.find_entry(id).ok_or_else(KeePassError::not_found)?;
        let parent_id =
            find_entry_parent_id(&self.db.root, id).ok_or_else(KeePassError::internal)?;
        let parent = find_group(&self.db.root, parent_id).ok_or_else(KeePassError::internal)?;
        let path = entry_path_with_title(&self.db, entry, &entry_display_title(&self.db, entry))
            .unwrap_or_default();
        entry
            .history
            .iter()
            .map(|snapshot| {
                let mut info = entry_snapshot(&self.db, parent, snapshot)?;
                info.path = path.clone();
                Ok(info)
            })
            .collect()
    }

    /// Streams `entryHistory` into the bounded JSON envelope.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` for a missing entry and
    /// `VAEL_KEEPASS_LIMIT` when the next snapshot would exceed the cap.
    pub fn history_json(&self, uuid: &str) -> Result<String, KeePassError> {
        let id = uuid::parse(uuid)?;
        let entry = self.db.find_entry(id).ok_or_else(KeePassError::not_found)?;
        let parent_id =
            find_entry_parent_id(&self.db.root, id).ok_or_else(KeePassError::internal)?;
        let parent = find_group(&self.db.root, parent_id).ok_or_else(KeePassError::internal)?;
        let title = entry_display_title(&self.db, entry);
        let mut ancestors = Vec::new();
        let _ = fill_entry_ancestors(&self.db.root, id, &mut ancestors);
        let mut writer = super::json::BoundedJsonWriter::begin_ok_array()?;
        for snapshot in &entry.history {
            write_history_snapshot(&mut writer, &self.db, parent, snapshot, &ancestors, &title)?;
        }
        writer.finish()
    }

    /// Restores a history snapshot and pushes the replaced live entry.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` for a missing entry or
    /// `VAEL_KEEPASS_INVALID` for an out-of-range index or invalid history limit.
    pub fn restore_history(&mut self, uuid: &str, index: usize) -> Result<EntryInfo, KeePassError> {
        let id = uuid::parse(uuid)?;
        let meta = self.db.meta.clone();
        let entry = find_entry_mut(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        if index >= entry.history.len() {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "history index is out of range",
            ));
        }
        if !neotales_keepass::history_limits_valid(&meta) {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "history limits are invalid",
            ));
        }
        let snapshot = entry.history[index].clone();
        let mut previous = entry.clone();
        previous.history.clear();
        let mut history = std::mem::take(&mut entry.history);
        history.push(previous);
        trim_history(&mut history, &meta);
        *entry = snapshot;
        entry.history = history;
        entry.times.modified = now_timestamp();
        let parent_id =
            find_entry_parent_id(&self.db.root, id).ok_or_else(KeePassError::internal)?;
        let parent = find_group(&self.db.root, parent_id).ok_or_else(KeePassError::internal)?;
        let entry = parent
            .entries
            .iter()
            .find(|candidate| candidate.id == id)
            .ok_or_else(KeePassError::internal)?;
        entry_snapshot(&self.db, parent, entry)
    }

    /// Generates a TOTP code for an entry.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` when no OTP field is present and
    /// `VAEL_KEEPASS_MALFORMED` when a present field is invalid.
    pub fn totp(&self, uuid: &str, timestamp: u64) -> Result<String, KeePassError> {
        let id = uuid::parse(uuid)?;
        let entry = self.db.find_entry(id).ok_or_else(KeePassError::not_found)?;
        let uri = otp::read_entry_otp(entry)?;
        if uri.encoder() == neotales_keepass::OtpEncoder::Steam && uri.secret().len() < 16 {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "Steam OTP secret must be at least 16 bytes",
            ));
        }
        let code = uri
            .generate_code(timestamp)
            .map_err(KeePassError::from_kdbx)?;
        Ok(code.as_str().to_owned())
    }

    /// Stores an `otpauth://` URI as a protected `otp` field.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_MALFORMED` for an invalid URI and
    /// `VAEL_KEEPASS_NOT_FOUND` for a missing entry.
    pub fn set_otp(&mut self, uuid: &str, uri: &str) -> Result<(), KeePassError> {
        let otp_uri = zeroize::Zeroizing::new(uri.to_owned());
        let parsed = OtpUri::parse(otp_uri.as_str()).map_err(KeePassError::from_kdbx)?;
        let id = uuid::parse(uuid)?;
        let meta = self.db.meta.clone();
        let entry = find_entry_mut(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        // Work on a probe clone first: 0.1 OTP writes are fallible and must
        // not leave a history snapshot pushed behind a failed write. Push
        // history onto the probe (pre-write snapshot), write once, then
        // swap the probe in—avoiding a double `write_otp`.
        let mut probe = entry.clone();
        push_history(&mut probe, &meta)?;
        otp::write_otp(&mut probe, &parsed)?;
        probe.times.modified = now_timestamp();
        *entry = probe;
        Ok(())
    }

    /// Builds an `otpauth://` URI from parameters and stores it.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_MALFORMED` for invalid parameters and
    /// `VAEL_KEEPASS_NOT_FOUND` for a missing entry.
    pub fn set_otp_params(
        &mut self,
        uuid: &str,
        params: OtpUriParams<'_>,
    ) -> Result<(), KeePassError> {
        let uri = otp::uri_from_params(params)?;
        let id = uuid::parse(uuid)?;
        let meta = self.db.meta.clone();
        let entry = find_entry_mut(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        // See `set_otp`: history on the probe, one write, then swap in.
        let mut probe = entry.clone();
        push_history(&mut probe, &meta)?;
        otp::write_otp(&mut probe, &uri)?;
        probe.times.modified = now_timestamp();
        *entry = probe;
        Ok(())
    }

    /// Removes every KeePass OTP field and reports whether any was present.
    ///
    /// This removes the modern KeePassXC `otp` field plus the KeePass 2.x
    /// fallback fields (`TimeOtp-*`, `HmacOtp-*`, `TOTP Seed`, `TOTP Settings`)
    /// from the live entry **and** from its history snapshots. History is a
    /// secret-bearing copy: leaving the seed in a snapshot would keep it in the
    /// saved file, so clearing OTP clears it everywhere. The affected history
    /// snapshots are otherwise unchanged. `hasOtp` is `false` afterwards.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` for a missing entry.
    pub fn clear_otp(&mut self, uuid: &str) -> Result<bool, KeePassError> {
        let id = uuid::parse(uuid)?;
        let meta = self.db.meta.clone();
        let entry = find_entry_mut(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        if !otp::has_otp_field(entry) && !entry.fields().iter().any(|f| otp::is_otp_field(f.key()))
        {
            return Ok(false);
        }
        push_history(entry, &meta)?;
        let removed = otp::remove_otp_fields(entry);
        for snapshot in &mut entry.history {
            otp::remove_otp_fields(snapshot);
        }
        entry.times.modified = now_timestamp();
        Ok(removed)
    }

    /// Moves an entry or group.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_INVALID` for the root or recycle-bin group,
    /// `VAEL_KEEPASS_CYCLE` for a group moved into its own descendant, and
    /// `VAEL_KEEPASS_NOT_FOUND` for a missing node or destination.
    pub fn move_node(&mut self, uuid: &str, new_parent_uuid: &str) -> Result<(), KeePassError> {
        let id = uuid::parse(uuid)?;
        let new_parent_id = uuid::parse(new_parent_uuid)?;
        if id == self.db.root.id {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "cannot move the root group",
            ));
        }
        let bin_id = self.recycle_bin_id();
        if Some(id) == bin_id {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "cannot move the recycle-bin group",
            ));
        }
        if find_group(&self.db.root, new_parent_id).is_none() {
            return Err(KeePassError::not_found());
        }
        if let Some(group) = find_group(&self.db.root, id)
            && (is_descendant(group, new_parent_id) || id == new_parent_id)
        {
            return Err(KeePassError::cycle());
        }
        let added = find_group(&self.db.root, id)
            .map(subtree_depth)
            .unwrap_or(1);
        self.ensure_depth(new_parent_id, added)?;
        let now = now_timestamp();
        if self.db.find_entry(id).is_some() {
            let old_parent =
                find_entry_parent_id(&self.db.root, id).ok_or_else(KeePassError::internal)?;
            let mut entry =
                take_entry(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
            entry.previous_parent_group_id = old_parent;
            entry.times.location_changed = now;
            let parent = find_group_mut(&mut self.db.root, new_parent_id)
                .ok_or_else(KeePassError::not_found)?;
            parent.entries.push(entry);
            return Ok(());
        }
        if let Some(group) = find_group(&self.db.root, id) {
            let old_parent =
                find_parent_group_id(&self.db.root, id).ok_or_else(KeePassError::internal)?;
            let _ = group;
            let mut group =
                take_group(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
            group.previous_parent_group_id = old_parent;
            group.times.location_changed = now;
            let parent = find_group_mut(&mut self.db.root, new_parent_id)
                .ok_or_else(KeePassError::not_found)?;
            parent.groups.push(group);
            return Ok(());
        }
        Err(KeePassError::not_found())
    }

    /// Deletes an entry by recycle or purge.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` for a missing entry.
    pub fn delete_entry(&mut self, uuid: &str, options: DeleteOptions) -> Result<(), KeePassError> {
        let id = uuid::parse(uuid)?;
        if self.db.find_entry(id).is_none() {
            return Err(KeePassError::not_found());
        }
        let parent = find_entry_parent_id(&self.db.root, id).ok_or_else(KeePassError::internal)?;
        let bin_id = self.recycle_bin_id();
        let mode = resolve_delete_mode(self, parent, bin_id, options.mode);
        match mode {
            DeleteMode::Recycle => {
                let bin_id = self.ensure_recycle_bin()?;
                if parent == bin_id {
                    self.purge_entry(id)?;
                    return Ok(());
                }
                self.move_node(uuid, &uuid::format(&bin_id))
            }
            DeleteMode::Purge => self.purge_entry(id),
        }
    }

    /// Deletes a group by recycle or purge.
    ///
    /// # Errors
    ///
    /// Rejects the root and recycle-bin group, and returns
    /// `VAEL_KEEPASS_NOT_FOUND` for a missing group.
    pub fn delete_group(&mut self, uuid: &str, options: DeleteOptions) -> Result<(), KeePassError> {
        let id = uuid::parse(uuid)?;
        if id == self.db.root.id || Some(id) == self.recycle_bin_id() {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "cannot delete the root or recycle-bin group",
            ));
        }
        if self.db.find_group(id).is_none() {
            return Err(KeePassError::not_found());
        }
        let parent = find_parent_group_id(&self.db.root, id).ok_or_else(KeePassError::internal)?;
        let bin_id = self.recycle_bin_id();
        let mode = resolve_delete_mode(self, parent, bin_id, options.mode);
        match mode {
            DeleteMode::Recycle => {
                let bin_id = self.ensure_recycle_bin()?;
                if parent == bin_id {
                    self.purge_group(id)?;
                    return Ok(());
                }
                self.move_node(uuid, &uuid::format(&bin_id))
            }
            DeleteMode::Purge => self.purge_group(id),
        }
    }

    /// Purges every direct child of the recycle bin and returns the count.
    ///
    /// # Errors
    ///
    /// No error when the bin is absent.
    pub fn empty_recycle_bin(&mut self) -> Result<u32, KeePassError> {
        let Some(bin_id) = self.recycle_bin_id() else {
            return Ok(0);
        };
        let (entries, groups) = {
            let bin = find_group(&self.db.root, bin_id).ok_or_else(KeePassError::internal)?;
            (
                bin.entries.iter().map(|entry| entry.id).collect::<Vec<_>>(),
                bin.groups.iter().map(|group| group.id).collect::<Vec<_>>(),
            )
        };
        let count = u32::try_from(entries.len() + groups.len()).unwrap_or(u32::MAX);
        for id in entries {
            self.purge_entry(id)?;
        }
        for id in groups {
            self.purge_group(id)?;
        }
        compact_pool(&mut self.db)?;
        Ok(count)
    }

    /// Merges another document into this one.
    ///
    /// Metadata and deleted objects are not merged. The limit check uses the
    /// post-merge union of entry/group UUIDs and attachment bytes, not the sum
    /// of the two trees, so merging a vault with a copy of itself stays within
    /// a budget the live document already satisfies.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_LIMIT` when the merged document would exceed the
    /// entry, group, or binary-byte budget, and `VAEL_KEEPASS_INVALID` when a
    /// source attachment references a missing pool record.
    pub fn merge(
        &mut self,
        source: &Vault,
        strategy: MergeStrategyOption,
    ) -> Result<(), KeePassError> {
        let snapshot = self.db.clone();
        if let Err(error) = self.db.merge_from(&source.db, strategy.to_crate()) {
            self.db = snapshot;
            return Err(KeePassError::from_kdbx(error));
        }
        if count_nodes(&self.db) > self.limits.max_entries {
            self.db = snapshot;
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "merged entry count exceeds the configured limit",
            ));
        }
        if pool_bytes(&self.db) > self.limits.read.max_binary_bytes
            || pool_bytes(&self.db) > attachment_save_budget(&self.limits)
        {
            self.db = snapshot;
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "merged attachment bytes exceed the configured limit",
            ));
        }
        if self.db.binary_pool.len() > self.limits.read.max_binary_records {
            self.db = snapshot;
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "merged attachment record count exceeds the configured limit",
            ));
        }
        if self
            .db
            .binary_pool
            .records()
            .iter()
            .any(|record| record.len() > self.limits.read.max_binary_record_bytes)
        {
            self.db = snapshot;
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "merged attachment record exceeds the configured limit",
            ));
        }
        if let Err(error) = enforce_loaded_bounds(&mut self.db, &self.limits) {
            self.db = snapshot;
            return Err(error);
        }
        Ok(())
    }

    fn ensure_depth(&self, parent: KdbxUuid, added: usize) -> Result<(), KeePassError> {
        let parent_depth = group_depth(&self.db.root, parent).unwrap_or(1);
        let next = parent_depth.saturating_add(added);
        if next > self.limits.read.max_xml_depth {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "KDBX group depth exceeds the configured limit",
            ));
        }
        Ok(())
    }

    fn ensure_node_budget(&self, additional: u64) -> Result<(), KeePassError> {
        let next = count_nodes(&self.db).saturating_add(additional);
        if next > self.limits.max_entries {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "KDBX entry count exceeds the configured limit",
            ));
        }
        Ok(())
    }

    fn recycle_bin_id(&self) -> Option<KdbxUuid> {
        let id = self.db.meta.recycle_bin_uuid;
        if id.is_zero() {
            return None;
        }
        find_group(&self.db.root, id).map(|group| group.id)
    }

    fn ensure_recycle_bin(&mut self) -> Result<KdbxUuid, KeePassError> {
        if let Some(id) = self.recycle_bin_id() {
            return Ok(id);
        }
        self.ensure_node_budget(1)?;
        self.ensure_depth(self.db.root.id, 1)?;
        let mut group = new_group("Recycle Bin")?;
        let id = group.id;
        group.icon_id = 43;
        self.db.root.groups.push(group);
        self.db.meta.recycle_bin_uuid = id;
        self.db.meta.recycle_bin_enabled = true;
        self.db.meta.recycle_bin_changed = Some(now_timestamp());
        Ok(id)
    }

    fn purge_entry(&mut self, id: KdbxUuid) -> Result<(), KeePassError> {
        let entry = take_entry(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        self.db.deleted_objects.push(DeletedObject {
            id,
            deleted_at: now_timestamp(),
        });
        drop(entry);
        compact_pool(&mut self.db)
    }

    fn purge_group(&mut self, id: KdbxUuid) -> Result<(), KeePassError> {
        let group = take_group(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        let now = now_timestamp();
        collect_deleted_group(&group, now, &mut self.db.deleted_objects);
        drop(group);
        compact_pool(&mut self.db)
    }

    /// Returns a copy of the document for an off-thread save.
    #[must_use]
    pub fn snapshot(&self) -> Self {
        Self {
            db: self.db.clone(),
            limits: self.limits,
            write_options: self.write_options,
            loaded_version: self.loaded_version,
            kdbx3_rounds: self.kdbx3_rounds,
            kdbx3_compression: self.kdbx3_compression,
        }
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// The result of a UUID lookup.
#[derive(Clone, Debug)]
pub enum FindResult {
    /// An entry snapshot.
    Entry(EntryInfo),
    /// A group snapshot.
    Group(GroupInfo),
}

fn check_field_key(key: &str) -> Result<(), KeePassError> {
    if key.is_empty() || key.len() > MAX_SHORT_TEXT_BYTES {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            "invalid KDBX field key",
        ));
    }
    if STANDARD_KEYS.contains(&key) {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            "use updateEntry for standard fields",
        ));
    }
    Ok(())
}

/// Reveals a standard entry field by key, mapping the crate error the same
/// way [`reveal_text`] maps a protected value.
fn reveal_entry_field(entry: &Entry, key: &str) -> Result<String, KeePassError> {
    let revealed = entry.reveal_field(key).map_err(|error| {
        if error.kind == neotales_keepass::KdbxFailureKind::Malformed {
            KeePassError::new(KeePassErrorCode::Malformed, "revealed value is not UTF-8")
        } else {
            KeePassError::from_kdbx(error)
        }
    })?;
    match revealed {
        // Absent standard fields read as empty, matching the alpha model's
        // always-present string properties (see `reveal_password`).
        Some(text) => Ok(text.as_str().to_owned()),
        None => Ok(String::new()),
    }
}

fn reveal_text(value: &ProtectedValue) -> Result<String, KeePassError> {
    value
        .reveal_text()
        .map(|text| text.as_str().to_owned())
        .map_err(|error| {
            if error.kind == neotales_keepass::KdbxFailureKind::Malformed {
                KeePassError::new(KeePassErrorCode::Malformed, "revealed value is not UTF-8")
            } else {
                KeePassError::from_kdbx(error)
            }
        })
}

fn apply_expiry(times: &mut KeePassTimes, expires: Option<f64>) {
    match expires {
        Some(value) => {
            times.expires_enabled = true;
            times.expires = timestamp_from_millis(value);
        }
        None => {
            times.expires_enabled = false;
            times.expires = KdbxTimestamp::default();
        }
    }
}

fn apply_patch(entry: &mut Entry, patch: &EntryPatch) -> Result<(), KeePassError> {
    // Standard fields live in the entry field list in neotales-keepass 0.1;
    // the plaintext setters preserve order and disk protection flags. The
    // password setter updates the field in place (creating it protected
    // when absent), replacing the alpha-era pair of assignments.
    if let Some(title) = &patch.title {
        entry.set_title_plaintext(title.clone());
    }
    if let Some(username) = &patch.username {
        entry.set_username_plaintext(username.clone());
    }
    if let Some(password) = &patch.password {
        entry.set_password(protected_password(password.clone())?);
    }
    if let Some(url) = &patch.url {
        entry.set_url_plaintext(url.clone());
    }
    if let Some(notes) = &patch.notes {
        entry.set_notes_plaintext(notes.clone());
    }
    if let Some(tags) = &patch.tags {
        entry.tags = tags.clone();
    }
    if let Some(icon_id) = patch.icon_id {
        entry.icon_id = icon_id;
    }
    if let Some(expires) = patch.expires {
        apply_expiry(&mut entry.times, expires);
    }
    entry.times.modified = now_timestamp();
    Ok(())
}

fn push_history(entry: &mut Entry, meta: &KeePassMeta) -> Result<(), KeePassError> {
    if !neotales_keepass::history_limits_valid(meta) {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            "history limits are invalid",
        ));
    }
    let mut snapshot = entry.clone();
    snapshot.history.clear();
    entry.history.push(snapshot);
    trim_history(&mut entry.history, meta);
    Ok(())
}

const FALLBACK_HISTORY_ITEMS: usize = 100;
const FALLBACK_HISTORY_BYTES: u64 = 16 * 1024 * 1024;

fn trim_history(history: &mut Vec<Entry>, meta: &KeePassMeta) {
    let item_limit = match meta.history_max_items {
        Some(limit) if limit >= 0 => usize::try_from(limit)
            .unwrap_or(usize::MAX)
            .min(FALLBACK_HISTORY_ITEMS),
        _ => FALLBACK_HISTORY_ITEMS,
    };
    while history.len() > item_limit {
        history.remove(0);
    }
    let byte_limit = match meta.history_max_size {
        Some(limit) if limit >= 0 => u64::try_from(limit)
            .unwrap_or(u64::MAX)
            .min(FALLBACK_HISTORY_BYTES),
        _ => FALLBACK_HISTORY_BYTES,
    };
    let mut total: u64 = history.iter().map(entry_approx_size).sum();
    while total > byte_limit && !history.is_empty() {
        let removed = history.remove(0);
        total = total.saturating_sub(entry_approx_size(&removed));
    }
}

/// Approximate serialized size of a history snapshot, excluding attachment
/// bytes (those are bounded separately in the binary pool).
fn entry_approx_size(entry: &Entry) -> u64 {
    let mut total = entry.title().unwrap_or_default().len()
        + entry.username().unwrap_or_default().len()
        + entry.password().map_or(0, |value| value.len())
        + entry.url().unwrap_or_default().len()
        + entry.override_url.len()
        + entry.notes().unwrap_or_default().len();
    for tag in &entry.tags {
        total = total.saturating_add(tag.len());
    }
    for field in entry.fields() {
        total = total
            .saturating_add(field.key().len())
            .saturating_add(field.value.len());
    }
    for attachment in &entry.attachments {
        total = total.saturating_add(attachment.name.len());
    }
    u64::try_from(total).unwrap_or(u64::MAX)
}

/// Counts groups plus live entries.
///
/// History snapshots are excluded: they are bounded by `history_max_items` /
/// `history_max_size`, so editing an entry cannot push a vault that was under
/// `max_entries` over that cap on reopen.
fn count_nodes(db: &KeePassDatabase) -> u64 {
    let mut groups = 0u64;
    let mut entries = 0u64;
    db.walk(
        |_| groups = groups.saturating_add(1),
        |_| entries = entries.saturating_add(1),
    );
    groups.saturating_add(entries)
}

/// Reads the KDBX minor/major version at bytes 8..12.
///
/// Signatures must match the KeePass magic. Newly created vaults have no
/// header, so callers keep `None` until the first successful open.
fn kdbx4_only_override(overrides: &SaveOverrides) -> bool {
    matches!(overrides.cipher, Some(KdbxOuterCipher::ChaCha20))
        || matches!(overrides.kdf, Some(KdbxKdf::Argon2d | KdbxKdf::Argon2id))
        || overrides.argon2_memory_kib.is_some()
        || overrides.argon2_time.is_some()
        || overrides.argon2_lanes.is_some()
}

fn kdbx3_header_params(bytes: &[u8]) -> (Option<u64>, Option<KdbxCompression>) {
    if bytes.len() < 12 {
        return (None, None);
    }
    let mut offset = 12usize;
    let mut rounds = None;
    let mut compression = None;
    while offset + 3 <= bytes.len() {
        let id = bytes[offset];
        let len = u16::from_le_bytes([bytes[offset + 1], bytes[offset + 2]]) as usize;
        offset += 3;
        if offset + len > bytes.len() {
            break;
        }
        let value = &bytes[offset..offset + len];
        offset += len;
        if id == 0 {
            break;
        }
        if id == 3 && value.len() == 4 {
            let flag = u32::from_le_bytes(value.try_into().unwrap_or([0; 4]));
            compression = Some(if flag == 0 {
                KdbxCompression::None
            } else {
                KdbxCompression::GZip
            });
        }
        if id == 6 && value.len() == 8 {
            rounds = Some(u64::from_le_bytes(value.try_into().unwrap_or([0; 8])));
        }
    }
    (rounds, compression)
}

fn loaded_version_from_header(bytes: &[u8]) -> Option<&'static str> {
    const SIG1: u32 = 0x9aa2_d903;
    const SIG2: u32 = 0xb54b_fb67;
    if bytes.len() < 12 {
        return None;
    }
    let sig1 = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
    let sig2 = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    if sig1 != SIG1 || sig2 != SIG2 {
        return None;
    }
    let minor = u16::from_le_bytes(bytes[8..10].try_into().ok()?);
    let major = u16::from_le_bytes(bytes[10..12].try_into().ok()?);
    match (major, minor) {
        (3, 0 | 1) => Some("3.1"),
        (4, 0) => Some("4.0"),
        (4, 1) => Some("4.1"),
        _ => None,
    }
}

/// Byte budget for the binary pool that still leaves XML, header, and HMAC
/// framing inside `max_input_bytes` on save.
fn attachment_save_budget(limits: &Limits) -> u64 {
    let input = limits.read.max_input_bytes;
    let headroom = (input / 8).max(64 * 1024).min(input / 2);
    input.saturating_sub(headroom)
}

/// Constant-time equality of two protected values.
///
/// Reveals into zeroizing buffers and XOR-folds the lengths and every byte so
/// a differing prefix does not return early.
fn secrets_equal(left: &ProtectedValue, right: &ProtectedValue) -> Result<bool, KeePassError> {
    let left_bytes = left.reveal_bytes().map_err(KeePassError::from_kdbx)?;
    let right_bytes = right.reveal_bytes().map_err(KeePassError::from_kdbx)?;
    Ok(constant_time_eq(
        left_bytes.as_slice(),
        right_bytes.as_slice(),
    ))
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut diff = left.len() ^ right.len();
    let shared = left.len().min(right.len());
    let mut index = 0;
    while index < shared {
        diff |= usize::from(left[index] ^ right[index]);
        index += 1;
    }
    diff == 0
}

fn field_matches(haystack: &str, needle: &str, ordinal: bool) -> bool {
    if ordinal {
        haystack.contains(needle)
    } else {
        haystack.to_ascii_lowercase().contains(needle)
    }
}

fn group_depth(group: &Group, id: KdbxUuid) -> Option<usize> {
    fn walk(group: &Group, id: KdbxUuid, depth: usize) -> Option<usize> {
        if group.id == id {
            return Some(depth);
        }
        for child in &group.groups {
            if let Some(found) = walk(child, id, depth + 1) {
                return Some(found);
            }
        }
        None
    }
    walk(group, id, 1)
}

fn subtree_depth(group: &Group) -> usize {
    1 + group.groups.iter().map(subtree_depth).max().unwrap_or(0)
}

fn enforce_loaded_bounds(db: &mut KeePassDatabase, limits: &Limits) -> Result<(), KeePassError> {
    if subtree_depth(&db.root) > limits.read.max_xml_depth {
        return Err(KeePassError::new(
            KeePassErrorCode::Limit,
            "KDBX group depth exceeds the configured limit",
        ));
    }
    let meta = db.meta.clone();
    fn trim_entries(group: &mut Group, meta: &KeePassMeta) {
        for entry in &mut group.entries {
            trim_history(&mut entry.history, meta);
        }
        for child in &mut group.groups {
            trim_entries(child, meta);
        }
    }
    trim_entries(&mut db.root, &meta);
    Ok(())
}

fn binary_refcount(db: &KeePassDatabase, reference: usize) -> usize {
    let mut count = 0usize;
    fn walk_entry(entry: &Entry, reference: usize, count: &mut usize) {
        for attachment in &entry.attachments {
            if attachment.reference == reference {
                *count = count.saturating_add(1);
            }
        }
        for snapshot in &entry.history {
            walk_entry(snapshot, reference, count);
        }
    }
    fn walk_group(group: &Group, reference: usize, count: &mut usize) {
        for entry in &group.entries {
            walk_entry(entry, reference, count);
        }
        for child in &group.groups {
            walk_group(child, reference, count);
        }
    }
    walk_group(&db.root, reference, &mut count);
    count
}

fn pool_bytes(db: &KeePassDatabase) -> u64 {
    db.binary_pool
        .records()
        .iter()
        .map(|record| u64::try_from(record.len()).unwrap_or(u64::MAX))
        .fold(0u64, u64::saturating_add)
}

fn resolve_delete_mode(
    vault: &Vault,
    parent: KdbxUuid,
    bin: Option<KdbxUuid>,
    explicit: Option<DeleteMode>,
) -> DeleteMode {
    if let Some(mode) = explicit {
        return mode;
    }
    let in_bin = bin.is_some_and(|bin| parent == bin);
    if vault.db.meta.recycle_bin_enabled && !in_bin {
        DeleteMode::Recycle
    } else {
        DeleteMode::Purge
    }
}

/// Rebuilds the binary pool from still-referenced records.
///
/// neotales-keepass 0.1 removed the alpha's duplicated KDBX 3
/// `meta.legacy_binaries` vector: one pool serves every format now, and
/// save never falls back to stale legacy copies, so rebuilding this pool
/// is the whole compaction.
fn compact_pool(db: &mut KeePassDatabase) -> Result<(), KeePassError> {
    let old = std::mem::take(&mut db.binary_pool);
    let mut new_pool = BinaryPool::default();
    let mut mapping: BTreeMap<usize, usize> = BTreeMap::new();
    fn remap_entry(
        entry: &mut Entry,
        old: &BinaryPool,
        new_pool: &mut BinaryPool,
        mapping: &mut BTreeMap<usize, usize>,
    ) -> Result<(), KeePassError> {
        for attachment in &mut entry.attachments {
            let next = match mapping.get(&attachment.reference) {
                Some(value) => *value,
                None => {
                    let record = old
                        .get(attachment.reference)
                        .ok_or_else(KeePassError::not_found)?;
                    let bytes = record
                        .with_revealed_bytes(|bytes| bytes.to_vec())
                        .map_err(KeePassError::from_memory_protection)?;
                    let index = new_pool
                        .add(bytes, record.protected)
                        .map_err(KeePassError::from_memory_protection)?;
                    mapping.insert(attachment.reference, index);
                    index
                }
            };
            attachment.reference = next;
        }
        for snapshot in &mut entry.history {
            remap_entry(snapshot, old, new_pool, mapping)?;
        }
        Ok(())
    }
    fn remap_group(
        group: &mut Group,
        old: &BinaryPool,
        new_pool: &mut BinaryPool,
        mapping: &mut BTreeMap<usize, usize>,
    ) -> Result<(), KeePassError> {
        for entry in &mut group.entries {
            remap_entry(entry, old, new_pool, mapping)?;
        }
        for child in &mut group.groups {
            remap_group(child, old, new_pool, mapping)?;
        }
        Ok(())
    }
    let remapped = remap_group(&mut db.root, &old, &mut new_pool, &mut mapping);
    if let Err(error) = remapped {
        // Restore the original pool rather than leaving the document empty.
        db.binary_pool = old;
        return Err(error);
    }
    drop(old);
    db.binary_pool = new_pool;
    Ok(())
}

/// Builds OTP URI parameters from public option values.
#[allow(clippy::too_many_arguments)]
pub fn otp_uri_params<'a>(
    kind: OtpKind,
    account: &'a str,
    issuer: Option<&'a str>,
    secret: &'a str,
    algorithm: OtpAlgorithm,
    digits: OtpDigits,
    counter: Option<u64>,
    period: Option<u64>,
    encoder: OtpEncoder,
) -> OtpUriParams<'a> {
    OtpUriParams {
        kind,
        account,
        issuer,
        secret,
        algorithm,
        digits,
        counter,
        period,
        encoder,
    }
}

/// Returns a parsed OTP configuration for a URI.
///
/// # Errors
///
/// See [`otp::parse_otp_uri`].
pub fn parse_otp(uri: &str) -> Result<OtpConfig, KeePassError> {
    otp::parse_otp_uri(uri)
}

fn list_start(vault: &Vault, group: Option<KdbxUuid>) -> Result<&Group, KeePassError> {
    match group {
        Some(id) => find_group(&vault.db.root, id).ok_or_else(KeePassError::not_found),
        None => Ok(&vault.db.root),
    }
}

impl Vault {
    fn list_start(&self, group: Option<KdbxUuid>) -> Result<&Group, KeePassError> {
        list_start(self, group)
    }
}

fn fill_group_ancestors<'a>(group: &'a Group, target: KdbxUuid, stack: &mut Vec<&'a str>) -> bool {
    if group.id == target {
        return true;
    }
    for child in &group.groups {
        stack.push(child.name.as_str());
        if fill_group_ancestors(child, target, stack) {
            return true;
        }
        stack.pop();
    }
    false
}

fn fill_entry_ancestors<'a>(group: &'a Group, target: KdbxUuid, stack: &mut Vec<&'a str>) -> bool {
    if group.entries.iter().any(|entry| entry.id == target) {
        return true;
    }
    for child in &group.groups {
        stack.push(child.name.as_str());
        if fill_entry_ancestors(child, target, stack) {
            return true;
        }
        stack.pop();
    }
    false
}

fn join_path(ancestors: &[&str], leaf: Option<&str>) -> String {
    let mut out = String::new();
    for (index, part) in ancestors.iter().enumerate() {
        if index > 0 {
            out.push('/');
        }
        out.push_str(part);
    }
    if let Some(leaf) = leaf {
        if !ancestors.is_empty() {
            out.push('/');
        }
        out.push_str(leaf);
    }
    out
}

fn for_each_listed_entry<'a, E>(
    db: &'a KeePassDatabase,
    start: &'a Group,
    recursive: bool,
    mut emit: impl FnMut(&'a KeePassDatabase, &'a Group, &'a Entry, &[&str]) -> Result<(), E>,
) -> Result<(), E> {
    let mut ancestors = Vec::new();
    if start.id != db.root.id {
        let _ = fill_group_ancestors(&db.root, start.id, &mut ancestors);
    }
    fn visit<'a, E>(
        db: &'a KeePassDatabase,
        group: &'a Group,
        ancestors: &mut Vec<&'a str>,
        recursive: bool,
        emit: &mut impl FnMut(&'a KeePassDatabase, &'a Group, &'a Entry, &[&str]) -> Result<(), E>,
    ) -> Result<(), E> {
        for entry in &group.entries {
            emit(db, group, entry, ancestors)?;
        }
        if recursive {
            for child in &group.groups {
                ancestors.push(child.name.as_str());
                visit(db, child, ancestors, true, emit)?;
                ancestors.pop();
            }
        }
        Ok(())
    }
    visit(db, start, &mut ancestors, recursive, &mut emit)
}

fn for_each_listed_group<'a>(
    root: &'a Group,
    start: &'a Group,
    recursive: bool,
    mut emit: impl FnMut(&'a Group, &'a Group, &[&str]),
) {
    let mut ancestors = Vec::new();
    if start.id != root.id {
        let _ = fill_group_ancestors(root, start.id, &mut ancestors);
    }
    fn visit<'a>(
        parent: &'a Group,
        ancestors: &mut Vec<&'a str>,
        recursive: bool,
        emit: &mut impl FnMut(&'a Group, &'a Group, &[&str]),
    ) {
        for child in &parent.groups {
            ancestors.push(child.name.as_str());
            emit(parent, child, ancestors);
            if recursive {
                visit(child, ancestors, true, emit);
            }
            ancestors.pop();
        }
    }
    visit(start, &mut ancestors, recursive, &mut emit);
}

fn write_live_entry(
    writer: &mut super::json::BoundedJsonWriter,
    db: &KeePassDatabase,
    parent: &Group,
    entry: &Entry,
    ancestors: &[&str],
    path_leaf: Option<&str>,
) -> Result<(), KeePassError> {
    let mark = writer.begin_item()?;
    let result = (|| {
        writer.push_str("{\"kind\":\"entry\",\"uuid\":")?;
        let uuid = uuid::format(&entry.id);
        writer.push_escaped(&uuid)?;
        writer.push_str(",\"parentUuid\":")?;
        let parent_uuid = uuid::format(&parent.id);
        writer.push_escaped(&parent_uuid)?;
        writer.push_str(",\"path\":")?;
        let title = entry_display_title(db, entry);
        let path_leaf = path_leaf.unwrap_or(title.as_str());
        writer.push_joined_path(ancestors, Some(path_leaf))?;
        writer.push_str(",\"title\":")?;
        writer.push_escaped(&title)?;
        writer.push_str(",\"username\":")?;
        let username = exposed_standard_text(entry, "UserName", db.meta.protect_username);
        writer.push_option(username.as_deref())?;
        writer.push_str(",\"password\":{\"protected\":true,\"length\":")?;
        writer.push_usize(entry.password().map_or(0, |value| value.len()))?;
        writer.push_str("},\"url\":")?;
        let url = exposed_standard_text(entry, "URL", db.meta.protect_url);
        writer.push_option(url.as_deref())?;
        writer.push_str(",\"notes\":")?;
        let notes = exposed_standard_text(entry, "Notes", db.meta.protect_notes);
        writer.push_option(notes.as_deref())?;
        writer.push_str(",\"tags\":")?;
        writer.push_string_list(&entry.tags)?;
        writer.push_str(",\"iconId\":")?;
        writer.push_u64(u64::from(entry.icon_id))?;
        writer.push_str(",\"customIconId\":")?;
        let icon = uuid::format_optional(entry.custom_icon_id);
        writer.push_option(icon.as_deref())?;
        writer.push_str(",\"times\":")?;
        writer.push_times(&times_from_millis(&entry.times))?;
        writer.push_str(",\"fields\":[")?;
        write_live_fields(writer, entry)?;
        writer.push_str("],\"attachments\":[")?;
        write_live_attachments(writer, db, entry)?;
        writer.push_str("],\"historyCount\":")?;
        writer.push_usize(entry.history.len())?;
        writer.push_str(",\"hasOtp\":")?;
        writer.push_bool(otp::has_otp_field(entry))?;
        writer.push_str(",\"canSaveLosslessly\":")?;
        writer.push_bool(db.can_save_losslessly())?;
        writer.push_str("}")?;
        Ok(())
    })();
    if result.is_err() {
        writer.rollback_item(mark);
    }
    result
}

fn write_live_fields(
    writer: &mut super::json::BoundedJsonWriter,
    entry: &Entry,
) -> Result<(), KeePassError> {
    let mut index = 0usize;
    for field in entry.fields() {
        if STANDARD_KEYS.contains(&field.key()) {
            continue;
        }
        if index > 0 {
            writer.push_str(",")?;
        }
        index += 1;
        let protected =
            field.protected || field.protect_in_memory || otp::is_otp_field(field.key());
        if protected {
            writer.push_str("{\"key\":")?;
            writer.push_escaped(field.key())?;
            writer.push_str(",\"protected\":true,\"length\":")?;
            writer.push_usize(field.value.len())?;
            writer.push_str("}")?;
        } else {
            let value = field.value.reveal_text().map_err(|_| {
                KeePassError::new(KeePassErrorCode::Malformed, "field is not UTF-8")
            })?;
            writer.push_str("{\"key\":")?;
            writer.push_escaped(field.key())?;
            writer.push_str(",\"value\":")?;
            writer.push_escaped(value.as_str())?;
            writer.push_str(",\"protected\":false}")?;
        }
    }
    Ok(())
}

fn write_live_attachments(
    writer: &mut super::json::BoundedJsonWriter,
    db: &KeePassDatabase,
    entry: &Entry,
) -> Result<(), KeePassError> {
    for (index, attachment) in entry.attachments.iter().enumerate() {
        if index > 0 {
            writer.push_str(",")?;
        }
        let record = db.binary_pool.get(attachment.reference);
        writer.push_str("{\"name\":")?;
        writer.push_escaped(&attachment.name)?;
        writer.push_str(",\"protected\":")?;
        writer.push_bool(record.is_some_and(|record| record.protected))?;
        writer.push_str(",\"length\":")?;
        writer.push_usize(record.map_or(0, |record| record.len()))?;
        writer.push_str("}")?;
    }
    Ok(())
}

fn write_live_group(
    writer: &mut super::json::BoundedJsonWriter,
    parent: &Group,
    group: &Group,
    ancestors: &[&str],
) -> Result<(), KeePassError> {
    let mark = writer.begin_item()?;
    let result = (|| {
        writer.push_str("{\"kind\":\"group\",\"uuid\":")?;
        let uuid = uuid::format(&group.id);
        writer.push_escaped(&uuid)?;
        writer.push_str(",\"parentUuid\":")?;
        let parent_uuid = uuid::format(&parent.id);
        writer.push_escaped(&parent_uuid)?;
        writer.push_str(",\"path\":")?;
        writer.push_joined_path(ancestors, None)?;
        writer.push_str(",\"name\":")?;
        writer.push_escaped(&group.name)?;
        writer.push_str(",\"notes\":")?;
        writer.push_escaped(&group.notes)?;
        writer.push_str(",\"tags\":")?;
        writer.push_string_list(&group.tags)?;
        writer.push_str(",\"iconId\":")?;
        writer.push_u64(u64::from(group.icon_id))?;
        writer.push_str(",\"customIconId\":")?;
        let icon = uuid::format_optional(group.custom_icon_id);
        writer.push_option(icon.as_deref())?;
        writer.push_str(",\"isExpanded\":")?;
        writer.push_bool(group.is_expanded)?;
        writer.push_str(",\"times\":")?;
        writer.push_times(&times_from_millis(&group.times))?;
        writer.push_str(",\"entryCount\":")?;
        writer.push_usize(group.entries.len())?;
        writer.push_str(",\"groupCount\":")?;
        writer.push_usize(group.groups.len())?;
        writer.push_str("}")?;
        Ok(())
    })();
    if result.is_err() {
        writer.rollback_item(mark);
    }
    result
}

fn write_search_hit_bounded(
    writer: &mut super::json::BoundedJsonWriter,
    hit: &SearchHit,
) -> Result<(), KeePassError> {
    let mark = writer.begin_item()?;
    let result = (|| {
        writer.push_str("{\"kind\":")?;
        writer.push_escaped(hit.kind)?;
        writer.push_str(",\"uuid\":")?;
        writer.push_escaped(&hit.uuid)?;
        writer.push_str(",\"path\":")?;
        writer.push_escaped(&hit.path)?;
        writer.push_str(",\"field\":")?;
        writer.push_escaped(hit.field)?;
        writer.push_str("}")?;
        Ok(())
    })();
    if result.is_err() {
        writer.rollback_item(mark);
    }
    result
}

fn write_history_snapshot(
    writer: &mut super::json::BoundedJsonWriter,
    db: &KeePassDatabase,
    parent: &Group,
    snapshot: &Entry,
    ancestors: &[&str],
    title: &str,
) -> Result<(), KeePassError> {
    // History snapshots keep the live entry's path, not the snapshot title.
    write_live_entry(writer, db, parent, snapshot, ancestors, Some(title))
}

fn search_group<'a, F>(
    db: &KeePassDatabase,
    group: &'a Group,
    ancestors: &mut Vec<&'a str>,
    is_root: bool,
    needle: &str,
    ordinal: bool,
    on_hit: &mut F,
) -> Result<(), KeePassError>
where
    F: FnMut(SearchHit) -> Result<(), KeePassError>,
{
    if !is_root {
        ancestors.push(group.name.as_str());
    }
    let result = (|| {
        if !is_root && field_matches(&group.name, needle, ordinal) {
            on_hit(SearchHit {
                kind: "group",
                uuid: uuid::format(&group.id),
                path: join_path(ancestors, None),
                field: "name",
            })?;
        }
        for entry in &group.entries {
            let protect_title = db.meta.protect_title || title_field_protected(entry);
            let display_title = if protect_title {
                PROTECTED_TITLE.to_owned()
            } else {
                snapshot_standard_text(entry, "Title").unwrap_or_default()
            };
            let entry_path = join_path(ancestors, Some(display_title.as_str()));
            if !protect_title && field_matches(&display_title, needle, ordinal) {
                on_hit(SearchHit {
                    kind: "entry",
                    uuid: uuid::format(&entry.id),
                    path: entry_path.clone(),
                    field: "title",
                })?;
            }
            if let Some(username) =
                exposed_standard_text(entry, "UserName", db.meta.protect_username)
                && field_matches(&username, needle, ordinal)
            {
                on_hit(SearchHit {
                    kind: "entry",
                    uuid: uuid::format(&entry.id),
                    path: entry_path.clone(),
                    field: "username",
                })?;
            }
            if let Some(url) = exposed_standard_text(entry, "URL", db.meta.protect_url)
                && field_matches(&url, needle, ordinal)
            {
                on_hit(SearchHit {
                    kind: "entry",
                    uuid: uuid::format(&entry.id),
                    path: entry_path.clone(),
                    field: "url",
                })?;
            }
            if let Some(notes) = exposed_standard_text(entry, "Notes", db.meta.protect_notes)
                && field_matches(&notes, needle, ordinal)
            {
                on_hit(SearchHit {
                    kind: "entry",
                    uuid: uuid::format(&entry.id),
                    path: entry_path.clone(),
                    field: "notes",
                })?;
            }
            if entry
                .tags
                .iter()
                .any(|tag| field_matches(tag, needle, ordinal))
            {
                on_hit(SearchHit {
                    kind: "entry",
                    uuid: uuid::format(&entry.id),
                    path: entry_path,
                    field: "tag",
                })?;
            }
        }
        for child in &group.groups {
            search_group(db, child, ancestors, false, needle, ordinal, on_hit)?;
        }
        Ok(())
    })();
    if !is_root {
        ancestors.pop();
    }
    result
}

#[cfg(test)]
mod version_header_tests {
    use super::loaded_version_from_header;

    fn header(major: u16, minor: u16) -> [u8; 12] {
        let mut bytes = [0u8; 12];
        bytes[0..4].copy_from_slice(&0x9aa2_d903u32.to_le_bytes());
        bytes[4..8].copy_from_slice(&0xb54b_fb67u32.to_le_bytes());
        bytes[8..10].copy_from_slice(&minor.to_le_bytes());
        bytes[10..12].copy_from_slice(&major.to_le_bytes());
        bytes
    }

    #[test]
    fn distinguishes_4_0_from_4_1_and_3_1() {
        assert_eq!(loaded_version_from_header(&header(4, 0)), Some("4.0"));
        assert_eq!(loaded_version_from_header(&header(4, 1)), Some("4.1"));
        assert_eq!(loaded_version_from_header(&header(3, 1)), Some("3.1"));
        assert_eq!(loaded_version_from_header(&[0; 12]), None);
    }
}
