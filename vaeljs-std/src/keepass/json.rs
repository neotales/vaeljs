//! Minimal JSON encoding for binding results.
//!
//! Snapshots leave the std core as JSON strings so both engine bindings share
//! one conversion path. No secret is serialized: passwords, protected field
//! values, OTP seeds, and attachment bytes are represented only by length or
//! omitted entirely.

use zeroize::Zeroize;

use super::database::{
    AttachmentInfo, DatabaseMeta, EntryInfo, FieldInfo, GroupInfo, KeePassTimesInfo, SearchHit,
};
use super::error::KeePassError;
use super::otp::OtpConfig;

/// Hard cap on one KeePass JSON payload, including the success envelope.
pub const MAX_JSON_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// Opening bytes of `{ "ok": true, "value": [ ... ] }`.
pub const OK_ARRAY_PREFIX: &str = "{\"ok\":true,\"value\":[";

/// Closing `]}` bytes reserved for every successful list payload.
pub const OK_ARRAY_SUFFIX_LEN: usize = 2;

fn escaped_len(text: &str) -> usize {
    let mut len = 2usize;
    for character in text.chars() {
        len = len.saturating_add(match character {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{08}' | '\u{0c}' => 2,
            character if character < '\u{20}' => 6,
            character => character.len_utf8(),
        });
    }
    len
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(escaped_len(text));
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

fn push_escape_body(out: &mut String, text: &str) {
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
}

fn push_escape(out: &mut String, text: &str) {
    out.push('"');
    push_escape_body(out, text);
    out.push('"');
}

fn json_limit() -> KeePassError {
    KeePassError::new(
        super::error::KeePassErrorCode::Limit,
        "JSON output exceeds the configured limit",
    )
}

/// Incremental JSON sink capped at [`MAX_JSON_OUTPUT_BYTES`], including the
/// `{ "ok": true, "value": ... }` envelope.
///
/// Callers check the remaining budget before formatting each item or field.
/// The buffer is reserved exactly, so a rejected field is never appended and
/// the logical payload cannot grow past the cap.
pub struct BoundedJsonWriter {
    buf: String,
    limit: usize,
    items: usize,
    array_open: bool,
}

impl BoundedJsonWriter {
    /// Starts `{"ok":true,"value":[` under the 64 MiB cap.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_LIMIT` when the envelope itself does not fit.
    pub fn begin_ok_array() -> Result<Self, KeePassError> {
        Self::begin_ok_array_limited(MAX_JSON_OUTPUT_BYTES)
    }

    /// Starts an ok-array payload with an explicit cap, including envelope bytes.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_LIMIT` when `limit` cannot hold the envelope.
    pub fn begin_ok_array_limited(limit: usize) -> Result<Self, KeePassError> {
        let opening = OK_ARRAY_PREFIX.len().saturating_add(OK_ARRAY_SUFFIX_LEN);
        if opening > limit {
            return Err(json_limit());
        }
        let mut buf = String::new();
        buf.reserve_exact(opening);
        buf.push_str(OK_ARRAY_PREFIX);
        Ok(Self {
            buf,
            limit,
            items: 0,
            array_open: true,
        })
    }

    fn closing_reserve(&self) -> usize {
        if self.array_open {
            OK_ARRAY_SUFFIX_LEN
        } else {
            1
        }
    }

    fn ensure(&self, extra: usize) -> Result<(), KeePassError> {
        if self
            .buf
            .len()
            .saturating_add(extra)
            .saturating_add(self.closing_reserve())
            > self.limit
        {
            return Err(json_limit());
        }
        Ok(())
    }

    fn reserve_fit(&mut self, extra: usize) {
        let need = self.buf.len().saturating_add(extra);
        if self.buf.capacity() < need {
            self.buf.reserve_exact(need - self.buf.len());
        }
    }

    /// Appends one already-encoded JSON value, counting a separating comma and
    /// the reserved envelope before the bytes are copied.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_LIMIT` when the item would exceed the cap.
    pub fn push_raw_item(&mut self, json_item: &str) -> Result<(), KeePassError> {
        let comma = usize::from(self.items > 0);
        let extra = comma.saturating_add(json_item.len());
        self.ensure(extra)?;
        self.reserve_fit(extra);
        if comma == 1 {
            self.buf.push(',');
        }
        self.buf.push_str(json_item);
        self.items += 1;
        Ok(())
    }

    pub(super) fn begin_item(&mut self) -> Result<usize, KeePassError> {
        let comma = usize::from(self.items > 0);
        self.ensure(comma)?;
        self.reserve_fit(comma);
        let mark = self.buf.len();
        if comma == 1 {
            self.buf.push(',');
        }
        self.items += 1;
        Ok(mark)
    }

    pub(super) fn rollback_item(&mut self, mark: usize) {
        self.buf.truncate(mark);
        self.items = self.items.saturating_sub(1);
    }

    pub(super) fn push_str(&mut self, text: &str) -> Result<(), KeePassError> {
        self.ensure(text.len())?;
        self.reserve_fit(text.len());
        self.buf.push_str(text);
        Ok(())
    }

    pub(super) fn push_escaped(&mut self, text: &str) -> Result<(), KeePassError> {
        let needed = escaped_len(text);
        self.ensure(needed)?;
        self.reserve_fit(needed);
        push_escape(&mut self.buf, text);
        Ok(())
    }

    pub(super) fn push_option(&mut self, value: Option<&str>) -> Result<(), KeePassError> {
        match value {
            Some(value) => self.push_escaped(value),
            None => self.push_str("null"),
        }
    }

    pub(super) fn push_bool(&mut self, value: bool) -> Result<(), KeePassError> {
        self.push_str(if value { "true" } else { "false" })
    }

    pub(super) fn push_u64(&mut self, value: u64) -> Result<(), KeePassError> {
        let text = value.to_string();
        self.push_str(&text)
    }

    pub(super) fn push_i64(&mut self, value: i64) -> Result<(), KeePassError> {
        let text = value.to_string();
        self.push_str(&text)
    }

    pub(super) fn push_usize(&mut self, value: usize) -> Result<(), KeePassError> {
        self.push_u64(u64::try_from(value).unwrap_or(u64::MAX))
    }

    /// Writes a `/`-joined path from borrowed segments, checking the escaped
    /// length before any character is appended.
    pub(super) fn push_joined_path(
        &mut self,
        ancestors: &[&str],
        leaf: Option<&str>,
    ) -> Result<(), KeePassError> {
        let mut len = 2usize;
        let mut count = 0usize;
        for part in ancestors {
            if count > 0 {
                len = len.saturating_add(1);
            }
            len = len.saturating_add(escaped_len(part).saturating_sub(2));
            count += 1;
        }
        if let Some(leaf) = leaf {
            if count > 0 {
                len = len.saturating_add(1);
            }
            len = len.saturating_add(escaped_len(leaf).saturating_sub(2));
        }
        self.ensure(len)?;
        self.reserve_fit(len);
        self.buf.push('"');
        let mut wrote = false;
        for part in ancestors {
            if wrote {
                self.buf.push('/');
            }
            push_escape_body(&mut self.buf, part);
            wrote = true;
        }
        if let Some(leaf) = leaf {
            if wrote {
                self.buf.push('/');
            }
            push_escape_body(&mut self.buf, leaf);
        }
        self.buf.push('"');
        Ok(())
    }

    pub(super) fn push_string_list(&mut self, values: &[String]) -> Result<(), KeePassError> {
        self.push_str("[")?;
        for (index, value) in values.iter().enumerate() {
            if index > 0 {
                self.push_str(",")?;
            }
            self.push_escaped(value)?;
        }
        self.push_str("]")
    }

    pub(super) fn push_times(&mut self, times: &KeePassTimesInfo) -> Result<(), KeePassError> {
        self.push_str("{\"created\":")?;
        self.push_i64(times.created)?;
        self.push_str(",\"modified\":")?;
        self.push_i64(times.modified)?;
        self.push_str(",\"accessed\":")?;
        self.push_i64(times.accessed)?;
        self.push_str(",\"expires\":")?;
        match times.expires {
            Some(value) => self.push_i64(value)?,
            None => self.push_str("null")?,
        }
        self.push_str(",\"usageCount\":")?;
        self.push_u64(times.usage_count)?;
        self.push_str(",\"locationChanged\":")?;
        self.push_i64(times.location_changed)?;
        self.push_str("}")
    }

    /// Closes the array and the success envelope.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_LIMIT` when the closing bytes do not fit.
    pub fn finish(mut self) -> Result<String, KeePassError> {
        if self.array_open {
            self.ensure(0)?;
            self.buf.push(']');
            self.array_open = false;
        }
        self.buf.push('}');
        if self.buf.len() > self.limit {
            return Err(json_limit());
        }
        Ok(self.buf)
    }
}

fn push_option_string(out: &mut String, value: &Option<String>) {
    match value {
        Some(value) => push_escape(out, value),
        None => out.push_str("null"),
    }
}

fn push_string_list(out: &mut String, values: &[String]) {
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        push_escape(out, value);
    }
    out.push(']');
}

