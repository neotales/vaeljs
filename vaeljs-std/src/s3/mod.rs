//! Engine-neutral synchronous S3 core for `vael:s3`.
//!
//! Pure SigV4 signing over `ureq` with the shared `vael:fetch` SSRF guard,
//! bounded XML parsing, checksums (`WHEN_REQUIRED` by default), smart
//! addressing (virtual-hosted on AWS, path-style on custom endpoints), and
//! multipart uploads with automatic abort cleanup. Zero Tokio.

pub mod client;
pub mod config;
pub mod error;
pub mod sign;
pub mod xml;

pub use client::{
    ChecksumValue, CopyOptions, CopyResult, DeleteErrorEntry, DeleteManyResult, DeleteObjectEntry,
    DeletedEntry, GetBytesResult, GetOptions, ListResult, MAX_STREAM_READ_BYTES, ObjectStat,
    ObjectSummary, PresignOptions, PutOptions, PutResult, S3Client, S3GetStream, S3Writer,
    StatOptions, WrittenPart, client_from_json, dispatch_s3_json, dispatch_s3_json_with_cancel,
    open_stream_from_json, parse_xml_timestamp_ms,
};
pub use config::{
    AddressingStyle, ChecksumAlgorithm, ChecksumPolicy, DEFAULT_MAX_KEYS, DEFAULT_MAX_READ_BYTES,
    DEFAULT_MULTIPART_THRESHOLD_BYTES, DEFAULT_PART_SIZE_BYTES, MAX_PART_COUNT,
    MAX_PART_SIZE_BYTES, MIN_PART_SIZE_BYTES, ResolvedEndpoint, S3Config, address, is_path_style,
    parse_endpoint, validate_bucket, validate_bucket_virtual_hosted, validate_header_name,
    validate_header_value, validate_version_id,
};
pub use error::{S3Error, S3ErrorCode, S3Result};

pub use sign::base64_encode;

/// The canonical `vael:s3` import specifier and module registry key.
pub const MODULE_SPECIFIER: &str = "vael:s3";

/// Shared JS/TS facade source consumed by both engine adapters.
pub const JS_FACADE: &str = include_str!("facade.js");
