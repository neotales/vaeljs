//! FFI type names, signatures, and values shared by both runtimes.

use libffi::middle::Type;

use crate::error::{FfiError, Result};

/// Whether plain C `char` is unsigned on this target.
///
/// The AAPCS64 ABI (Linux/Android/FreeBSD AArch64, ARM, RISC-V) defines
/// `char` as unsigned; x86-64 SysV, Windows, and macOS define it as
/// signed. `char` arguments, returns, reads, and callback marshaling
/// follow this (NFFI-05).
pub const CHAR_UNSIGNED: bool = cfg!(all(
    any(
        target_os = "linux",
        target_os = "android",
        target_os = "freebsd"
    ),
    any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "riscv32",
        target_arch = "riscv64"
    )
));

/// One C ABI type accepted by `node:ffi`.
///
/// The canonical names are the 20 values exposed by the frozen `types` object
/// in the JavaScript facade. [`Self::from_name`] additionally accepts Node's
/// short aliases (`i8`, `u64`, `ptr`, `str`, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FfiType {
    /// C `void` (return position only).
    Void,
    /// Any pointer.
    Pointer,
    /// `Buffer`/typed-array argument; passed as a pointer.
    Buffer,
    /// `ArrayBuffer` argument; passed as a pointer.
    ArrayBuffer,
    /// Callback function pointer.
    Function,
    /// C `_Bool`/`bool` (one byte).
    Bool,
    /// C `char` (signedness is platform-defined; see [`CHAR_UNSIGNED`]).
    Char,
    /// NUL-terminated UTF-8 string argument.
    String,
    /// C `float` (canonical `float`).
    Float,
    /// C `double` (canonical `double`).
    Double,
    /// Signed 8-bit integer.
    Int8,
    /// Unsigned 8-bit integer.
    Uint8,
    /// Signed 16-bit integer.
    Int16,
    /// Unsigned 16-bit integer.
    Uint16,
    /// Signed 32-bit integer.
    Int32,
    /// Unsigned 32-bit integer.
    Uint32,
    /// Signed 64-bit integer.
    Int64,
    /// Unsigned 64-bit integer.
    Uint64,
    /// IEEE-754 binary32 (alias of [`Self::Float`]).
    Float32,
    /// IEEE-754 binary64 (alias of [`Self::Double`]).
    Float64,
}

impl FfiType {
    /// All canonical types in the order used by `types` in the JS facade.
    pub const ALL: &'static [Self] = &[
        Self::Void,
        Self::Pointer,
        Self::Buffer,
        Self::ArrayBuffer,
        Self::Function,
        Self::Bool,
        Self::Char,
        Self::String,
        Self::Float,
        Self::Double,
        Self::Int8,
        Self::Uint8,
        Self::Int16,
        Self::Uint16,
        Self::Int32,
        Self::Uint32,
        Self::Int64,
        Self::Uint64,
        Self::Float32,
        Self::Float64,
    ];

    /// Parses a canonical or short type name.
    ///
    /// # Errors
    ///
    /// Returns [`FfiError::InvalidArgValue`] for an unknown name.
    pub fn from_name(name: &str) -> Result<Self> {
        Ok(match name {
            "void" => Self::Void,
            "pointer" | "ptr" => Self::Pointer,
            "buffer" => Self::Buffer,
            "arraybuffer" => Self::ArrayBuffer,
            "function" => Self::Function,
            "bool" => Self::Bool,
            "char" => Self::Char,
            "string" | "str" => Self::String,
            "float" | "f32" => Self::Float,
            "double" | "f64" => Self::Double,
            "float32" => Self::Float32,
            "float64" => Self::Float64,
            "int8" | "i8" => Self::Int8,
            "uint8" | "u8" => Self::Uint8,
            "int16" | "i16" => Self::Int16,
            "uint16" | "u16" => Self::Uint16,
            "int32" | "i32" => Self::Int32,
            "uint32" | "u32" => Self::Uint32,
            "int64" | "i64" => Self::Int64,
            "uint64" | "u64" => Self::Uint64,
            _ => {
                return Err(FfiError::InvalidArgValue(format!(
                    "Unsupported FFI type: {name}"
                )));
            }
        })
    }

    /// Returns the canonical JavaScript name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Void => "void",
            Self::Pointer => "pointer",
            Self::Buffer => "buffer",
            Self::ArrayBuffer => "arraybuffer",
            Self::Function => "function",
            Self::Bool => "bool",
            Self::Char => "char",
            Self::String => "string",
            Self::Float => "float",
            Self::Double => "double",
            Self::Int8 => "int8",
            Self::Uint8 => "uint8",
            Self::Int16 => "int16",
            Self::Uint16 => "uint16",
            Self::Int32 => "int32",
            Self::Uint32 => "uint32",
            Self::Int64 => "int64",
            Self::Uint64 => "uint64",
            Self::Float32 => "float32",
            Self::Float64 => "float64",
        }
    }

    /// Returns whether the type is represented as a pointer on the C ABI.
    #[must_use]
    pub const fn is_pointer_like(self) -> bool {
        matches!(
            self,
            Self::Pointer | Self::Buffer | Self::ArrayBuffer | Self::Function | Self::String
        )
    }

    /// Returns whether the type is a signed integer.
    #[must_use]
    pub const fn is_signed_int(self) -> bool {
        if matches!(self, Self::Char) {
            return !CHAR_UNSIGNED;
        }
        matches!(self, Self::Int8 | Self::Int16 | Self::Int32 | Self::Int64)
    }

    /// Returns whether the type is an unsigned integer.
    #[must_use]
    pub const fn is_unsigned_int(self) -> bool {
        if matches!(self, Self::Char) {
            return CHAR_UNSIGNED;
        }
        matches!(
            self,
            Self::Bool | Self::Uint8 | Self::Uint16 | Self::Uint32 | Self::Uint64
        )
    }

    /// Returns whether the type is a floating-point type.
    #[must_use]
    pub const fn is_float(self) -> bool {
        matches!(
            self,
            Self::Float | Self::Float32 | Self::Double | Self::Float64
        )
    }

    /// Returns whether the type is a 64-bit integer (JS `bigint`).
    #[must_use]
    pub const fn is_64_bit(self) -> bool {
        matches!(self, Self::Int64 | Self::Uint64)
    }

    /// Maps this type onto a libffi middle-layer [`Type`].
    #[must_use]
    pub fn as_ffi_type(self) -> Type {
        match self {
            Self::Void => Type::void(),
            Self::Pointer | Self::Buffer | Self::ArrayBuffer | Self::Function | Self::String => {
                Type::pointer()
            }
            Self::Bool => Type::u8(),
            Self::Char => {
                if CHAR_UNSIGNED {
                    Type::u8()
                } else {
                    Type::i8()
                }
            }
            Self::Float | Self::Float32 => Type::f32(),
            Self::Double | Self::Float64 => Type::f64(),
            Self::Int8 => Type::i8(),
            Self::Uint8 => Type::u8(),
            Self::Int16 => Type::i16(),
            Self::Uint16 => Type::u16(),
            Self::Int32 => Type::i32(),
            Self::Uint32 => Type::u32(),
            Self::Int64 => Type::i64(),
            Self::Uint64 => Type::u64(),
        }
    }
}

