//! Bounded, read-only single-executable application (SEA) asset storage.
//!
//! Embedders that inject a single-executable asset bundle build [`SeaAssets`]
//! once and pass it to the runtime through `RuntimeOptions::with_sea_assets`.
//! `node:sea` exposes the injected keys and copies asset bytes into fresh
//! `ArrayBuffer`/`Blob` values so guest mutation can never change the
//! underlying bundle.
//!
//! Assets are validated at insertion time. A bundle is capped at
//! [`MAX_SEA_ASSETS`] entries, each key at [`MAX_SEA_ASSET_KEY_BYTES`] bytes,
//! each asset at [`MAX_SEA_ASSET_BYTES`] bytes, and the whole bundle at
//! [`MAX_SEA_TOTAL_BYTES`] bytes. Empty keys and duplicate keys are rejected.
//!
//! # Read caps
//!
//! An embedder may inject assets up to [`MAX_SEA_ASSET_BYTES`] (128 MiB), but
//! the JavaScript `node:sea` accessors are bounded by the runtime's shared
//! 64 MiB Blob/`TextDecoder` byte limit ([`MAX_SEA_READ_BYTES`]). `getRawAsset()`
//! still copies assets larger than that, while `getAsset(key, encoding)` and
//! `getAssetAsBlob()` throw a `RangeError` (`ERR_OUT_OF_RANGE`) for an asset
//! above 64 MiB, checked against the asset length before any bytes are copied.
//! Node itself has no such cap; this is a documented VaelJS hardening limit.
//!
//! # Embedding only
//!
//! VaelJS SEA is embedder-only: there is no `--experimental-sea-config`
//! flow, no blob trailer writer, and no injection step, so `isSea()` can
//! only become `true` when a Rust embedder injects a bundle through
//! `RuntimeOptions::with_sea_assets`. The shipped `vjs`/`vjs-lite` binaries
//! always report `isSea() === false`.

use std::sync::Arc;

/// Maximum number of assets an embedder may inject.
pub const MAX_SEA_ASSETS: usize = 1024;

/// Maximum length of an asset key in bytes.
pub const MAX_SEA_ASSET_KEY_BYTES: usize = 512;

/// Maximum size of one decoded/`Blob`-read asset in bytes (64 MiB).
///
/// This is the VaelJS hardening bound shared by `getAsset(key, encoding)`
/// and `getAssetAsBlob()` (the JavaScript side reads the same value as
/// `MAX_TO_BYTES`). It is compile-time coupled to the Web `TextDecoder`
/// input cap below so the two documented limits cannot drift apart.
pub const MAX_SEA_READ_BYTES: usize = 64 * 1024 * 1024;

const _: () = assert!(MAX_SEA_READ_BYTES == vaeljs_builtins::web_intrinsics::MAX_TEXT_DECODE_BYTES);

/// Maximum size of one asset in bytes (128 MiB).
///
/// `node:sea`'s `getAsset(key, encoding)` and `getAssetAsBlob()` read through
/// the runtime's 64 MiB Blob/`TextDecoder` budget ([`MAX_SEA_READ_BYTES`]), so an
/// asset between 64 MiB and this limit can only be read with `getRawAsset()`.
pub const MAX_SEA_ASSET_BYTES: usize = 128 * 1024 * 1024;

/// Maximum combined size of every injected asset (256 MiB).
pub const MAX_SEA_TOTAL_BYTES: usize = 256 * 1024 * 1024;

/// Why an asset could not be added to a [`SeaAssets`] bundle.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SeaAssetError {
    /// The asset key was empty.
    #[error("single-executable application asset key must not be empty")]
    EmptyKey,
    /// The asset key exceeded [`MAX_SEA_ASSET_KEY_BYTES`].
    #[error("single-executable application asset key exceeds {MAX_SEA_ASSET_KEY_BYTES} bytes")]
    KeyTooLong,
    /// The bundle already contains the key.
    #[error("single-executable application asset key is duplicated")]
    DuplicateKey,
    /// The bundle already contains [`MAX_SEA_ASSETS`] entries.
    #[error("single-executable application asset count exceeds {MAX_SEA_ASSETS}")]
    TooManyAssets,
    /// One asset exceeded [`MAX_SEA_ASSET_BYTES`].
    #[error("single-executable application asset exceeds {MAX_SEA_ASSET_BYTES} bytes")]
    AssetTooLarge,
    /// The bundle exceeded [`MAX_SEA_TOTAL_BYTES`].
    #[error("single-executable application asset bundle exceeds {MAX_SEA_TOTAL_BYTES} bytes")]
    TotalTooLarge,
}

/// Immutable, bounded asset bundle exposed through `node:sea`.
///
/// Keys keep insertion order, matching `getAssetKeys()` call order. Cloning is
/// cheap: asset bytes are shared through [`Arc`] and never exposed mutably.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeaAssets {
    entries: Vec<(String, Arc<[u8]>)>,
    total_bytes: usize,
}

