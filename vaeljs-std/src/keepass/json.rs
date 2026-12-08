//! Minimal JSON encoding for binding results.
//!
//! Snapshots leave the std core as JSON strings so both engine bindings share
//! one conversion path. No secret is serialized: passwords, protected field
//! values, OTP seeds, and attachment bytes are represented only by length or
//! omitted entirely.

use super::database::{
    AttachmentInfo, DatabaseMeta, EntryInfo, FieldInfo, GroupInfo, KeePassTimesInfo, SearchHit,
};
use super::error::KeePassError;
use super::otp::OtpConfig;

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            character if character < '\u{20}' => {
                out.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => out.push(character),
        }
    }
    out.push('"');
    out
}

fn option_string(value: &Option<String>) -> String {
    match value {
        Some(value) => escape(value),
        None => "null".to_owned(),
    }
}

fn string_list(values: &[String]) -> String {
    let items: Vec<String> = values.iter().map(|value| escape(value)).collect();
    format!("[{}]", items.join(","))
}

fn times(times: &KeePassTimesInfo) -> String {
    format!(
        "{{\"created\":{},\"modified\":{},\"accessed\":{},\"expires\":{},\"usageCount\":{},\"locationChanged\":{}}}",
        times.created,
        times.modified,
        times.accessed,
        times
            .expires
            .map(|value| value.to_string())
            .unwrap_or_else(|| "null".to_owned()),
        times.usage_count,
        times.location_changed
    )
}

fn field(field: &FieldInfo) -> String {
    match field {
        FieldInfo::Plain { key, value } => format!(
            "{{\"key\":{},\"value\":{},\"protected\":false}}",
            escape(key),
            escape(value)
        ),
        FieldInfo::Protected { key, length } => format!(
            "{{\"key\":{},\"protected\":true,\"length\":{}}}",
            escape(key),
            length
        ),
    }
}

fn attachment(attachment: &AttachmentInfo) -> String {
    format!(
        "{{\"name\":{},\"protected\":{},\"length\":{}}}",
        escape(&attachment.name),
        attachment.protected,
        attachment.length
    )
}

/// Serializes a redacted entry snapshot.
#[must_use]
pub fn entry_info(entry: &EntryInfo) -> String {
    let fields: Vec<String> = entry.fields.iter().map(field).collect();
    let attachments: Vec<String> = entry.attachments.iter().map(attachment).collect();
    format!(
        "{{\"kind\":\"entry\",\"uuid\":{},\"parentUuid\":{},\"path\":{},\"title\":{},\"username\":{},\"password\":{{\"protected\":true,\"length\":{}}},\"url\":{},\"notes\":{},\"tags\":{},\"iconId\":{},\"customIconId\":{},\"times\":{},\"fields\":[{}],\"attachments\":[{}],\"historyCount\":{},\"hasOtp\":{},\"canSaveLosslessly\":{}}}",
        escape(&entry.uuid),
        escape(&entry.parent_uuid),
        escape(&entry.path),
        escape(&entry.title),
        option_string(&entry.username),
        entry.password.length,
        option_string(&entry.url),
        option_string(&entry.notes),
        string_list(&entry.tags),
        entry.icon_id,
        option_string(&entry.custom_icon_id),
        times(&entry.times),
        fields.join(","),
        attachments.join(","),
        entry.history_count,
        entry.has_otp,
        entry.can_save_losslessly
    )
}

/// Serializes a group snapshot.
#[must_use]
pub fn group_info(group: &GroupInfo) -> String {
    format!(
        "{{\"kind\":\"group\",\"uuid\":{},\"parentUuid\":{},\"path\":{},\"name\":{},\"notes\":{},\"tags\":{},\"iconId\":{},\"customIconId\":{},\"isExpanded\":{},\"times\":{},\"entryCount\":{},\"groupCount\":{}}}",
        escape(&group.uuid),
        option_string(&group.parent_uuid),
        escape(&group.path),
        escape(&group.name),
        escape(&group.notes),
        string_list(&group.tags),
        group.icon_id,
        option_string(&group.custom_icon_id),
        group.is_expanded,
        times(&group.times),
        group.entry_count,
        group.group_count
    )
}

