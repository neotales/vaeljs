//! Native `vael:keepass` bindings for QuickJS.
//!
//! The document model, credential assembly, limits, redaction, and byte
//! `open`/`save` live in [`vaeljs_std::keepass`]. This module reuses the shared
//! JavaScript facade ([`vaeljs_std::keepass::JS_FACADE`]), validates every
//! argument again with QuickJS property descriptors, and offloads `open` and
//! `save` to the `HostReactor` worker pool. File helpers throw
//! `VAEL_KEEPASS_UNSUPPORTED` in `virtual-fs` mode.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, String as JsString, TypedArray, Value,
    function::Rest, module::ModuleDef,
};
use vaeljs_std::keepass::json;
use vaeljs_std::keepass::{
    self, CredentialInput, DeleteMode, DeleteOptions, EntryInput, EntryPatch, FieldInput,
    GroupInput, KeePassError, KeePassLimits, KeePassLimitsProfile, Limits, ListOptions,
    MergeStrategyOption, OtpAlgorithmOption, OtpDigitsOption, OtpEncoderOption, PathComparison,
    SaveOptions, SavePreset, SecretInput, TotpParams, Vault,
};

use crate::native::{
    define_own_method, define_own_prop, freeze_native, new_null_proto_object, parse_options,
    with_uint8_array_bytes_ex,
};

/// Canonical module specifier.
pub(super) const SPECIFIER: &str = keepass::SPECIFIER;

/// Exact named exports of `vael:keepass`, in spec §2.1 order.
pub(super) const EXPORTS: &[&str] = &[
    "KeePassError",
    "create",
    "open",
    "openSync",
    "openFile",
    "openFileSync",
    "parseOtpUri",
    "totp",
    "hotp",
    "verifyTotp",
    "verifyHotp",
    "Database",
];

fn factory_source() -> String {
    // `concat!` only accepts literals. The shared facade is a `&str`, so the
    // expression parentheses are added here. The bytes match the previous
    // `concat!("(\n", include_str!(...), "\n)")` wrapping.
    format!("(\n{}\n)", vaeljs_std::keepass::JS_FACADE)
}

const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

/// Maximum live decrypted vault handles retained per context.
const MAX_OPEN_DATABASES: usize = 256;
/// Maximum async saves in flight for one database handle.
const MAX_INFLIGHT_SAVES: usize = 2;

enum Boundary {
    Js(rquickjs::Error),
    Keepass(KeePassError),
    Internal,
}

impl From<rquickjs::Error> for Boundary {
    fn from(error: rquickjs::Error) -> Self {
        Self::Js(error)
    }
}

impl From<KeePassError> for Boundary {
    fn from(error: KeePassError) -> Self {
        Self::Keepass(error)
    }
}

type KResult<T> = std::result::Result<T, Boundary>;

/// Per-context handle table.
pub(super) struct KeepassTable {
    next: u64,
    handles: BTreeMap<u64, Option<Vault>>,
    inflight_saves: BTreeMap<u64, Arc<AtomicUsize>>,
}

impl KeepassTable {
    pub(super) fn new() -> Self {
        Self {
            next: 0,
            handles: BTreeMap::new(),
            inflight_saves: BTreeMap::new(),
        }
    }

    fn insert(&mut self, vault: Vault) -> KResult<u64> {
        if self.handles.len() >= MAX_OPEN_DATABASES {
            return Err(Boundary::Keepass(KeePassError::new(
                keepass::KeePassErrorCode::Limit,
                "too many open KDBX databases",
            )));
        }
        self.next = self.next.checked_add(1).ok_or(Boundary::Internal)?;
        self.handles.insert(self.next, Some(vault));
        self.inflight_saves
            .insert(self.next, Arc::new(AtomicUsize::new(0)));
        Ok(self.next)
    }

    fn inflight_saves(&self, id: u64) -> Option<Arc<AtomicUsize>> {
        self.inflight_saves.get(&id).cloned()
    }
}

struct SaveInflightGuard {
    counter: Arc<AtomicUsize>,
}

impl SaveInflightGuard {
    fn try_acquire(counter: &Arc<AtomicUsize>) -> KResult<Self> {
        counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < MAX_INFLIGHT_SAVES).then_some(current + 1)
            })
            .map_err(|_| {
                Boundary::Keepass(KeePassError::new(
                    keepass::KeePassErrorCode::Limit,
                    "too many concurrent save operations",
                ))
            })?;
        Ok(Self {
            counter: Arc::clone(counter),
        })
    }
}

impl Drop for SaveInflightGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

fn type_error<'js>(ctx: &Ctx<'js>, message: &str) -> Boundary {
    Boundary::Js(Exception::throw_type(ctx, message))
}

fn read_string<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<String> {
    let mut text = read_secret_string(ctx, value, message)?;
    Ok(std::mem::take(&mut *text))
}

/// Copies a JS string into a zeroizing buffer before NUL or syntax checks.
fn read_secret_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    message: &str,
) -> KResult<zeroize::Zeroizing<String>> {
    let text = JsString::from_value(value.clone())
        .map_err(|_| type_error(ctx, message))?
        .to_string()
        .map_err(|_| type_error(ctx, message))?;
    let text = zeroize::Zeroizing::new(text);
    if text.contains('\0') {
        return Err(type_error(ctx, message));
    }
    Ok(text)
}

fn opt_string<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<Option<String>> {
    if value.is_undefined() {
        return Ok(None);
    }
    read_string(ctx, value, message).map(Some)
}

fn read_u64<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<u64> {
    let number = value.as_number().ok_or_else(|| type_error(ctx, message))?;
    if !number.is_finite()
        || number.trunc() != number
        || number < 0.0
        || number > MAX_SAFE_INTEGER_F64
    {
        return Err(type_error(ctx, message));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(number as u64)
}

fn opt_u64<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<Option<u64>> {
    if value.is_undefined() {
        return Ok(None);
    }
    read_u64(ctx, value, message).map(Some)
}

fn read_bool<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<bool> {
    value.as_bool().ok_or_else(|| type_error(ctx, message))
}

fn backing_is_resizable<'js>(value: &Value<'js>) -> bool {
    let Ok(view) = Object::from_value(value.clone()) else {
        return false;
    };
    let Ok(buffer) = view.get::<_, Value>("buffer") else {
        return false;
    };
    let Ok(buffer) = Object::from_value(buffer) else {
        return false;
    };
    if buffer
        .get::<_, Value>("resizable")
        .ok()
        .and_then(|flag| flag.as_bool())
        == Some(true)
    {
        return true;
    }
    // QuickJS exposes `resize` on every ArrayBuffer prototype. A view is
    // resizable only when its own max length exceeds the current length.
    let max = buffer
        .get::<_, Value>("maxByteLength")
        .ok()
        .and_then(|flag| flag.as_number());
    let len = buffer
        .get::<_, Value>("byteLength")
        .ok()
        .and_then(|flag| flag.as_number());
    max.is_some_and(|max| len.is_some_and(|len| max > len))
}

