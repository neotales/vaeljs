//! Engine-neutral KeePass document operations for `vael:keepass`.
//!
//! This module owns the document model, redacted snapshots, reveal helpers,
//! tree edits, recycle/purge policy, history trimming, binary-pool compaction,
//! merge, search, and byte `open`/`save`. It has no path strings, no engine
//! types, and no credentials retained on the handle.

use std::collections::BTreeMap;
use std::fmt;
use std::io::Cursor;
use std::time::{SystemTime, UNIX_EPOCH};

use neotales_keepass::{
    Attachment, BinaryPool, Comparison, DeletedObject, Entry, Field, Group, KdbxCompression,
    KdbxCredentials, KdbxFile, KdbxKdf, KdbxOuterCipher, KdbxTimestamp, KdbxUuid, KdbxWriteOptions,
    KeePassDatabase, KeePassMeta, KeePassTimes, MergeStrategy, PathOptions, ProtectedValue,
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
    /// The crate's weaker `KdbxWriteOptions::default()` (AES-KDF, no compression).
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
    KdbxTimestamp::from_unix_seconds(now_seconds())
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
    KdbxTimestamp::from_unix_seconds(millis / 1000)
}

fn times_from_millis(times: &KeePassTimes) -> KeePassTimesInfo {
    KeePassTimesInfo {
        created: times.created.unix_seconds().saturating_mul(1000),
        modified: times.modified.unix_seconds().saturating_mul(1000),
        accessed: times.accessed.unix_seconds().saturating_mul(1000),
        expires: times
            .expires_enabled
            .then(|| times.expires.unix_seconds().saturating_mul(1000)),
        usage_count: times.usage_count,
        location_changed: times.location_changed.unix_seconds().saturating_mul(1000),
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

fn protected_field(value: String, protected: bool) -> Result<Field, KeePassError> {
    let value = if protected {
        protected_password(value)?
    } else {
        ProtectedValue::from_text(value)
    };
    Ok(Field {
        key: String::new(),
        value,
        protected,
        protect_in_memory: false,
    })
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
    Ok(Entry {
        id: uuid::random()?,
        title,
        username: String::new(),
        password: ProtectedValue::from_text(String::new()),
        url: String::new(),
        override_url: String::new(),
        notes: String::new(),
        icon_id: 0,
        custom_icon_id: KdbxUuid::ZERO,
        foreground_color: Default::default(),
        background_color: Default::default(),
        quality_check: None,
        previous_parent_group_id: KdbxUuid::ZERO,
        tags: Vec::new(),
        times: KeePassTimes {
            created: now_timestamp(),
            modified: now_timestamp(),
            accessed: now_timestamp(),
            location_changed: now_timestamp(),
            ..KeePassTimes::default()
        },
        fields: Vec::new(),
        attachments: Vec::new(),
        auto_type: Default::default(),
        custom_data: Default::default(),
        history: Vec::new(),
    })
}

/// Creates a new document with a random root id and `generator: "vaeljs"`.
fn new_database() -> Result<KeePassDatabase, KeePassError> {
    let root = new_group("Root")?;
    let mut db = KeePassDatabase {
        meta: KeePassMeta::default(),
        root,
        deleted_objects: Vec::new(),
        binary_pool: BinaryPool::default(),
        public_custom_data: Default::default(),
        typed_public_custom_data: Default::default(),
        can_save_losslessly: true,
        write_options: None,
    };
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
/// `entry.title` is a plain copy. A vault that protected the `Title` field
/// still has the plaintext on that copy, so snapshots must check the field.
fn title_field_protected(entry: &Entry) -> bool {
    entry
        .fields
        .iter()
        .any(|field| field.key == "Title" && (field.protected || field.protect_in_memory))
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
        entry.title.clone()
    }
}

fn entry_snapshot(
    db: &KeePassDatabase,
    parent: &Group,
    entry: &Entry,
) -> Result<EntryInfo, KeePassError> {
    let fields = entry
        .fields
        .iter()
        .filter(|field| !STANDARD_KEYS.contains(&field.key.as_str()))
        .map(|field| {
            // OTP seeds are secrets regardless of the XML `Protected` flag:
            // KeePass 2.x `TimeOtp-*` / `HmacOtp-*` / `TOTP*` fallback fields
            // are often stored unprotected, and the crate reads them.
            if field.protected || field.protect_in_memory || otp::is_otp_field(&field.key) {
                Ok(FieldInfo::Protected {
                    key: field.key.clone(),
                    length: field.value.len(),
                })
            } else {
                let value = field.value.reveal_text().map_err(|_| {
                    KeePassError::new(KeePassErrorCode::Malformed, "field is not UTF-8")
                })?;
                Ok(FieldInfo::Plain {
                    key: field.key.clone(),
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
                .map_or(0, |record| record.data.len()),
        })
        .collect();
    let title = entry_display_title(db, entry);
    Ok(EntryInfo {
        kind: "entry",
        uuid: uuid::format(&entry.id),
        parent_uuid: uuid::format(&parent.id),
        path: entry_path_with_title(db, entry, &title).unwrap_or_default(),
        title,
        username: (!db.meta.protect_username).then(|| entry.username.clone()),
        password: ProtectedField {
            length: entry.password.len(),
        },
        url: (!db.meta.protect_url).then(|| entry.url.clone()),
        notes: (!db.meta.protect_notes).then(|| entry.notes.clone()),
        tags: entry.tags.clone(),
        icon_id: entry.icon_id,
        custom_icon_id: uuid::format_optional(entry.custom_icon_id),
        times: times_from_millis(&entry.times),
        fields,
        attachments,
        history_count: entry.history.len(),
        has_otp: otp::has_otp_field(entry),
        can_save_losslessly: db.can_save_losslessly,
    })
}

fn group_snapshot(db: &KeePassDatabase, group: &Group) -> GroupInfo {
    let parent_uuid = find_parent_group_id(&db.root, group.id).map(|id| uuid::format(&id));
    GroupInfo {
        kind: "group",
        uuid: uuid::format(&group.id),
        parent_uuid,
        path: group_path(db, group.id).unwrap_or_default(),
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
        SavePreset::Compatible => neotales_keepass::KdbxWriteOptions::default(),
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

/// A completed save: the KDBX bytes and the writer settings that changed.
///
/// The settings are `Some` only when the caller selected a preset or an
/// override, so an async save can store them on the live handle without
/// replacing the live document with the worker's snapshot.
pub struct SaveResult {
    bytes: Vec<u8>,
    write_options: Option<KdbxWriteOptions>,
}

impl SaveResult {
    /// Splits the result into bytes and the writer settings to store.
    #[must_use]
    pub fn into_parts(self) -> (Vec<u8>, Option<KdbxWriteOptions>) {
        (self.bytes, self.write_options)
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
        Ok(Self { db, limits })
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
        Ok(Self { db, limits })
    }

    /// Saves the document as KDBX 4.1 bytes.
    ///
    /// Compacts the live binary pool before writing, so an attachment removed
    /// since the last save cannot reappear (including via a KDBX 3
    /// `legacy_binaries` fallback).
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
        self.save_with_result(credentials, options)
            .map(|result| result.bytes)
    }

    /// Saves the document and reports whether the writer settings changed.
    ///
    /// Used by the async bindings so they can store the effective writer
    /// settings on the live handle after a successful worker return without
    /// overwriting concurrent edits with the stale snapshot.
    ///
    /// # Errors
    ///
    /// See [`Vault::save`].
    pub fn save_with_result(
        &mut self,
        credentials: &mut KdbxCredentials,
        options: &SaveOptions,
    ) -> Result<SaveResult, KeePassError> {
        if !self.db.can_save_losslessly {
            return Err(KeePassError::new(
                KeePassErrorCode::Lossy,
                "document cannot be saved losslessly",
            ));
        }
        compact_pool(&mut self.db)?;
        let write = write_options_from_existing(self.db.write_options, options);
        let mut output = Vec::new();
        KdbxFile::save(&self.db, &mut output, credentials, write, &self.limits.read)
            .map_err(KeePassError::from_kdbx)?;
        let store_write_options =
            if options.preset != SavePreset::Preserve || !options.overrides.is_empty() {
                self.db.write_options = Some(write);
                Some(write)
            } else {
                None
            };
        Ok(SaveResult {
            bytes: output,
            write_options: store_write_options,
        })
    }

    /// Compacts the live binary pool before an off-thread snapshot is cloned.
    ///
    /// This runs under the handle lock so a deleted attachment is removed from
    /// both the live `binary_pool` and `legacy_binaries` before the snapshot is
    /// taken.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` when an attachment references a missing
    /// pool record.
    pub fn prepare_snapshot(&mut self) -> Result<(), KeePassError> {
        compact_pool(&mut self.db)
    }

    /// Stores writer settings produced by a successful save on this handle.
    ///
    /// The live document itself is not replaced, so concurrent mutations made
    /// while the save ran are preserved.
    pub fn store_write_options(&mut self, write: KdbxWriteOptions) {
        self.db.write_options = Some(write);
    }

    /// Wipes secrets held by this document.
    pub fn zeroize(&mut self) {
        self.db.zeroize();
    }

    /// Returns metadata without secrets.
    #[must_use]
    pub fn meta(&self) -> DatabaseMeta {
        let (kdf, cipher, compression) = match self.db.write_options {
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
            can_save_losslessly: self.db.can_save_losslessly,
            loaded_kdf: kdf,
            loaded_cipher: cipher,
            loaded_compression: compression,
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
        let start = match options.group {
            Some(id) => find_group(&self.db.root, id).ok_or_else(KeePassError::not_found)?,
            None => &self.db.root,
        };
        let mut out = Vec::new();
        fn visit(
            db: &KeePassDatabase,
            group: &Group,
            recursive: bool,
            out: &mut Vec<EntryInfo>,
        ) -> Result<(), KeePassError> {
            for entry in &group.entries {
                out.push(entry_snapshot(db, group, entry)?);
            }
            if recursive {
                for child in &group.groups {
                    visit(db, child, true, out)?;
                }
            }
            Ok(())
        }
        visit(&self.db, start, options.recursive, &mut out)?;
        Ok(out)
    }

    /// Lists descendant groups, excluding the starting group.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_NOT_FOUND` when the starting group is absent.
    pub fn list_groups(&self, options: ListOptions) -> Result<Vec<GroupInfo>, KeePassError> {
        let start = match options.group {
            Some(id) => find_group(&self.db.root, id).ok_or_else(KeePassError::not_found)?,
            None => &self.db.root,
        };
        let mut out = Vec::new();
        fn visit<'a>(group: &'a Group, recursive: bool, out: &mut Vec<&'a Group>) {
            for child in &group.groups {
                out.push(child);
                if recursive {
                    visit(child, true, out);
                }
            }
        }
        let mut groups = Vec::new();
        visit(start, options.recursive, &mut groups);
        for group in groups {
            out.push(group_snapshot(&self.db, group));
        }
        Ok(out)
    }

    /// Searches non-secret fields by ASCII case-insensitive substring.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_INVALID` when the query is empty or too long.
    pub fn search(&self, query: &str) -> Result<Vec<SearchHit>, KeePassError> {
        if query.is_empty() || query.chars().count() > MAX_QUERY_CHARS {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "search query must be 1 to 256 characters",
            ));
        }
        let needle = query.to_ascii_lowercase();
        let mut hits = Vec::new();
        search_group(&self.db, &self.db.root, "", true, &needle, &mut hits);
        Ok(hits)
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
        let parent_id = uuid::parse(parent_uuid)?;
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
        let group_id = uuid::parse(group_uuid)?;
        let mut entry = new_entry(input.title.clone())?;
        if let Some(username) = &input.username {
            entry.username = username.clone();
        }
        if let Some(password) = &input.password {
            entry.password = protected_password(password.clone())?;
        }
        if let Some(url) = &input.url {
            entry.url = url.clone();
        }
        if let Some(notes) = &input.notes {
            entry.notes = notes.clone();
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
            let mut built = protected_field(field.value.clone(), field.protected)?;
            built.key = field.key.clone();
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
            changed |= entry.title != *title;
        }
        if let Some(username) = &patch.username {
            changed |= entry.username != *username;
        }
        if let Some(password) = &patch.password {
            let equal = entry
                .password
                .try_eq(&ProtectedValue::from_text(password.clone()))
                .unwrap_or(false);
            changed |= !equal;
        }
        if let Some(url) = &patch.url {
            changed |= entry.url != *url;
        }
        if let Some(notes) = &patch.notes {
            changed |= entry.notes != *notes;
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
        let new_value = protected_field(value.to_owned(), protected)?;
        let changed = match entry.field(key) {
            Some(existing) => {
                !existing.value.try_eq(&new_value.value).unwrap_or(false)
                    || existing.protected != protected
            }
            None => true,
        };
        if changed {
            push_history(entry, &meta)?;
            let mut field = new_value;
            field.key = key.to_owned();
            entry.set_field(field);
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
        entry.fields.retain(|field| field.key != key);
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
        let current: u64 = self
            .db
            .binary_pool
            .records()
            .iter()
            .map(|record| u64::try_from(record.data.len()).unwrap_or(u64::MAX))
            .sum();
        let next = current.saturating_add(u64::try_from(data.len()).unwrap_or(u64::MAX));
        if next > self.limits.read.max_binary_bytes {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "attachment bytes exceed the configured limit",
            ));
        }
        if self.db.binary_pool.len() >= self.limits.read.max_binary_records {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "attachment record count exceeds the configured limit",
            ));
        }
        if self.db.find_entry(id).is_none() {
            return Err(KeePassError::not_found());
        }
        let reference = self.db.binary_pool.add(data, protected);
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
        reveal_text(&entry.password)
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
            "Title" => Ok(entry.title.clone()),
            "UserName" => Ok(entry.username.clone()),
            "Password" => reveal_text(&entry.password),
            "URL" => Ok(entry.url.clone()),
            "Notes" => Ok(entry.notes.clone()),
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
        Ok(record.data.clone())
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
        let parsed = OtpUri::parse(uri).map_err(KeePassError::from_kdbx)?;
        let id = uuid::parse(uuid)?;
        let meta = self.db.meta.clone();
        let entry = find_entry_mut(&mut self.db.root, id).ok_or_else(KeePassError::not_found)?;
        push_history(entry, &meta)?;
        otp::write_otp(entry, &parsed);
        entry.times.modified = now_timestamp();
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
        push_history(entry, &meta)?;
        otp::write_otp(entry, &uri);
        entry.times.modified = now_timestamp();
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
        if !otp::has_otp_field(entry) && !entry.fields.iter().any(|f| otp::is_otp_field(&f.key)) {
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
    /// Metadata and deleted objects are not merged. The merge is rejected
    /// before any mutation when the combined entry/group count or binary-pool
    /// bytes would exceed this handle's selected budget.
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
        let nodes = count_nodes(&self.db).saturating_add(count_nodes(&source.db));
        if nodes > self.limits.max_entries {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "merged entry count exceeds the configured limit",
            ));
        }
        let bytes = pool_bytes(&self.db).saturating_add(pool_bytes(&source.db));
        if bytes > self.limits.read.max_binary_bytes {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "merged attachment bytes exceed the configured limit",
            ));
        }
        self.db
            .merge_from(&source.db, strategy.to_crate())
            .map_err(KeePassError::from_kdbx)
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
    if let Some(title) = &patch.title {
        entry.title = title.clone();
    }
    if let Some(username) = &patch.username {
        entry.username = username.clone();
    }
    if let Some(password) = &patch.password {
        entry.password = protected_password(password.clone())?;
        if let Some(field) = entry
            .fields
            .iter_mut()
            .find(|field| field.key == "Password")
        {
            field.value = protected_password(password.clone())?;
            field.protected = true;
        }
    }
    if let Some(url) = &patch.url {
        entry.url = url.clone();
    }
    if let Some(notes) = &patch.notes {
        entry.notes = notes.clone();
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

fn trim_history(history: &mut Vec<Entry>, meta: &KeePassMeta) {
    if let Some(limit) = meta.history_max_items
        && limit >= 0
    {
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        while history.len() > limit {
            history.remove(0);
        }
    }
    if let Some(limit) = meta.history_max_size
        && limit >= 0
    {
        let limit = u64::try_from(limit).unwrap_or(u64::MAX);
        let mut total: u64 = history.iter().map(entry_approx_size).sum();
        while total > limit && !history.is_empty() {
            let removed = history.remove(0);
            total = total.saturating_sub(entry_approx_size(&removed));
        }
    }
}

/// Approximate serialized size of a history snapshot, excluding attachment
/// bytes (those are bounded separately in the binary pool).
fn entry_approx_size(entry: &Entry) -> u64 {
    let mut total = entry.title.len()
        + entry.username.len()
        + entry.password.len()
        + entry.url.len()
        + entry.override_url.len()
        + entry.notes.len();
    for tag in &entry.tags {
        total = total.saturating_add(tag.len());
    }
    for field in &entry.fields {
        total = total
            .saturating_add(field.key.len())
            .saturating_add(field.value.len());
    }
    for attachment in &entry.attachments {
        total = total.saturating_add(attachment.name.len());
    }
    u64::try_from(total).unwrap_or(u64::MAX)
}

/// Counts groups plus entries including history snapshots.
fn count_nodes(db: &KeePassDatabase) -> u64 {
    let mut groups = 0u64;
    let mut entries = 0u64;
    db.walk(
        |_| groups = groups.saturating_add(1),
        |entry| {
            let history = u64::try_from(entry.history.len()).unwrap_or(u64::MAX);
            entries = entries.saturating_add(1).saturating_add(history);
        },
    );
    groups.saturating_add(entries)
}

fn pool_bytes(db: &KeePassDatabase) -> u64 {
    db.binary_pool
        .records()
        .iter()
        .map(|record| u64::try_from(record.data.len()).unwrap_or(u64::MAX))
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
/// KDBX 3 loads clone every pool record into `meta.legacy_binaries`, and
/// `KdbxFile::save` falls back to writing `legacy_binaries` unprotected when
/// `binary_pool` is empty. Compacting only `binary_pool` would therefore
/// resurrect a deleted attachment, so a vault that carried legacy binaries has
/// its legacy vector rebuilt from the new pool as well (and zeroized first).
fn compact_pool(db: &mut KeePassDatabase) -> Result<(), KeePassError> {
    let had_legacy = !db.meta.legacy_binaries.is_empty();
    let mut old_legacy = std::mem::take(&mut db.meta.legacy_binaries);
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
                    let index = new_pool.add(record.data.clone(), record.protected);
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
        // Restore the original pools rather than leaving the document empty.
        db.binary_pool = old;
        db.meta.legacy_binaries = old_legacy;
        return Err(error);
    }
    if had_legacy {
        // Keep the two vectors exactly in sync. If nothing is referenced the
        // legacy vector becomes empty, so save cannot emit the stale records.
        new_pool.records().iter().for_each(|record| {
            db.meta.legacy_binaries.push(record.data.clone());
        });
    }
    db.binary_pool = new_pool;
    drop(old);
    for binary in &mut old_legacy {
        binary.zeroize();
    }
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

fn search_group(
    db: &KeePassDatabase,
    group: &Group,
    path_prefix: &str,
    is_root: bool,
    needle: &str,
    hits: &mut Vec<SearchHit>,
) {
    let group_path = if is_root {
        String::new()
    } else if path_prefix.is_empty() {
        group.name.clone()
    } else {
        format!("{path_prefix}/{}", group.name)
    };
    if !is_root && group.name.to_ascii_lowercase().contains(needle) {
        hits.push(SearchHit {
            kind: "group",
            uuid: uuid::format(&group.id),
            path: group_path.clone(),
            field: "name",
        });
    }
    for entry in &group.entries {
        let protect_title = db.meta.protect_title || title_field_protected(entry);
        let display_title = if protect_title {
            PROTECTED_TITLE
        } else {
            entry.title.as_str()
        };
        let entry_path = if group_path.is_empty() {
            display_title.to_owned()
        } else {
            format!("{group_path}/{display_title}")
        };
        if !protect_title && entry.title.to_ascii_lowercase().contains(needle) {
            hits.push(SearchHit {
                kind: "entry",
                uuid: uuid::format(&entry.id),
                path: entry_path.clone(),
                field: "title",
            });
        }
        if !db.meta.protect_username && entry.username.to_ascii_lowercase().contains(needle) {
            hits.push(SearchHit {
                kind: "entry",
                uuid: uuid::format(&entry.id),
                path: entry_path.clone(),
                field: "username",
            });
        }
        if !db.meta.protect_url && entry.url.to_ascii_lowercase().contains(needle) {
            hits.push(SearchHit {
                kind: "entry",
                uuid: uuid::format(&entry.id),
                path: entry_path.clone(),
                field: "url",
            });
        }
        if !db.meta.protect_notes && entry.notes.to_ascii_lowercase().contains(needle) {
            hits.push(SearchHit {
                kind: "entry",
                uuid: uuid::format(&entry.id),
                path: entry_path.clone(),
                field: "notes",
            });
        }
        if entry
            .tags
            .iter()
            .any(|tag| tag.to_ascii_lowercase().contains(needle))
        {
            hits.push(SearchHit {
                kind: "entry",
                uuid: uuid::format(&entry.id),
                path: entry_path,
                field: "tag",
            });
        }
    }
    for child in &group.groups {
        search_group(db, child, &group_path, false, needle, hits);
    }
}