/// Serializes metadata.
#[must_use]
pub fn database_meta(meta: &DatabaseMeta) -> String {
    let option = |value: Option<&str>| match value {
        Some(value) => escape(value),
        None => "null".to_owned(),
    };
    let integer = |value: Option<i64>| {
        value
            .map(|value| value.to_string())
            .unwrap_or_else(|| "null".to_owned())
    };
    format!(
        "{{\"name\":{},\"description\":{},\"generator\":{},\"recycleBinEnabled\":{},\"recycleBinUuid\":{},\"historyMaxItems\":{},\"historyMaxSize\":{},\"protectTitle\":{},\"protectUsername\":{},\"protectPassword\":{},\"protectUrl\":{},\"protectNotes\":{},\"canSaveLosslessly\":{},\"loadedKdf\":{},\"loadedCipher\":{},\"loadedCompression\":{}}}",
        escape(&meta.name),
        escape(&meta.description),
        escape(&meta.generator),
        meta.recycle_bin_enabled,
        option_string(&meta.recycle_bin_uuid),
        integer(meta.history_max_items),
        integer(meta.history_max_size),
        meta.protect_title,
        meta.protect_username,
        meta.protect_password,
        meta.protect_url,
        meta.protect_notes,
        meta.can_save_losslessly,
        option(meta.loaded_kdf),
        option(meta.loaded_cipher),
        option(meta.loaded_compression)
    )
}

/// Serializes a search hit.
#[must_use]
pub fn search_hit(hit: &SearchHit) -> String {
    format!(
        "{{\"kind\":{},\"uuid\":{},\"path\":{},\"field\":{}}}",
        escape(hit.kind),
        escape(&hit.uuid),
        escape(&hit.path),
        escape(hit.field)
    )
}

/// Serializes an OTP configuration (no seed).
#[must_use]
pub fn otp_config(config: &OtpConfig) -> String {
    format!(
        "{{\"kind\":{},\"account\":{},\"issuer\":{},\"algorithm\":{},\"digits\":{},\"encoder\":{},\"period\":{},\"counter\":{},\"secretLength\":{}}}",
        escape(config.kind),
        escape(&config.account),
        option_string(&config.issuer),
        escape(config.algorithm),
        config.digits,
        escape(config.encoder),
        config
            .period
            .map(|value| value.to_string())
            .unwrap_or_else(|| "null".to_owned()),
        config
            .counter
            .map(|value| value.to_string())
            .unwrap_or_else(|| "null".to_owned()),
        config.secret_length
    )
}

/// Serializes a list of entry snapshots.
#[must_use]
pub fn entry_list(entries: &[EntryInfo]) -> String {
    let items: Vec<String> = entries.iter().map(entry_info).collect();
    format!("[{}]", items.join(","))
}

/// Serializes a list of group snapshots.
#[must_use]
pub fn group_list(groups: &[GroupInfo]) -> String {
    let items: Vec<String> = groups.iter().map(group_info).collect();
    format!("[{}]", items.join(","))
}

/// Serializes a list of search hits.
#[must_use]
pub fn search_hits(hits: &[SearchHit]) -> String {
    let items: Vec<String> = hits.iter().map(search_hit).collect();
    format!("[{}]", items.join(","))
}

/// Wraps a serialized value in `{ "ok": true, "value": ... }`.
#[must_use]
pub fn ok(value: &str) -> String {
    format!("{{\"ok\":true,\"value\":{value}}}")
}

/// Wraps a unit success.
#[must_use]
pub fn ok_unit() -> String {
    "{\"ok\":true}".to_owned()
}

/// Serializes a boolean success.
#[must_use]
pub fn ok_bool(value: bool) -> String {
    format!("{{\"ok\":true,\"value\":{value}}}")
}

/// Serializes a string success.
#[must_use]
pub fn ok_string(value: &str) -> String {
    format!("{{\"ok\":true,\"value\":{}}}", escape(value))
}

/// Serializes an error with `code`, fixed `message`, optional `limit`, and
/// optional `reason`. No input value is included.
#[must_use]
pub fn error(error: &KeePassError) -> String {
    let limit = match error.limit() {
        Some(detail) => format!(
            ",\"limit\":{{\"parameter\":{},\"actual\":{},\"maximum\":{}}}",
            escape(detail.parameter.as_str()),
            detail
                .actual
                .map(|value| value.to_string())
                .unwrap_or_else(|| "\"overflow\"".to_owned()),
            detail.maximum
        ),
        None => String::new(),
    };
    let reason = match error.reason() {
        Some(reason) => format!(",\"reason\":{}", escape(reason.as_str())),
        None => String::new(),
    };
    format!(
        "{{\"ok\":false,\"code\":{},\"message\":{}{limit}{reason}}}",
        escape(error.code().as_str()),
        escape(error.message())
    )
}

/// Serializes a `TypeError` outcome. `message` names the field and never
/// includes a caller's password, key-file bytes, or OTP URI.
#[must_use]
pub fn type_error(message: &str) -> String {
    format!(
        "{{\"ok\":false,\"name\":\"TypeError\",\"message\":{}}}",
        escape(message)
    )
}