fn read_bytes<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<Vec<u8>> {
    if backing_is_resizable(value) {
        return Err(type_error(
            ctx,
            "ResizableArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    with_uint8_array_bytes_ex(
        ctx,
        value,
        message,
        |ctx| Exception::throw_type(ctx, "Uint8Array buffer is detached or out of bounds"),
        |slice, is_shared| {
            if is_shared {
                return Err(Exception::throw_type(
                    ctx,
                    "SharedArrayBuffer-backed Uint8Array is not supported",
                ));
            }
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(slice.len())
                .map_err(|_| Exception::throw_range(ctx, "byte buffer exceeds allocation limit"))?;
            bytes.extend_from_slice(slice);
            Ok(bytes)
        },
    )
    .map_err(Boundary::Js)
}

fn visit_object<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    message: &str,
    mut on_field: impl FnMut(&Ctx<'js>, &str, &Value<'js>) -> KResult<()>,
) -> KResult<()> {
    let mut deferred: Option<Boundary> = None;
    parse_options(
        ctx,
        Some(value),
        message,
        |ctx, key, field| match on_field(ctx, key, field) {
            Ok(()) => Ok(()),
            Err(Boundary::Js(error)) => Err(error),
            Err(other) => {
                deferred = Some(other);
                Ok(())
            }
        },
    )?;
    match deferred {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn parse_limits_object<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<KeePassLimits> {
    let mut limits = KeePassLimits::default();
    visit_object(
        ctx,
        value,
        "options.limits must be a plain object",
        |ctx, key, field| {
            let message = "limits values must be non-negative safe integers";
            match key {
                "maxInputBytes" => limits.max_input_bytes = opt_u64(ctx, field, message)?,
                "maxHeaderBytes" => limits.max_header_bytes = opt_u64(ctx, field, message)?,
                "maxAesKdfRounds" => limits.max_aes_kdf_rounds = opt_u64(ctx, field, message)?,
                "maxArgon2MemoryKib" => {
                    limits.max_argon2_memory_kib = opt_u64(ctx, field, message)?
                }
                "maxArgon2Time" => limits.max_argon2_time = opt_u64(ctx, field, message)?,
                "maxArgon2Lanes" => limits.max_argon2_lanes = opt_u64(ctx, field, message)?,
                "maxArgon2WorkKibPasses" => {
                    limits.max_argon2_work_kib_passes = opt_u64(ctx, field, message)?;
                }
                "maxDecompressedBytes" => {
                    limits.max_decompressed_bytes = opt_u64(ctx, field, message)?;
                }
                "maxBlocks" => limits.max_blocks = opt_u64(ctx, field, message)?,
                "maxBlockBytes" => limits.max_block_bytes = opt_u64(ctx, field, message)?,
                "maxXmlChars" => limits.max_xml_chars = opt_u64(ctx, field, message)?,
                "maxXmlDepth" => limits.max_xml_depth = opt_u64(ctx, field, message)?,
                "maxBinaryBytes" => limits.max_binary_bytes = opt_u64(ctx, field, message)?,
                "maxBinaryRecords" => limits.max_binary_records = opt_u64(ctx, field, message)?,
                "maxEntries" => limits.max_entries = opt_u64(ctx, field, message)?,
                _ => return Err(type_error(ctx, "unknown options.limits key")),
            }
            Ok(())
        },
    )?;
    Ok(limits)
}

fn parse_limits<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<Limits> {
    if value.is_undefined() {
        return Ok(Limits::standard());
    }
    let mut profile = KeePassLimitsProfile::Standard;
    let mut overrides = KeePassLimits::default();
    visit_object(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, field| {
            match key {
                "profile" => {
                    let text = read_string(ctx, field, "options.profile must be a string")?;
                    profile = KeePassLimitsProfile::parse(&text).ok_or_else(|| {
                        type_error(ctx, "options.profile must be \"standard\" or \"trusted\"")
                    })?;
                }
                "limits" => overrides = parse_limits_object(ctx, field)?,
                _ => return Err(type_error(ctx, "unknown option key")),
            }
            Ok(())
        },
    )?;
    Ok(profile.limits().apply(&overrides)?)
}

fn parse_credentials<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    allow_key_path: bool,
) -> KResult<CredentialInput> {
    let mut input = CredentialInput::default();
    let mut key_path: Option<String> = None;
    visit_object(
        ctx,
        value,
        "credentials must be a plain object",
        |ctx, key, field| {
            match key {
                "password" => {
                    input.password = Some(read_string(
                        ctx,
                        field,
                        "credentials.password must be a string",
                    )?);
                }
                "keyFile" => {
                    input.key_file = Some(read_bytes(
                        ctx,
                        field,
                        "credentials.keyFile must be a Uint8Array",
                    )?);
                }
                "keyFilePath" if allow_key_path => {
                    key_path = Some(read_string(
                        ctx,
                        field,
                        "credentials.keyFilePath must be a string",
                    )?);
                }
                "keyFilePath" => {
                    return Err(type_error(
                        ctx,
                        "credentials.keyFilePath is accepted only by the file helpers",
                    ));
                }
                _ => return Err(type_error(ctx, "unknown credentials key")),
            }
            Ok(())
        },
    )?;
    if key_path.is_some() && input.key_file.is_some() {
        return Err(type_error(
            ctx,
            "credentials.keyFile and credentials.keyFilePath are mutually exclusive",
        ));
    }
    if let Some(path) = key_path {
        input.key_file_path = Some(path);
    }
    Ok(input)
}

fn parse_comparison<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<PathComparison> {
    if value.is_undefined() {
        return Ok(PathComparison::AsciiCaseInsensitive);
    }
    let mut comparison = PathComparison::AsciiCaseInsensitive;
    visit_object(
        ctx,
        value,
        "query must be a plain object",
        |ctx, key, field| {
            match key {
                "comparison" => {
                    let text = read_string(ctx, field, "query.comparison must be a string")?;
                    comparison = match text.as_str() {
                        "ascii-case-insensitive" => PathComparison::AsciiCaseInsensitive,
                        "ordinal" => PathComparison::Ordinal,
                        _ => {
                            return Err(type_error(
                                ctx,
                                "query.comparison must be \"ascii-case-insensitive\" or \"ordinal\"",
                            ));
                        }
                    };
                }
                _ => return Err(type_error(ctx, "unknown query key")),
            }
            Ok(())
        },
    )?;
    Ok(comparison)
}

fn parse_list<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<ListOptions> {
    let mut options = ListOptions {
        group: None,
        recursive: true,
    };
    if value.is_undefined() {
        return Ok(options);
    }
    visit_object(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, field| {
            match key {
                "group" => {
                    let text = read_string(ctx, field, "options.group must be a string")?;
                    options.group = Some(keepass::parse_uuid(&text)?);
                }
                "recursive" => {
                    options.recursive =
                        read_bool(ctx, field, "options.recursive must be a boolean")?;
                }
                _ => return Err(type_error(ctx, "unknown option key")),
            }
            Ok(())
        },
    )?;
    Ok(options)
}

fn parse_delete<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<DeleteOptions> {
    let mut options = DeleteOptions::default();
    if value.is_undefined() {
        return Ok(options);
    }
    visit_object(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, field| {
            match key {
                "mode" => {
                    let text = read_string(ctx, field, "options.mode must be a string")?;
                    options.mode = Some(match text.as_str() {
                        "recycle" => DeleteMode::Recycle,
                        "purge" => DeleteMode::Purge,
                        _ => {
                            return Err(type_error(
                                ctx,
                                "options.mode must be \"recycle\" or \"purge\"",
                            ));
                        }
                    });
                }
                _ => return Err(type_error(ctx, "unknown option key")),
            }
            Ok(())
        },
    )?;
    Ok(options)
}

fn parse_string_array<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    message: &str,
) -> KResult<Vec<String>> {
    let array = Array::from_value(value.clone()).map_err(|_| type_error(ctx, message))?;
    let mut out = Vec::with_capacity(array.len());
    for index in 0..array.len() {
        let item: Value = array.get(index)?;
        out.push(read_string(ctx, &item, message)?);
    }
    Ok(out)
}

fn parse_group_input<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<GroupInput> {
    let mut input = GroupInput::default();
    visit_object(
        ctx,
        value,
        "input must be a plain object",
        |ctx, key, field| {
            match key {
                "name" => input.name = read_string(ctx, field, "input.name must be a string")?,
                "notes" => input.notes = opt_string(ctx, field, "input.notes must be a string")?,
                "tags" => input.tags = Some(parse_string_array(ctx, field, "input.tags")?),
                "iconId" => {
                    input.icon_id = Some(
                        u32::try_from(read_u64(ctx, field, "input.iconId must be a u32")?)
                            .map_err(|_| type_error(ctx, "input.iconId must be a u32"))?,
                    );
                }
                _ => return Err(type_error(ctx, "unknown input key")),
            }
            Ok(())
        },
    )?;
    Ok(input)
}

fn parse_expires<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<Option<f64>> {
    if value.is_null() {
        return Ok(None);
    }
    let number = value.as_number().ok_or_else(|| type_error(ctx, message))?;
    if !number.is_finite() {
        return Err(type_error(ctx, message));
    }
    Ok(Some(number))
}

fn parse_field_inputs<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<Vec<FieldInput>> {
    let array = Array::from_value(value.clone())
        .map_err(|_| type_error(ctx, "input.fields must be an array"))?;
    let mut fields = Vec::with_capacity(array.len());
    for index in 0..array.len() {
        let item: Value = array.get(index)?;
        let mut field = FieldInput {
            key: String::new(),
            value: String::new(),
            protected: false,
        };
        visit_object(
            ctx,
            &item,
            "input.fields entries must be plain objects",
            |ctx, key, value| {
                match key {
                    "key" => field.key = read_string(ctx, value, "field.key must be a string")?,
                    "value" => {
                        field.value = read_string(ctx, value, "field.value must be a string")?;
                    }
                    "protected" => {
                        field.protected =
                            read_bool(ctx, value, "field.protected must be a boolean")?;
                    }
                    _ => return Err(type_error(ctx, "unknown field key")),
                }
                Ok(())
            },
        )?;
        fields.push(field);
    }
    Ok(fields)
}

fn parse_entry_input<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<EntryInput> {
    let mut input = EntryInput::default();
    visit_object(
        ctx,
        value,
        "input must be a plain object",
        |ctx, key, field| {
            match key {
                "title" => input.title = read_string(ctx, field, "input.title must be a string")?,
                "username" => {
                    input.username = opt_string(ctx, field, "input.username must be a string")?
                }
                "password" => {
                    input.password = opt_string(ctx, field, "input.password must be a string")?
                }
                "url" => input.url = opt_string(ctx, field, "input.url must be a string")?,
                "notes" => input.notes = opt_string(ctx, field, "input.notes must be a string")?,
                "tags" => input.tags = Some(parse_string_array(ctx, field, "input.tags")?),
                "iconId" => {
                    input.icon_id = Some(
                        u32::try_from(read_u64(ctx, field, "input.iconId must be a u32")?)
                            .map_err(|_| type_error(ctx, "input.iconId must be a u32"))?,
                    );
                }
                "expires" => {
                    input.expires = Some(parse_expires(
                        ctx,
                        field,
                        "input.expires must be a number or null",
                    )?);
                }
                "fields" => input.fields = parse_field_inputs(ctx, field)?,
                _ => return Err(type_error(ctx, "unknown input key")),
            }
            Ok(())
        },
    )?;
    Ok(input)
}

fn parse_entry_patch<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<EntryPatch> {
    let mut patch = EntryPatch::default();
    visit_object(
        ctx,
        value,
        "patch must be a plain object",
        |ctx, key, field| {
            match key {
                "title" => patch.title = opt_string(ctx, field, "patch.title must be a string")?,
                "username" => {
                    patch.username = opt_string(ctx, field, "patch.username must be a string")?
                }
                "password" => {
                    patch.password = opt_string(ctx, field, "patch.password must be a string")?
                }
                "url" => patch.url = opt_string(ctx, field, "patch.url must be a string")?,
                "notes" => patch.notes = opt_string(ctx, field, "patch.notes must be a string")?,
                "tags" => patch.tags = Some(parse_string_array(ctx, field, "patch.tags")?),
                "iconId" => {
                    patch.icon_id = Some(
                        u32::try_from(read_u64(ctx, field, "patch.iconId must be a u32")?)
                            .map_err(|_| type_error(ctx, "patch.iconId must be a u32"))?,
                    );
                }
                "expires" => {
                    patch.expires = Some(parse_expires(
                        ctx,
                        field,
                        "patch.expires must be a number or null",
                    )?);
                }
                _ => return Err(type_error(ctx, "unknown patch key")),
            }
            Ok(())
        },
    )?;
    Ok(patch)
}

fn parse_save_options<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<SaveOptions> {
    let mut options = SaveOptions::default();
    if value.is_undefined() {
        return Ok(options);
    }
    visit_object(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, field| {
            match key {
                "preset" => {
                    let text = read_string(ctx, field, "options.preset must be a string")?;
                    options.preset = match text.as_str() {
                        "preserve" => SavePreset::Preserve,
                        "recommended" => SavePreset::Recommended,
                        "compatible" => SavePreset::Compatible,
                        "kdbx3" => SavePreset::Kdbx3,
                        _ => {
                            return Err(type_error(
                                ctx,
                                "options.preset must be preserve, recommended, compatible, or kdbx3",
                            ));
                        }
                    };
                }
                "cipher" => {
                    let text = read_string(ctx, field, "options.cipher must be a string")?;
                    options.overrides.cipher = Some(match text.as_str() {
                        "aes" => keepass::CrateOuterCipher::Aes,
                        "chacha20" => keepass::CrateOuterCipher::ChaCha20,
                        _ => {
                            return Err(type_error(
                                ctx,
                                "options.cipher must be \"aes\" or \"chacha20\"",
                            ));
                        }
                    });
                }
                "kdf" => {
                    let text = read_string(ctx, field, "options.kdf must be a string")?;
                    options.overrides.kdf = Some(match text.as_str() {
                        "argon2id" => keepass::CrateKdf::Argon2id,
                        "argon2d" => keepass::CrateKdf::Argon2d,
                        "aes" => keepass::CrateKdf::Aes,
                        _ => {
                            return Err(type_error(
                                ctx,
                                "options.kdf must be argon2id, argon2d, or aes",
                            ));
                        }
                    });
                }
                "compression" => {
                    let text = read_string(ctx, field, "options.compression must be a string")?;
                    options.overrides.compression = Some(match text.as_str() {
                        "gzip" => keepass::CrateCompression::GZip,
                        "none" => keepass::CrateCompression::None,
                        _ => {
                            return Err(type_error(
                                ctx,
                                "options.compression must be \"gzip\" or \"none\"",
                            ));
                        }
                    });
                }
                "argon2MemoryKib" => {
                    options.overrides.argon2_memory_kib = Some(
                        u32::try_from(read_u64(
                            ctx,
                            field,
                            "options.argon2MemoryKib must be a u32",
                        )?)
                        .map_err(|_| type_error(ctx, "options.argon2MemoryKib must be a u32"))?,
                    );
                }
                "argon2Time" => {
                    options.overrides.argon2_time = Some(
                        u32::try_from(read_u64(ctx, field, "options.argon2Time must be a u32")?)
                            .map_err(|_| type_error(ctx, "options.argon2Time must be a u32"))?,
                    );
                }
                "argon2Lanes" => {
                    options.overrides.argon2_lanes = Some(
                        u32::try_from(read_u64(ctx, field, "options.argon2Lanes must be a u32")?)
                            .map_err(|_| type_error(ctx, "options.argon2Lanes must be a u32"))?,
                    );
                }
                "aesKdfRounds" => {
                    options.overrides.aes_kdf_rounds =
                        opt_u64(ctx, field, "options.aesKdfRounds must be a safe integer")?;
                }
                _ => return Err(type_error(ctx, "unknown option key")),
            }
            Ok(())
        },
    )?;
    Ok(options)
}

fn parse_otp_algorithm<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<OtpAlgorithmOption> {
    if value.is_undefined() {
        return Ok(OtpAlgorithmOption::Sha1);
    }
    let text = read_string(ctx, value, "algorithm must be a string")?;
    match text.as_str() {
        "SHA1" => Ok(OtpAlgorithmOption::Sha1),
        "SHA256" => Ok(OtpAlgorithmOption::Sha256),
        "SHA512" => Ok(OtpAlgorithmOption::Sha512),
        _ => Err(type_error(ctx, "algorithm must be SHA1, SHA256, or SHA512")),
    }
}

fn parse_otp_digits<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<OtpDigitsOption> {
    if value.is_undefined() {
        return Ok(OtpDigitsOption::Six);
    }
    let digits = read_u64(ctx, value, "digits must be 5, 6, or 8")?;
    OtpDigitsOption::from_count(u8::try_from(digits).unwrap_or(0))
        .ok_or_else(|| type_error(ctx, "digits must be 5, 6, or 8"))
}

fn parse_otp_encoder<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<OtpEncoderOption> {
    if value.is_undefined() {
        return Ok(OtpEncoderOption::Standard);
    }
    let text = read_string(ctx, value, "encoder must be a string")?;
    match text.as_str() {
        "standard" => Ok(OtpEncoderOption::Standard),
        "steam" => Ok(OtpEncoderOption::Steam),
        _ => Err(type_error(ctx, "encoder must be \"standard\" or \"steam\"")),
    }
}

fn parse_secret<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<SecretInput> {
    if value.is_string() {
        return Ok(SecretInput::Base32(read_string(
            ctx,
            value,
            "secret must be a string or Uint8Array",
        )?));
    }
    if value.is_object() && !value.is_array() && TypedArray::<u8>::from_value(value.clone()).is_ok()
    {
        return Ok(SecretInput::Bytes(read_bytes(
            ctx,
            value,
            "secret must be a string or Uint8Array",
        )?));
    }
    Err(type_error(ctx, "secret must be a string or Uint8Array"))
}

struct ParsedTotp {
    secret: SecretInput,
    algorithm: OtpAlgorithmOption,
    digits: OtpDigitsOption,
    period: u64,
    encoder: OtpEncoderOption,
}

fn parse_totp<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<ParsedTotp> {
    let mut parsed = ParsedTotp {
        secret: SecretInput::Base32(String::new()),
        algorithm: OtpAlgorithmOption::Sha1,
        digits: OtpDigitsOption::Six,
        period: 30,
        encoder: OtpEncoderOption::Standard,
    };
    let mut seen_secret = false;
    visit_object(
        ctx,
        value,
        "params must be a plain object",
        |ctx, key, field| {
            match key {
                "secret" => {
                    parsed.secret = parse_secret(ctx, field)?;
                    seen_secret = true;
                }
                "algorithm" => parsed.algorithm = parse_otp_algorithm(ctx, field)?,
                "digits" => parsed.digits = parse_otp_digits(ctx, field)?,
                "period" => {
                    parsed.period = read_u64(ctx, field, "period must be a positive integer")?
                }
                "encoder" => parsed.encoder = parse_otp_encoder(ctx, field)?,
                _ => return Err(type_error(ctx, "unknown params key")),
            }
            Ok(())
        },
    )?;
    if !seen_secret {
        return Err(type_error(ctx, "params.secret is required"));
    }
    Ok(parsed)
}

struct ParsedHotp {
    secret: SecretInput,
    algorithm: OtpAlgorithmOption,
    digits: OtpDigitsOption,
    counter: u64,
}

fn parse_hotp<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<ParsedHotp> {
    let mut parsed = ParsedHotp {
        secret: SecretInput::Base32(String::new()),
        algorithm: OtpAlgorithmOption::Sha1,
        digits: OtpDigitsOption::Six,
        counter: 0,
    };
    let mut seen_secret = false;
    let mut seen_counter = false;
    visit_object(
        ctx,
        value,
        "params must be a plain object",
        |ctx, key, field| {
            match key {
                "secret" => {
                    parsed.secret = parse_secret(ctx, field)?;
                    seen_secret = true;
                }
                "algorithm" => parsed.algorithm = parse_otp_algorithm(ctx, field)?,
                "digits" => parsed.digits = parse_otp_digits(ctx, field)?,
                "counter" => {
                    parsed.counter = read_u64(ctx, field, "counter must be a safe integer")?;
                    seen_counter = true;
                }
                _ => return Err(type_error(ctx, "unknown params key")),
            }
            Ok(())
        },
    )?;
    if !seen_secret {
        return Err(type_error(ctx, "params.secret is required"));
    }
    if !seen_counter {
        return Err(type_error(ctx, "params.counter is required"));
    }
    Ok(parsed)
}

fn totp_params(parsed: &ParsedTotp) -> TotpParams {
    TotpParams {
        secret: parsed.secret.clone(),
        algorithm: parsed.algorithm,
        digits: parsed.digits,
        period: parsed.period,
        encoder: parsed.encoder,
    }
}

fn hotp_params(parsed: &ParsedHotp) -> keepass::HotpParams {
    keepass::HotpParams {
        secret: parsed.secret.clone(),
        algorithm: parsed.algorithm,
        digits: parsed.digits,
        counter: parsed.counter,
    }
}

// ---------------------------------------------------------------------------
// State and dispatch
// ---------------------------------------------------------------------------

fn with_vault_mut<'js, R>(
    ctx: &Ctx<'js>,
    handle: u64,
    operation: impl FnOnce(&mut Vault) -> KResult<R>,
) -> KResult<R> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    let mut table = state.keepass_state.borrow_mut();
    let vault = table
        .handles
        .get_mut(&handle)
        .and_then(|slot| slot.as_mut())
        .ok_or_else(|| Boundary::Keepass(KeePassError::closed()))?;
    operation(vault)
}