fn push_times(out: &mut String, times: &KeePassTimesInfo) {
    out.push_str("{\"created\":");
    out.push_str(&times.created.to_string());
    out.push_str(",\"modified\":");
    out.push_str(&times.modified.to_string());
    out.push_str(",\"accessed\":");
    out.push_str(&times.accessed.to_string());
    out.push_str(",\"expires\":");
    match times.expires {
        Some(value) => out.push_str(&value.to_string()),
        None => out.push_str("null"),
    }
    out.push_str(",\"usageCount\":");
    out.push_str(&times.usage_count.to_string());
    out.push_str(",\"locationChanged\":");
    out.push_str(&times.location_changed.to_string());
    out.push('}');
}

fn push_field(out: &mut String, field: &FieldInfo) {
    match field {
        FieldInfo::Plain { key, value } => {
            out.push_str("{\"key\":");
            push_escape(out, key);
            out.push_str(",\"value\":");
            push_escape(out, value);
            out.push_str(",\"protected\":false}");
        }
        FieldInfo::Protected { key, length } => {
            out.push_str("{\"key\":");
            push_escape(out, key);
            out.push_str(",\"protected\":true,\"length\":");
            out.push_str(&length.to_string());
            out.push('}');
        }
    }
}

fn push_attachment(out: &mut String, attachment: &AttachmentInfo) {
    out.push_str("{\"name\":");
    push_escape(out, &attachment.name);
    out.push_str(",\"protected\":");
    out.push_str(if attachment.protected {
        "true"
    } else {
        "false"
    });
    out.push_str(",\"length\":");
    out.push_str(&attachment.length.to_string());
    out.push('}');
}