impl SeaAssets {
    /// Creates an empty bundle.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds one asset, validating every bound enforced by this bundle.
    ///
    /// # Errors
    ///
    /// Returns [`SeaAssetError`] for empty or oversized keys, duplicate keys,
    /// too many assets, or a per-asset/total byte overflow.
    pub fn try_insert(
        &mut self,
        key: impl Into<String>,
        bytes: impl Into<Vec<u8>>,
    ) -> Result<(), SeaAssetError> {
        let key = key.into();
        if key.is_empty() {
            return Err(SeaAssetError::EmptyKey);
        }
        if key.len() > MAX_SEA_ASSET_KEY_BYTES {
            return Err(SeaAssetError::KeyTooLong);
        }
        if self.entries.iter().any(|(existing, _)| existing == &key) {
            return Err(SeaAssetError::DuplicateKey);
        }
        if self.entries.len() >= MAX_SEA_ASSETS {
            return Err(SeaAssetError::TooManyAssets);
        }
        let bytes = bytes.into();
        if bytes.len() > MAX_SEA_ASSET_BYTES {
            return Err(SeaAssetError::AssetTooLarge);
        }
        let total_bytes = self
            .total_bytes
            .checked_add(bytes.len())
            .filter(|total| *total <= MAX_SEA_TOTAL_BYTES)
            .ok_or(SeaAssetError::TotalTooLarge)?;
        self.total_bytes = total_bytes;
        self.entries.push((key, Arc::from(bytes)));
        Ok(())
    }

    /// Builder form of [`SeaAssets::try_insert`].
    ///
    /// # Errors
    ///
    /// Returns the same validation failures as [`SeaAssets::try_insert`].
    pub fn with_asset(
        mut self,
        key: impl Into<String>,
        bytes: impl Into<Vec<u8>>,
    ) -> Result<Self, SeaAssetError> {
        self.try_insert(key, bytes)?;
        Ok(self)
    }

    /// Number of assets in the bundle.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no assets are present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Combined byte length of every asset.
    #[must_use]
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// Asset keys in insertion order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(key, _)| key.as_str())
    }

    /// Returns the read-only bytes for `key`, or `None` when absent.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find_map(|(existing, bytes)| (existing == key).then_some(bytes.as_ref()))
    }

    /// Returns the byte length of `key` without copying its bytes, or `None`
    /// when absent. Hosts expose this so `getAsset(key, encoding)` and
    /// `getAssetAsBlob()` can enforce [`MAX_SEA_READ_BYTES`] before copying.
    #[must_use]
    pub fn byte_len(&self, key: &str) -> Option<usize> {
        self.entries
            .iter()
            .find_map(|(existing, bytes)| (existing == key).then_some(bytes.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_preserves_insertion_order_and_shared_bytes() {
        let mut assets = SeaAssets::new();
        assets.try_insert("b", vec![2]).unwrap();
        assets.try_insert("a", vec![1, 1]).unwrap();
        assert_eq!(assets.len(), 2);
        assert_eq!(assets.total_bytes(), 3);
        assert_eq!(assets.keys().collect::<Vec<_>>(), vec!["b", "a"]);
        assert_eq!(assets.get("a"), Some(&[1, 1][..]));
        assert_eq!(assets.get("missing"), None);
        let clone = assets.clone();
        assert_eq!(clone, assets);
        assert_eq!(assets.byte_len("a"), Some(2));
        assert_eq!(assets.byte_len("missing"), None);
        assert_eq!(
            MAX_SEA_READ_BYTES,
            vaeljs_builtins::web_intrinsics::MAX_TEXT_DECODE_BYTES
        );
    }

    #[test]
    fn bundle_rejects_invalid_and_duplicate_keys() {
        let mut assets = SeaAssets::new();
        assert_eq!(assets.try_insert("", vec![0]), Err(SeaAssetError::EmptyKey));
        assert_eq!(
            assets.try_insert("k".repeat(MAX_SEA_ASSET_KEY_BYTES + 1), vec![0]),
            Err(SeaAssetError::KeyTooLong)
        );
        assets.try_insert("same", vec![0]).unwrap();
        assert_eq!(
            assets.try_insert("same", vec![1]),
            Err(SeaAssetError::DuplicateKey)
        );
    }

    #[test]
    fn bundle_rejects_too_many_assets_and_oversized_bytes() {
        let mut assets = SeaAssets::new();
        for index in 0..MAX_SEA_ASSETS {
            assets.try_insert(format!("k{index}"), vec![0]).unwrap();
        }
        assert_eq!(
            assets.try_insert("overflow", vec![0]),
            Err(SeaAssetError::TooManyAssets)
        );

        let mut oversized = SeaAssets::new();
        assert_eq!(
            oversized.try_insert("big", vec![0; MAX_SEA_ASSET_BYTES + 1]),
            Err(SeaAssetError::AssetTooLarge)
        );
    }
}