fn with_vault<'js, R>(
    ctx: &Ctx<'js>,
    handle: u64,
    operation: impl FnOnce(&Vault) -> KResult<R>,
) -> KResult<R> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    let table = state.keepass_state.borrow();
    let vault = table
        .handles
        .get(&handle)
        .and_then(|slot| slot.as_ref())
        .ok_or_else(|| Boundary::Keepass(KeePassError::closed()))?;
    operation(vault)
}

fn close_handle(ctx: &Ctx<'_>, handle: u64) -> KResult<()> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    let mut table = state.keepass_state.borrow_mut();
    table.inflight_saves.remove(&handle);
    if let Some(Some(mut vault)) = table.handles.remove(&handle) {
        use zeroize::Zeroize;
        vault.db.zeroize();
    }
    Ok(())
}

fn acquire_save_permit(ctx: &Ctx<'_>, handle: u64) -> KResult<SaveInflightGuard> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    let counter = state
        .keepass_state
        .borrow()
        .inflight_saves(handle)
        .ok_or_else(|| Boundary::Keepass(KeePassError::closed()))?;
    SaveInflightGuard::try_acquire(&counter)
}

fn insert_vault(ctx: &Ctx<'_>, vault: Vault) -> KResult<u64> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    state.keepass_state.borrow_mut().insert(vault)
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn encode_find(value: Option<keepass::FindResult>) -> String {
    match value {
        Some(keepass::FindResult::Entry(entry)) => json::ok_entry_info(&entry),
        Some(keepass::FindResult::Group(group)) => json::ok_group_info(&group),
        None => json::ok("null"),
    }
}

fn module_call<'js>(ctx: &Ctx<'js>, method: &str, args: &Array<'js>) -> KResult<String> {
    let length = args.len();
    match method {
        "create" => {
            if length > 1 {
                return Err(type_error(ctx, "create takes zero or one argument"));
            }
            let mut limits = Limits::standard();
            let mut name = None;
            let mut description = None;
            if length == 1 {
                let value: Value = args.get(0)?;
                if !value.is_undefined() {
                    let mut profile = KeePassLimitsProfile::Standard;
                    let mut overrides = KeePassLimits::default();
                    visit_object(
                        ctx,
                        &value,
                        "options must be a plain object",
                        |ctx, key, field| {
                            match key {
                                "profile" => {
                                    let text = read_string(
                                        ctx,
                                        field,
                                        "options.profile must be a string",
                                    )?;
                                    profile = KeePassLimitsProfile::parse(&text).ok_or_else(|| {
                                    type_error(
                                        ctx,
                                        "options.profile must be \"standard\" or \"trusted\"",
                                    )
                                })?;
                                }
                                "limits" => overrides = parse_limits_object(ctx, field)?,
                                "name" => {
                                    name = Some(read_string(
                                        ctx,
                                        field,
                                        "options.name must be a string",
                                    )?);
                                }
                                "description" => {
                                    description = Some(read_string(
                                        ctx,
                                        field,
                                        "options.description must be a string",
                                    )?);
                                }
                                _ => return Err(type_error(ctx, "unknown option key")),
                            }
                            Ok(())
                        },
                    )?;
                    limits = profile.limits().apply(&overrides)?;
                }
            }
            let vault = Vault::create(limits, name, description)?;
            let id = insert_vault(ctx, vault)?;
            Ok(json::ok(&id.to_string()))
        }
        "open" | "openFile" => {
            if method == "openFile" && virtual_fs_refusal(ctx).is_some() {
                return Err(Boundary::Keepass(KeePassError::new(
                    keepass::KeePassErrorCode::Unsupported,
                    "KDBX file helpers are unavailable in virtual-fs mode",
                )));
            }
            if !(2..=3).contains(&length) {
                return Err(type_error(ctx, "open takes two or three arguments"));
            }
            let first: Value = args.get(0)?;
            let credentials_value: Value = args.get(1)?;
            let options_value: Value = if length == 3 {
                args.get(2)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let input = parse_credentials(ctx, &credentials_value, method == "openFile")?;
            let limits = parse_limits(ctx, &options_value)?;
            let bytes = if method == "openFile" {
                let path = read_string(ctx, &first, "path must be a string")?;
                keepass::file::read_vault(&path, limits.read.max_input_bytes)?
            } else {
                read_bytes(ctx, &first, "bytes must be a Uint8Array")?
            };
            let mut credentials = keepass::build_credentials(&input)?;
            let vault = Vault::open(&bytes, &mut credentials, limits)?;
            let id = insert_vault(ctx, vault)?;
            Ok(json::ok(&id.to_string()))
        }
        "parseOtpUri" => {
            if length != 1 {
                return Err(type_error(ctx, "parseOtpUri takes one argument"));
            }
            let uri: Value = args.get(0)?;
            let otp_uri = read_secret_string(ctx, &uri, "uri must be a string")?;
            Ok(json::ok(&json::otp_config(&keepass::parse_otp_uri(
                otp_uri.as_str(),
            )?)))
        }
        "totp" => {
            if !(1..=2).contains(&length) {
                return Err(type_error(ctx, "totp takes one or two arguments"));
            }
            let params: Value = args.get(0)?;
            let parsed = parse_totp(ctx, &params)?;
            let timestamp = if length == 2 {
                let value: Value = args.get(1)?;
                if value.is_undefined() {
                    now_seconds()
                } else {
                    read_u64(ctx, &value, "timestamp must be a safe integer")?
                }
            } else {
                now_seconds()
            };
            let code = zeroize::Zeroizing::new(keepass::totp(&totp_params(&parsed), timestamp)?);
            Ok(json::ok_string(&code))
        }
        "hotp" => {
            if length != 1 {
                return Err(type_error(ctx, "hotp takes one argument"));
            }
            let params: Value = args.get(0)?;
            let parsed = parse_hotp(ctx, &params)?;
            Ok(json::ok_string(&keepass::hotp(&hotp_params(&parsed))?))
        }
        "verifyTotp" => {
            if !(2..=4).contains(&length) {
                return Err(type_error(ctx, "verifyTotp takes two to four arguments"));
            }
            let code: Value = args.get(0)?;
            let code = read_string(ctx, &code, "code must be a string")?;
            let params: Value = args.get(1)?;
            let parsed = parse_totp(ctx, &params)?;
            let timestamp = if length >= 3 {
                let value: Value = args.get(2)?;
                if value.is_undefined() {
                    now_seconds()
                } else {
                    read_u64(ctx, &value, "timestamp must be a safe integer")?
                }
            } else {
                now_seconds()
            };
            let window = if length == 4 {
                let value: Value = args.get(3)?;
                if value.is_undefined() {
                    1
                } else {
                    read_u64(ctx, &value, "window must be a safe integer")?
                }
            } else {
                1
            };
            if window > 5 {
                return Err(type_error(ctx, "window must be at most 5"));
            }
            Ok(json::ok_bool(keepass::verify_totp(
                &code,
                &totp_params(&parsed),
                timestamp,
                window,
            )?))
        }
        "verifyHotp" => {
            if !(2..=3).contains(&length) {
                return Err(type_error(ctx, "verifyHotp takes two or three arguments"));
            }
            let code: Value = args.get(0)?;
            let code = read_string(ctx, &code, "code must be a string")?;
            let params: Value = args.get(1)?;
            let parsed = parse_hotp(ctx, &params)?;
            let lookahead = if length == 3 {
                let value: Value = args.get(2)?;
                if value.is_undefined() {
                    0
                } else {
                    read_u64(ctx, &value, "lookahead must be a safe integer")?
                }
            } else {
                0
            };
            if lookahead > 10 {
                return Err(type_error(ctx, "lookahead must be at most 10"));
            }
            Ok(json::ok_bool(keepass::verify_hotp(
                &code,
                &hotp_params(&parsed),
                lookahead,
            )?))
        }
        _ => Err(type_error(ctx, "unknown KDBX module method")),
    }
}

fn method_call<'js>(
    ctx: &Ctx<'js>,
    handle: u64,
    method: &str,
    args: &Array<'js>,
) -> KResult<String> {
    let length = args.len();
    let string_arg = |index: usize, message: &str| -> KResult<String> {
        let value: Value = args.get(index).map_err(Boundary::Js)?;
        read_string(ctx, &value, message)
    };
    match method {
        "entryCount" => with_vault(ctx, handle, |vault| {
            let mut entries = 0usize;
            vault.db.walk(|_| {}, |_| entries += 1);
            Ok(json::ok(&entries.to_string()))
        }),
        "close" => {
            close_handle(ctx, handle)?;
            Ok(json::ok_unit())
        }
        "meta" => with_vault(ctx, handle, |vault| {
            Ok(json::ok(&json::database_meta(&vault.meta())))
        }),
        "rootGroup" => with_vault(ctx, handle, |vault| {
            Ok(json::ok_group_info(&vault.root_group()))
        }),
        "findEntryByPath" => {
            let path = string_arg(0, "path must be a string")?;
            let query: Value = if length >= 2 {
                args.get(1)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let comparison = parse_comparison(ctx, &query)?;
            with_vault(ctx, handle, |vault| {
                Ok(match vault.find_entry_by_path(&path, comparison)? {
                    Some(entry) => json::ok_entry_info(&entry),
                    None => json::ok("null"),
                })
            })
        }
        "findGroupByPath" => {
            let path = string_arg(0, "path must be a string")?;
            let query: Value = if length >= 2 {
                args.get(1)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let comparison = parse_comparison(ctx, &query)?;
            with_vault(ctx, handle, |vault| {
                Ok(match vault.find_group_by_path(&path, comparison)? {
                    Some(group) => json::ok_group_info(&group),
                    None => json::ok("null"),
                })
            })
        }
        "findByUuid" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            with_vault(ctx, handle, |vault| {
                Ok(encode_find(vault.find_by_uuid(&uuid)?))
            })
        }
        "listEntries" => {
            let options_value: Value = if length >= 1 {
                args.get(0)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let options = parse_list(ctx, &options_value)?;
            with_vault(ctx, handle, |vault| Ok(vault.list_entries_json(options)?))
        }
        "listGroups" => {
            let options_value: Value = if length >= 1 {
                args.get(0)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let options = parse_list(ctx, &options_value)?;
            with_vault(ctx, handle, |vault| Ok(vault.list_groups_json(options)?))
        }
        "search" => {
            let query = string_arg(0, "query must be a string")?;
            let comparison = if length >= 2 {
                let options: Value = args.get(1)?;
                parse_comparison(ctx, &options)?
            } else {
                PathComparison::AsciiCaseInsensitive
            };
            with_vault(ctx, handle, |vault| {
                Ok(vault.search_json(&query, comparison)?)
            })
        }
        "createGroup" => {
            let parent = string_arg(0, "parentUuid must be a string")?;
            let input_value: Value = args.get(1)?;
            let input = parse_group_input(ctx, &input_value)?;
            with_vault_mut(ctx, handle, |vault| {
                Ok(json::ok_group_info(&vault.create_group(&parent, &input)?))
            })
        }
        "renameGroup" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let name = string_arg(1, "name must be a string")?;
            with_vault_mut(ctx, handle, |vault| {
                Ok(json::ok_group_info(&vault.rename_group(&uuid, &name)?))
            })
        }
        "createEntry" => {
            let group = string_arg(0, "groupUuid must be a string")?;
            let input_value: Value = args.get(1)?;
            let input = parse_entry_input(ctx, &input_value)?;
            with_vault_mut(ctx, handle, |vault| {
                Ok(json::ok_entry_info(&vault.create_entry(&group, &input)?))
            })
        }
        "updateEntry" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let patch_value: Value = args.get(1)?;
            let patch = parse_entry_patch(ctx, &patch_value)?;
            with_vault_mut(ctx, handle, |vault| {
                Ok(json::ok_entry_info(&vault.update_entry(&uuid, &patch)?))
            })
        }
        "setField" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let field_value: Value = args.get(1)?;
            let mut key = String::new();
            let mut value = String::new();
            let mut protected = false;
            visit_object(
                ctx,
                &field_value,
                "field must be a plain object",
                |ctx, name, item| {
                    match name {
                        "key" => key = read_string(ctx, item, "field.key must be a string")?,
                        "value" => value = read_string(ctx, item, "field.value must be a string")?,
                        "protected" => {
                            protected = read_bool(ctx, item, "field.protected must be a boolean")?;
                        }
                        _ => return Err(type_error(ctx, "unknown field key")),
                    }
                    Ok(())
                },
            )?;
            with_vault_mut(ctx, handle, |vault| {
                vault.set_field(&uuid, &key, &value, protected)?;
                Ok(json::ok_unit())
            })
        }
        "removeField" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let key = string_arg(1, "key must be a string")?;
            with_vault_mut(ctx, handle, |vault| {
                vault.remove_field(&uuid, &key)?;
                Ok(json::ok_unit())
            })
        }
        "setAttachment" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let name = string_arg(1, "name must be a string")?;
            let data_value: Value = args.get(2)?;
            let data = read_bytes(ctx, &data_value, "data must be a Uint8Array")?;
            let mut protected = true;
            if length >= 4 {
                let options: Value = args.get(3)?;
                if !options.is_undefined() {
                    visit_object(
                        ctx,
                        &options,
                        "options must be a plain object",
                        |ctx, key, item| {
                            match key {
                                "protected" => {
                                    protected = read_bool(
                                        ctx,
                                        item,
                                        "options.protected must be a boolean",
                                    )?;
                                }
                                _ => return Err(type_error(ctx, "unknown option key")),
                            }
                            Ok(())
                        },
                    )?;
                }
            }
            with_vault_mut(ctx, handle, |vault| {
                vault.set_attachment(&uuid, &name, data, protected)?;
                Ok(json::ok_unit())
            })
        }
        "removeAttachment" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let name = string_arg(1, "name must be a string")?;
            with_vault_mut(ctx, handle, |vault| {
                vault.remove_attachment(&uuid, &name)?;
                Ok(json::ok_unit())
            })
        }
        "revealPassword" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            with_vault(ctx, handle, |vault| {
                let revealed = zeroize::Zeroizing::new(vault.reveal_password(&uuid)?);
                Ok(json::ok_string(&revealed))
            })
        }
        "revealField" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let key = string_arg(1, "key must be a string")?;
            with_vault(ctx, handle, |vault| {
                let revealed = zeroize::Zeroizing::new(vault.reveal_field(&uuid, &key)?);
                Ok(json::ok_string(&revealed))
            })
        }
        "history" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            with_vault(ctx, handle, |vault| Ok(vault.history_json(&uuid)?))
        }
        "restoreHistory" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let index_value: Value = args.get(1)?;
            let index =
                usize::try_from(read_u64(ctx, &index_value, "index must be a safe integer")?)
                    .map_err(|_| type_error(ctx, "index must be a safe integer"))?;
            with_vault_mut(ctx, handle, |vault| {
                Ok(json::ok_entry_info(&vault.restore_history(&uuid, index)?))
            })
        }
        "totp" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let timestamp = if length >= 2 {
                let value: Value = args.get(1)?;
                if value.is_undefined() {
                    now_seconds()
                } else {
                    read_u64(ctx, &value, "timestamp must be a safe integer")?
                }
            } else {
                now_seconds()
            };
            with_vault(ctx, handle, |vault| {
                let code = zeroize::Zeroizing::new(vault.totp(&uuid, timestamp)?);
                Ok(json::ok_string(&code))
            })
        }
        "setOtp" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let uri_value: Value = args.get(1).map_err(Boundary::Js)?;
            let otp_uri = read_secret_string(ctx, &uri_value, "uri must be a string")?;
            with_vault_mut(ctx, handle, |vault| {
                vault.set_otp(&uuid, otp_uri.as_str())?;
                Ok(json::ok_unit())
            })
        }
        "setOtpParams" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let params_value: Value = args.get(1)?;
            set_otp_params(ctx, handle, &uuid, &params_value)?;
            Ok(json::ok_unit())
        }
        "clearOtp" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            with_vault_mut(ctx, handle, |vault| {
                Ok(json::ok_bool(vault.clear_otp(&uuid)?))
            })
        }
        "move" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let parent = string_arg(1, "newParentUuid must be a string")?;
            with_vault_mut(ctx, handle, |vault| {
                vault.move_node(&uuid, &parent)?;
                Ok(json::ok_unit())
            })
        }
        "deleteEntry" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let options_value: Value = if length >= 2 {
                args.get(1)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let options = parse_delete(ctx, &options_value)?;
            with_vault_mut(ctx, handle, |vault| {
                vault.delete_entry(&uuid, options)?;
                Ok(json::ok_unit())
            })
        }
        "deleteGroup" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let options_value: Value = if length >= 2 {
                args.get(1)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let options = parse_delete(ctx, &options_value)?;
            with_vault_mut(ctx, handle, |vault| {
                vault.delete_group(&uuid, options)?;
                Ok(json::ok_unit())
            })
        }
        "emptyRecycleBin" => with_vault_mut(ctx, handle, |vault| {
            Ok(json::ok(&vault.empty_recycle_bin()?.to_string()))
        }),
        "merge" => {
            let other_value: Value = args.get(0)?;
            let other = read_u64(ctx, &other_value, "other must be a Database")?;
            let strategy_value: Value = args.get(1)?;
            let strategy = read_string(ctx, &strategy_value, "strategy must be a string")?;
            let strategy = match strategy.as_str() {
                "keep-target" => MergeStrategyOption::KeepTarget,
                "prefer-source" => MergeStrategyOption::PreferSource,
                "newest" => MergeStrategyOption::Newest,
                _ => {
                    return Err(type_error(
                        ctx,
                        "strategy must be keep-target, prefer-source, or newest",
                    ));
                }
            };
            if other == handle {
                return Ok(json::ok_unit());
            }
            let snapshot = with_vault(ctx, other, |source| Ok(source.snapshot()))?;
            with_vault_mut(ctx, handle, |vault| {
                vault.merge(&snapshot, strategy)?;
                Ok(json::ok_unit())
            })
        }
        _ => Err(type_error(ctx, "unknown KDBX method")),
    }
}