fn push_separated<T>(out: &mut String, items: &[T], mut write: impl FnMut(&mut String, &T)) {
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write(out, item);
    }
}

fn write_entry_info(out: &mut String, entry: &EntryInfo) {
    out.push_str("{\"kind\":\"entry\",\"uuid\":");
    push_escape(out, &entry.uuid);
    out.push_str(",\"parentUuid\":");
    push_escape(out, &entry.parent_uuid);
    out.push_str(",\"path\":");
    push_escape(out, &entry.path);
    out.push_str(",\"title\":");
    push_escape(out, &entry.title);
    out.push_str(",\"username\":");
    push_option_string(out, &entry.username);
    out.push_str(",\"password\":{\"protected\":true,\"length\":");
    out.push_str(&entry.password.length.to_string());
    out.push_str("},\"url\":");
    push_option_string(out, &entry.url);
    out.push_str(",\"notes\":");
    push_option_string(out, &entry.notes);
    out.push_str(",\"tags\":");
    push_string_list(out, &entry.tags);
    out.push_str(",\"iconId\":");
    out.push_str(&entry.icon_id.to_string());
    out.push_str(",\"customIconId\":");
    push_option_string(out, &entry.custom_icon_id);
    out.push_str(",\"times\":");
    push_times(out, &entry.times);
    out.push_str(",\"fields\":[");
    push_separated(out, &entry.fields, push_field);
    out.push_str("],\"attachments\":[");
    push_separated(out, &entry.attachments, push_attachment);
    out.push_str("],\"historyCount\":");
    out.push_str(&entry.history_count.to_string());
    out.push_str(",\"hasOtp\":");
    out.push_str(if entry.has_otp { "true" } else { "false" });
    out.push_str(",\"canSaveLosslessly\":");
    out.push_str(if entry.can_save_losslessly {
        "true"
    } else {
        "false"
    });
    out.push('}');
}

