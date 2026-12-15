// The `s3` built-in module as seen by `import ... from "vael:s3"`.
//
// The implementation lives in the shared `vaeljs-std` facade and calls
// private host ops registered by `vaeljs-core/src/s3.rs`. This file only
// re-exports the public values so every named export shares identity with
// `Vael.getBuiltInModule("vael:s3")`.
const s3Mod = Vael.getBuiltInModule("vael:s3");

export const S3Client = s3Mod.S3Client;
export const S3Error = s3Mod.S3Error;
export const S3File = s3Mod.S3File;
export const S3MultipartWriter = s3Mod.S3MultipartWriter;
export const DEFAULT_MAX_KEYS = s3Mod.DEFAULT_MAX_KEYS;
export const DEFAULT_MAX_READ_BYTES = s3Mod.DEFAULT_MAX_READ_BYTES;
export const DEFAULT_MULTIPART_THRESHOLD_BYTES = s3Mod.DEFAULT_MULTIPART_THRESHOLD_BYTES;
export const DEFAULT_PART_SIZE_BYTES = s3Mod.DEFAULT_PART_SIZE_BYTES;
export const MAX_PART_COUNT = s3Mod.MAX_PART_COUNT;