fn set_otp_params<'js>(ctx: &Ctx<'js>, handle: u64, uuid: &str, value: &Value<'js>) -> KResult<()> {
    let mut account = String::new();
    let mut issuer: Option<String> = None;
    let mut parsed = ParsedTotp {
        secret: SecretInput::Base32(String::new()),
        algorithm: OtpAlgorithmOption::Sha1,
        digits: OtpDigitsOption::Six,
        period: 30,
        encoder: OtpEncoderOption::Standard,
    };
    let mut counter: Option<u64> = None;
    let mut seen_secret = false;
    visit_object(
        ctx,
        value,
        "params must be a plain object",
        |ctx, key, field| {
            match key {
                "secret" => {
                    parsed.secret = parse_secret(ctx, field)?;
                    seen_secret = true;
                }
                "algorithm" => parsed.algorithm = parse_otp_algorithm(ctx, field)?,
                "digits" => parsed.digits = parse_otp_digits(ctx, field)?,
                "period" => {
                    parsed.period = read_u64(ctx, field, "period must be a positive integer")?
                }
                "encoder" => parsed.encoder = parse_otp_encoder(ctx, field)?,
                "counter" => {
                    counter = Some(read_u64(ctx, field, "counter must be a safe integer")?)
                }
                "account" => account = read_string(ctx, field, "account must be a string")?,
                "issuer" => {
                    if field.is_null() {
                        issuer = None;
                    } else {
                        issuer = Some(read_string(ctx, field, "issuer must be a string")?);
                    }
                }
                _ => return Err(type_error(ctx, "unknown params key")),
            }
            Ok(())
        },
    )?;
    if !seen_secret {
        return Err(type_error(ctx, "params.secret is required"));
    }
    let secret = zeroize::Zeroizing::new(match &parsed.secret {
        SecretInput::Base32(text) => text.clone(),
        SecretInput::Bytes(bytes) => keepass::encode_base32(bytes),
    });
    let digits = match parsed.digits {
        OtpDigitsOption::Five => keepass::CrateOtpDigits::Five,
        OtpDigitsOption::Six => keepass::CrateOtpDigits::Six,
        OtpDigitsOption::Eight => keepass::CrateOtpDigits::Eight,
    };
    let algorithm = match parsed.algorithm {
        OtpAlgorithmOption::Sha1 => keepass::CrateOtpAlgorithm::Sha1,
        OtpAlgorithmOption::Sha256 => keepass::CrateOtpAlgorithm::Sha256,
        OtpAlgorithmOption::Sha512 => keepass::CrateOtpAlgorithm::Sha512,
    };
    let encoder = match parsed.encoder {
        OtpEncoderOption::Standard => keepass::CrateOtpEncoder::Standard,
        OtpEncoderOption::Steam => keepass::CrateOtpEncoder::Steam,
    };
    let kind = if counter.is_some() {
        keepass::CrateOtpKind::Hotp
    } else {
        keepass::CrateOtpKind::Totp
    };
    let params = keepass::otp_uri_params(
        kind,
        &account,
        issuer.as_deref(),
        &secret,
        algorithm,
        digits,
        counter,
        Some(parsed.period),
        encoder,
    );
    with_vault_mut(ctx, handle, |vault| {
        vault.set_otp_params(uuid, params)?;
        Ok(())
    })
}