fn write_group_info(out: &mut String, group: &GroupInfo) {
    out.push_str("{\"kind\":\"group\",\"uuid\":");
    push_escape(out, &group.uuid);
    out.push_str(",\"parentUuid\":");
    push_option_string(out, &group.parent_uuid);
    out.push_str(",\"path\":");
    push_escape(out, &group.path);
    out.push_str(",\"name\":");
    push_escape(out, &group.name);
    out.push_str(",\"notes\":");
    push_escape(out, &group.notes);
    out.push_str(",\"tags\":");
    push_string_list(out, &group.tags);
    out.push_str(",\"iconId\":");
    out.push_str(&group.icon_id.to_string());
    out.push_str(",\"customIconId\":");
    push_option_string(out, &group.custom_icon_id);
    out.push_str(",\"isExpanded\":");
    out.push_str(if group.is_expanded { "true" } else { "false" });
    out.push_str(",\"times\":");
    push_times(out, &group.times);
    out.push_str(",\"entryCount\":");
    out.push_str(&group.entry_count.to_string());
    out.push_str(",\"groupCount\":");
    out.push_str(&group.group_count.to_string());
    out.push('}');
}

fn write_search_hit(out: &mut String, hit: &SearchHit) {
    out.push_str("{\"kind\":");
    push_escape(out, hit.kind);
    out.push_str(",\"uuid\":");
    push_escape(out, &hit.uuid);
    out.push_str(",\"path\":");
    push_escape(out, &hit.path);
    out.push_str(",\"field\":");
    push_escape(out, hit.field);
    out.push('}');
}

fn envelope(write: impl FnOnce(&mut String)) -> String {
    let mut out = String::with_capacity(64);
    out.push_str("{\"ok\":true,\"value\":");
    write(&mut out);
    out.push('}');
    out
}

/// Serializes a redacted entry snapshot into one buffer.
#[must_use]
pub fn entry_info(entry: &EntryInfo) -> String {
    let mut out = String::with_capacity(256);
    write_entry_info(&mut out, entry);
    out
}

/// Serializes an entry snapshot inside the success envelope, without an
/// intermediate string or a second copy of the object.
#[must_use]
pub fn ok_entry_info(entry: &EntryInfo) -> String {
    envelope(|out| write_entry_info(out, entry))
}

/// Serializes a group snapshot into one buffer.
#[must_use]
pub fn group_info(group: &GroupInfo) -> String {
    let mut out = String::with_capacity(192);
    write_group_info(&mut out, group);
    out
}