/// A parsed `FfiSignature`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FfiSignature {
    /// Argument types in order. `void` is not allowed here.
    pub arguments: Vec<FfiType>,
    /// Return type; defaults to [`FfiType::Void`] when the JavaScript
    /// signature omits `return`.
    pub return_type: FfiType,
}

impl FfiSignature {
    /// Builds a signature from JavaScript type names.
    ///
    /// # Errors
    ///
    /// Returns an invalid-argument error for an unknown type name, a `void`
    /// argument, or more than [`crate::MAX_CALL_ARGUMENTS`] arguments.
    pub fn from_names(argument_names: &[String], return_name: &str) -> Result<Self> {
        if argument_names.len() > crate::MAX_CALL_ARGUMENTS {
            return Err(FfiError::OutOfRange(format!(
                "FFI function declares more than {} arguments",
                crate::MAX_CALL_ARGUMENTS
            )));
        }
        let mut arguments = Vec::with_capacity(argument_names.len());
        for name in argument_names {
            let ty = FfiType::from_name(name)?;
            if ty == FfiType::Void {
                return Err(FfiError::InvalidArgValue(
                    "A function argument must not be 'void'; use an empty array for no-argument functions"
                        .to_owned(),
                ));
            }
            arguments.push(ty);
        }
        Ok(Self {
            arguments,
            return_type: FfiType::from_name(return_name)?,
        })
    }

    /// Returns the libffi argument types in declaration order.
    #[must_use]
    pub fn ffi_argument_types(&self) -> Vec<Type> {
        self.arguments.iter().map(|ty| ty.as_ffi_type()).collect()
    }

    /// Returns the libffi return type.
    #[must_use]
    pub fn ffi_return_type(&self) -> Type {
        self.return_type.as_ffi_type()
    }
}

/// A value returned to the JavaScript caller.
///
/// The declared [`FfiType`] decides whether the engine exposes an `i64`/`u64`
/// as a `bigint` or a small integer as a `number`. Pointer-like returns
/// (including `string`, `buffer`, `arraybuffer`, and `function`) are
/// represented as [`Self::Pointer`], matching Node v26.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FfiValue {
    /// No return value.
    Void,
    /// A non-null pointer.
    Pointer(u64),
    /// Signed integer value.
    I64(i64),
    /// Unsigned integer value.
    U64(u64),
    /// Floating-point value.
    F64(f64),
    /// Boolean value. The JS facade exposes Node's `0`/`1` number encoding.
    Bool(bool),
}

/// One already-validated JavaScript argument ready for the C ABI.
#[derive(Debug, Clone, PartialEq)]
pub enum FfiArg {
    /// Signed integer argument.
    I64(i64),
    /// Unsigned integer argument.
    U64(u64),
    /// 32-bit floating-point argument.
    F32(f32),
    /// 64-bit floating-point argument.
    F64(f64),
    /// Boolean argument.
    Bool(bool),
    /// Pointer argument (including `buffer`, `arraybuffer`, and `function`).
    Pointer(u64),
    /// NUL-terminated string argument (allocated for the call duration).
    String(String),
}

impl FfiArg {
    /// Returns the pointer value for pointer-like arguments.
    #[must_use]
    pub const fn as_pointer(&self) -> Option<u64> {
        match self {
            Self::Pointer(value) => Some(*value),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_signedness_is_consistent_between_views() {
        // L2: `is_unsigned_int(Char)` must mirror `CHAR_UNSIGNED`,
        // exactly complementary to `is_signed_int(Char)`.
        assert_eq!(FfiType::Char.is_unsigned_int(), CHAR_UNSIGNED);
        assert_eq!(FfiType::Char.is_signed_int(), !CHAR_UNSIGNED);
        assert_ne!(
            FfiType::Char.is_signed_int(),
            FfiType::Char.is_unsigned_int()
        );
    }
}