fn finish<'js>(ctx: &Ctx<'js>, result: KResult<String>) -> Result<Value<'js>> {
    match result {
        Ok(text) => {
            let secret_json = zeroize::Zeroizing::new(text);
            let value = JsString::from_str(ctx.clone(), secret_json.as_str())?.into_value();
            drop(secret_json);
            Ok(value)
        }
        Err(Boundary::Js(error)) => Err(error),
        Err(Boundary::Keepass(error)) => {
            Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value())
        }
        Err(Boundary::Internal) => Ok(JsString::from_str(
            ctx.clone(),
            &json::error(&KeePassError::internal()),
        )?
        .into_value()),
    }
}

// ---------------------------------------------------------------------------
// Host functions
// ---------------------------------------------------------------------------

fn host_call<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let result = (|| -> KResult<String> {
        let handle_value = args
            .0
            .first()
            .ok_or_else(|| type_error(&ctx, "handle is required"))?;
        let handle = read_u64(&ctx, handle_value, "handle must be a safe integer")?;
        let method_value = args
            .0
            .get(1)
            .ok_or_else(|| type_error(&ctx, "method is required"))?;
        let method = read_string(&ctx, method_value, "method must be a string")?;
        let args_value = args
            .0
            .get(2)
            .ok_or_else(|| type_error(&ctx, "args must be an array"))?;
        let array = Array::from_value(args_value.clone())
            .map_err(|_| type_error(&ctx, "args must be an array"))?;
        if handle == 0 {
            module_call(&ctx, &method, &array)
        } else {
            method_call(&ctx, handle, &method, &array)
        }
    })();
    finish(&ctx, result)
}