/// Serializes a group snapshot inside the success envelope.
#[must_use]
pub fn ok_group_info(group: &GroupInfo) -> String {
    envelope(|out| write_group_info(out, group))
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
        "{{\"name\":{},\"description\":{},\"generator\":{},\"recycleBinEnabled\":{},\"recycleBinUuid\":{},\"historyMaxItems\":{},\"historyMaxSize\":{},\"protectTitle\":{},\"protectUsername\":{},\"protectPassword\":{},\"protectUrl\":{},\"protectNotes\":{},\"canSaveLosslessly\":{},\"loadedKdf\":{},\"loadedCipher\":{},\"loadedCompression\":{},\"loadedVersion\":{}}}",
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
        option(meta.loaded_compression),
        option(meta.loaded_version)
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

fn write_entry_list(out: &mut String, entries: &[EntryInfo]) -> Result<(), KeePassError> {
    out.push('[');
    push_budget(out, entries, write_entry_info)?;
    out.push(']');
    Ok(())
}

fn push_budget<T>(
    out: &mut String,
    items: &[T],
    mut write: impl FnMut(&mut String, &T),
) -> Result<(), KeePassError> {
    for (index, item) in items.iter().enumerate() {
        let mut rendered = String::new();
        write(&mut rendered, item);
        let extra = rendered.len() + usize::from(index > 0);
        if out.len().saturating_add(extra).saturating_add(1) > MAX_JSON_OUTPUT_BYTES {
            return Err(KeePassError::new(
                super::error::KeePassErrorCode::Limit,
                "JSON output exceeds the configured limit",
            ));
        }
        if index > 0 {
            out.push(',');
        }
        out.push_str(&rendered);
    }
    Ok(())
}

fn write_group_list(out: &mut String, groups: &[GroupInfo]) -> Result<(), KeePassError> {
    out.push('[');
    push_budget(out, groups, write_group_info)?;
    out.push(']');
    Ok(())
}

fn write_search_hits(out: &mut String, hits: &[SearchHit]) -> Result<(), KeePassError> {
    out.push('[');
    push_budget(out, hits, write_search_hit)?;
    out.push(']');
    Ok(())
}

/// Serializes a list of entry snapshots into one buffer.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_LIMIT` when the encoded list would exceed 64 MiB.
pub fn entry_list(entries: &[EntryInfo]) -> Result<String, KeePassError> {
    let mut out = String::with_capacity(entries.len().saturating_mul(128).saturating_add(2));
    write_entry_list(&mut out, entries)?;
    Ok(out)
}

/// Serializes a list of group snapshots into one buffer.
pub fn group_list(groups: &[GroupInfo]) -> Result<String, KeePassError> {
    let mut out = String::with_capacity(groups.len().saturating_mul(96).saturating_add(2));
    write_group_list(&mut out, groups)?;
    Ok(out)
}

/// Serializes a list of search hits into one buffer.
pub fn search_hits(hits: &[SearchHit]) -> Result<String, KeePassError> {
    let mut out = String::with_capacity(hits.len().saturating_mul(64).saturating_add(2));
    write_search_hits(&mut out, hits)?;
    Ok(out)
}

/// Entry list inside `{ "ok": true, "value": ... }` with no intermediate join.
pub fn ok_entry_list(entries: &[EntryInfo]) -> Result<String, KeePassError> {
    let mut body = String::new();
    write_entry_list(&mut body, entries)?;
    Ok(format!("{{\"ok\":true,\"value\":{body}}}"))
}

/// Group list inside the success envelope.
pub fn ok_group_list(groups: &[GroupInfo]) -> Result<String, KeePassError> {
    let mut body = String::new();
    write_group_list(&mut body, groups)?;
    Ok(format!("{{\"ok\":true,\"value\":{body}}}"))
}

/// Search hits inside the success envelope.
pub fn ok_search_hits(hits: &[SearchHit]) -> Result<String, KeePassError> {
    let mut body = String::new();
    write_search_hits(&mut body, hits)?;
    Ok(format!("{{\"ok\":true,\"value\":{body}}}"))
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
    let mut escaped = zeroize::Zeroizing::new(escape(value));
    let json = format!("{{\"ok\":true,\"value\":{}}}", escaped.as_str());
    escaped.zeroize();
    json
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