fn host_reveal_attachment<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let result = (|| -> KResult<(u64, String, String)> {
        let handle = read_u64(
            &ctx,
            args.0
                .first()
                .ok_or_else(|| type_error(&ctx, "handle is required"))?,
            "handle must be a safe integer",
        )?;
        let uuid = read_string(
            &ctx,
            args.0
                .get(1)
                .ok_or_else(|| type_error(&ctx, "uuid is required"))?,
            "uuid must be a string",
        )?;
        let name = read_string(
            &ctx,
            args.0
                .get(2)
                .ok_or_else(|| type_error(&ctx, "name is required"))?,
            "name must be a string",
        )?;
        Ok((handle, uuid, name))
    })();
    let (handle, uuid, name) = match result {
        Ok(value) => value,
        Err(Boundary::Js(error)) => return Err(error),
        Err(Boundary::Keepass(error)) => {
            return Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value());
        }
        Err(Boundary::Internal) => {
            return Ok(
                JsString::from_str(ctx.clone(), &json::error(&KeePassError::internal()))?
                    .into_value(),
            );
        }
    };
    match with_vault(&ctx, handle, |vault| {
        Ok(vault.reveal_attachment(&uuid, &name)?)
    }) {
        Ok(bytes) => ok_bytes(&ctx, bytes),
        Err(Boundary::Js(error)) => Err(error),
        Err(Boundary::Keepass(error)) => {
            Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value())
        }
        Err(Boundary::Internal) => Ok(JsString::from_str(
            ctx.clone(),
            &json::error(&KeePassError::internal()),
        )?
        .into_value()),
    }
}

fn ok_bytes<'js>(ctx: &Ctx<'js>, bytes: Vec<u8>) -> Result<Value<'js>> {
    let object = new_null_proto_object(ctx)?;
    define_own_prop(ctx, &object, "ok", true)?;
    define_own_prop(
        ctx,
        &object,
        "value",
        TypedArray::<u8>::new(ctx.clone(), bytes)?,
    )?;
    Ok(object.into_value())
}

fn parse_save_args<'js>(
    ctx: &Ctx<'js>,
    handle: &Value<'js>,
    credentials: &Value<'js>,
    options: &Value<'js>,
    allow_key_path: bool,
) -> KResult<(u64, CredentialInput, SaveOptions)> {
    let handle = read_u64(ctx, handle, "handle must be a safe integer")?;
    let input = parse_credentials(ctx, credentials, allow_key_path)?;
    let options = parse_save_options(ctx, options)?;
    Ok((handle, input, options))
}

fn host_save_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let result = (|| -> KResult<Vec<u8>> {
        let (handle, input, options) = parse_save_args(
            &ctx,
            args.0
                .first()
                .ok_or_else(|| type_error(&ctx, "handle is required"))?,
            args.0
                .get(1)
                .ok_or_else(|| type_error(&ctx, "credentials are required"))?,
            args.0
                .get(2)
                .ok_or_else(|| type_error(&ctx, "options are required"))?,
            false,
        )?;
        let mut credentials = keepass::build_credentials(&input)?;
        with_vault_mut(&ctx, handle, |vault| {
            Ok(vault.save(&mut credentials, &options)?)
        })
    })();
    finish_bytes(&ctx, result)
}

fn finish_bytes<'js>(ctx: &Ctx<'js>, result: KResult<Vec<u8>>) -> Result<Value<'js>> {
    match result {
        Ok(bytes) => ok_bytes(ctx, bytes),
        Err(Boundary::Js(error)) => Err(error),
        Err(Boundary::Keepass(error)) => {
            Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value())
        }
        Err(Boundary::Internal) => Ok(JsString::from_str(
            ctx.clone(),
            &json::error(&KeePassError::internal()),
        )?
        .into_value()),
    }
}

fn virtual_fs_refusal<'js>(ctx: &Ctx<'js>) -> Option<Result<Value<'js>>> {
    if ctx
        .userdata::<super::vael::VaelState>()
        .is_some_and(|state| state.in_virtual_fs)
    {
        return Some(
            JsString::from_str(
                ctx.clone(),
                &json::error(&KeePassError::new(
                    keepass::KeePassErrorCode::Unsupported,
                    "KDBX file helpers are unavailable in virtual-fs mode",
                )),
            )
            .map(Value::from),
        );
    }
    None
}

fn host_save_file_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if let Some(result) = virtual_fs_refusal(&ctx) {
        return result;
    }
    let result = (|| -> KResult<String> {
        let (handle, input, options) = parse_save_args(
            &ctx,
            args.0
                .first()
                .ok_or_else(|| type_error(&ctx, "handle is required"))?,
            args.0
                .get(2)
                .ok_or_else(|| type_error(&ctx, "credentials are required"))?,
            args.0
                .get(3)
                .ok_or_else(|| type_error(&ctx, "options are required"))?,
            true,
        )?;
        let path = read_string(
            &ctx,
            args.0
                .get(1)
                .ok_or_else(|| type_error(&ctx, "path is required"))?,
            "path must be a string",
        )?;
        let mut credentials = keepass::build_credentials(&input)?;
        let bytes = with_vault_mut(&ctx, handle, |vault| {
            Ok(vault.save(&mut credentials, &options)?)
        })?;
        keepass::file::write_vault(&path, &bytes)?;
        Ok(json::ok_unit())
    })();
    finish(&ctx, result)
}

// Async helpers -------------------------------------------------------------

fn spawn_keepass_op<'js, T: Send + 'static>(
    ctx: &Ctx<'js>,
    work: impl FnOnce() -> std::result::Result<T, Boundary> + Send + 'static,
    to_js: impl for<'a> FnOnce(&Ctx<'a>, T) -> Result<Value<'a>> + Send + 'static,
) -> Result<Value<'js>> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (work, to_js);
        return Err(Exception::throw_type(
            ctx,
            "async KDBX is unavailable on wasm32",
        ));
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let mut reactor = state.reactor.borrow_mut();
        let completions = reactor.completions_handle();
        let (op_id, promise) = reactor.create_promise(
            ctx,
            false,
            Some(crate::reactor::CancelHandle::Flag(Arc::clone(&cancel))),
        )?;
        let job = Box::new(move || {
            if cancel_worker.load(Ordering::Acquire) {
                return;
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                .unwrap_or_else(|_| Err(Boundary::Keepass(KeePassError::internal())));
            completions.push_resolve(
                op_id,
                Box::new(move |ctx| {
                    let value = match result {
                        Ok(value) => to_js(ctx, value)?,
                        Err(Boundary::Js(error)) => return Err(error),
                        Err(Boundary::Keepass(error)) => {
                            JsString::from_str(ctx.clone(), &json::error(&error))?.into_value()
                        }
                        Err(Boundary::Internal) => JsString::from_str(
                            ctx.clone(),
                            &json::error(&KeePassError::internal()),
                        )?
                        .into_value(),
                    };
                    Ok(crate::reactor::JsOutcome::Resolve(value))
                }),
            );
        });
        if let Err(error) = reactor.spawn_worker(job) {
            let _ = reactor.cancel_op(op_id);
            let message = match error {
                crate::reactor::WorkerDispatchError::QueueFull => "worker pool queue is full",
                crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
            };
            let object = new_null_proto_object(ctx)?;
            define_own_prop(ctx, &object, "ok", false)?;
            define_own_prop(ctx, &object, "name", "KeePassError")?;
            define_own_prop(ctx, &object, "code", "VAEL_KEEPASS_INTERNAL")?;
            define_own_prop(ctx, &object, "message", message)?;
            let (promise, resolve, _) = rquickjs::Promise::new(ctx)?;
            let _ = resolve.call::<_, Value<'js>>((object.into_value(),))?;
            return Ok(promise.into_value());
        }
        Ok(promise.into_value())
    }
}

fn host_open<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let bytes = match read_bytes(
        &ctx,
        args.0
            .first()
            .ok_or_else(|| Exception::throw_type(&ctx, "bytes are required"))?,
        "bytes must be a Uint8Array",
    ) {
        Ok(bytes) => bytes,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let input = match parse_credentials(
        &ctx,
        args.0
            .get(1)
            .ok_or_else(|| Exception::throw_type(&ctx, "credentials are required"))?,
        false,
    ) {
        Ok(input) => input,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let options_value = args
        .0
        .get(2)
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let limits = match parse_limits(&ctx, &options_value) {
        Ok(limits) => limits,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    spawn_keepass_op(
        &ctx,
        move || {
            let mut credentials = keepass::build_credentials(&input)?;
            Ok(Vault::open(&bytes, &mut credentials, limits)?)
        },
        |ctx, vault| {
            let id = match insert_vault(ctx, vault) {
                Ok(id) => id,
                Err(Boundary::Js(error)) => return Err(error),
                Err(_) => return Ok(JsString::from_str(ctx.clone(), "{\"ok\":false,\"code\":\"VAEL_KEEPASS_INTERNAL\",\"message\":\"KDBX operation failed\"}")?.into_value()),
            };
            Ok(JsString::from_str(ctx.clone(), &json::ok(&id.to_string()))?.into_value())
        },
    )
}

fn host_open_file<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if let Some(result) = virtual_fs_refusal(&ctx) {
        return result;
    }
    let path = match read_string(
        &ctx,
        args.0
            .first()
            .ok_or_else(|| Exception::throw_type(&ctx, "path is required"))?,
        "path must be a string",
    ) {
        Ok(path) => path,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let input = match parse_credentials(
        &ctx,
        args.0
            .get(1)
            .ok_or_else(|| Exception::throw_type(&ctx, "credentials are required"))?,
        true,
    ) {
        Ok(input) => input,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let options_value = args
        .0
        .get(2)
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let limits = match parse_limits(&ctx, &options_value) {
        Ok(limits) => limits,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    spawn_keepass_op(
        &ctx,
        move || {
            let bytes = keepass::file::read_vault(&path, limits.read.max_input_bytes)?;
            let mut credentials = keepass::build_credentials(&input)?;
            Ok(Vault::open(&bytes, &mut credentials, limits)?)
        },
        |ctx, vault| {
            let id = match insert_vault(ctx, vault) {
                Ok(id) => id,
                Err(Boundary::Js(error)) => return Err(error),
                Err(_) => return Ok(JsString::from_str(ctx.clone(), "{\"ok\":false,\"code\":\"VAEL_KEEPASS_INTERNAL\",\"message\":\"KDBX operation failed\"}")?.into_value()),
            };
            Ok(JsString::from_str(ctx.clone(), &json::ok(&id.to_string()))?.into_value())
        },
    )
}

fn host_save<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let (handle, input, options) = match parse_save_args(
        &ctx,
        args.0
            .first()
            .ok_or_else(|| Exception::throw_type(&ctx, "handle is required"))?,
        args.0
            .get(1)
            .ok_or_else(|| Exception::throw_type(&ctx, "credentials are required"))?,
        args.0
            .get(2)
            .ok_or_else(|| Exception::throw_type(&ctx, "options are required"))?,
        false,
    ) {
        Ok(parts) => parts,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let permit = match acquire_save_permit(&ctx, handle) {
        Ok(permit) => permit,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let snapshot = match with_vault_mut(&ctx, handle, |vault| {
        // Compact the live pool under the handle lock before cloning.
        vault.prepare_snapshot()?;
        Ok(vault.snapshot())
    }) {
        Ok(snapshot) => snapshot,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    spawn_keepass_op(
        &ctx,
        move || {
            let _permit = permit;
            let mut snapshot = snapshot;
            let mut credentials = keepass::build_credentials(&input)?;
            let outcome = snapshot.save_with_result(&mut credentials, &options)?;
            Ok(outcome.into_saved())
        },
        move |ctx, (bytes, write_options, version, rounds, compression)| {
            let _ = with_vault_mut(ctx, handle, |vault| {
                if let Some(write_options) = write_options {
                    vault.store_write_options(write_options);
                }
                vault.store_saved_format(version, rounds, compression);
                Ok(())
            });
            ok_bytes(ctx, bytes)
        },
    )
}

fn host_save_file<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if let Some(result) = virtual_fs_refusal(&ctx) {
        return result;
    }
    let (handle, input, options) = match parse_save_args(
        &ctx,
        args.0
            .first()
            .ok_or_else(|| Exception::throw_type(&ctx, "handle is required"))?,
        args.0
            .get(2)
            .ok_or_else(|| Exception::throw_type(&ctx, "credentials are required"))?,
        args.0
            .get(3)
            .ok_or_else(|| Exception::throw_type(&ctx, "options are required"))?,
        true,
    ) {
        Ok(parts) => parts,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let path = match read_string(
        &ctx,
        args.0
            .get(1)
            .ok_or_else(|| Exception::throw_type(&ctx, "path is required"))?,
        "path must be a string",
    ) {
        Ok(path) => path,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let permit = match acquire_save_permit(&ctx, handle) {
        Ok(permit) => permit,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let snapshot = match with_vault_mut(&ctx, handle, |vault| {
        vault.prepare_snapshot()?;
        Ok(vault.snapshot())
    }) {
        Ok(snapshot) => snapshot,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    spawn_keepass_op(
        &ctx,
        move || {
            let _permit = permit;
            let mut snapshot = snapshot;
            let mut credentials = keepass::build_credentials(&input)?;
            let outcome = snapshot.save_with_result(&mut credentials, &options)?;
            let saved = outcome.into_saved();
            keepass::file::write_vault(&path, &saved.0)?;
            Ok((saved.1, saved.2, saved.3, saved.4))
        },
        move |ctx, (write_options, version, rounds, compression)| {
            let _ = with_vault_mut(ctx, handle, |vault| {
                if let Some(write_options) = write_options {
                    vault.store_write_options(write_options);
                }
                vault.store_saved_format(version, rounds, compression);
                Ok(())
            });
            Ok(JsString::from_str(ctx.clone(), &json::ok_unit())?.into_value())
        },
    )
}

/// Creates the frozen public registry object for `vael:keepass`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(factory_source())?;
    let host = new_null_proto_object(ctx)?;
    define_own_method(
        ctx,
        &host,
        "call",
        Function::new(ctx.clone(), host_call)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "saveSync",
        Function::new(ctx.clone(), host_save_sync)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "saveFileSync",
        Function::new(ctx.clone(), host_save_file_sync)?,
        4,
    )?;
    define_own_method(
        ctx,
        &host,
        "revealAttachment",
        Function::new(ctx.clone(), host_reveal_attachment)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "open",
        Function::new(ctx.clone(), host_open)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "openFile",
        Function::new(ctx.clone(), host_open_file)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "save",
        Function::new(ctx.clone(), host_save)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "saveFile",
        Function::new(ctx.clone(), host_save_file)?,
        4,
    )?;
    let boot = super::vael::captured_boot_intrinsics(ctx)?;
    define_own_prop(
        ctx,
        &host,
        "jsonParse",
        boot.get::<_, Value<'js>>("jsonParse")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "jsonStringify",
        boot.get::<_, Value<'js>>("jsonStringify")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "objectFreeze",
        boot.get::<_, Value<'js>>("objectFreeze")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "objectDefineProperty",
        boot.get::<_, Value<'js>>("objectDefineProperty")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "objectCreate",
        boot.get::<_, Value<'js>>("objectCreate")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "WeakMap",
        boot.get::<_, Value<'js>>("makeWeakMap")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "weakMapGet",
        boot.get::<_, Value<'js>>("weakMapGet")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "weakMapSet",
        boot.get::<_, Value<'js>>("weakMapSet")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "weakMapDelete",
        boot.get::<_, Value<'js>>("weakMapDelete")?,
    )?;
    define_own_prop(ctx, &host, "Promise", boot.get::<_, Value<'js>>("Promise")?)?;
    define_own_prop(
        ctx,
        &host,
        "promiseThen",
        boot.get::<_, Value<'js>>("promiseThen")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "symbolToStringTag",
        boot.get::<_, Value<'js>>("symbolToStringTag")?,
    )?;
    define_own_prop(ctx, &host, "makeError", boot.get::<_, Value<'js>>("Error")?)?;
    define_own_prop(
        ctx,
        &host,
        "makeTypeError",
        boot.get::<_, Value<'js>>("TypeError")?,
    )?;
    if let Ok(fr) = boot.get::<_, Value<'js>>("FinalizationRegistry") {
        define_own_prop(ctx, &host, "FinalizationRegistry", fr)?;
    }
    if let Ok(function_call) = boot.get::<_, Value<'js>>("functionCall") {
        define_own_prop(ctx, &host, "functionCall", function_call)?;
    }
    if let Ok(register) = boot.get::<_, Value<'js>>("registryRegister") {
        define_own_prop(ctx, &host, "registryRegister", register)?;
    }
    if let Ok(unregister) = boot.get::<_, Value<'js>>("registryUnregister") {
        define_own_prop(ctx, &host, "registryUnregister", unregister)?;
    }
    if let Ok(dispose) = boot.get::<_, Value<'js>>("symbolDispose") {
        define_own_prop(ctx, &host, "symbolDispose", dispose)?;
    }
    freeze_native(ctx, &host)?;
    let object: Object<'js> = factory.call((host,))?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

/// The native QuickJS module served for `vael:keepass`.
pub(super) struct KeepassModule;

impl ModuleDef for KeepassModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, SPECIFIER, EXPORTS, false)
    }
}
