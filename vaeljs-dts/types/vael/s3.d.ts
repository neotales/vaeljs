/**
 * Ergonomic S3 object-storage client for AWS S3 and S3-compatible providers
 * (MinIO, Cloudflare R2, Garage, Ceph RGW, Backblaze B2, RustFS, LocalStack,
 * GCS HMAC). Available in both the `vjs` (`vaeljs`) and `vjs-lite`
 * (`vaeljs-lite`) runtimes. Never installed on `globalThis` — import
 * explicitly from `"vael:s3"`.
 *
 * Security defaults are fail-closed: HTTPS-only endpoints (opt in with
 * `allowInsecureHttp: true` for local MinIO/LocalStack/RustFS), SSRF blocking
 * of private/loopback/metadata addresses (opt in with
 * `allowPrivateIps: true`), no ambient proxy use, no credential leakage in
 * errors or `Debug` output, and `checksumPolicy: "when-required"` for broad
 * provider compatibility. Every network operation has both an async
 * (`Promise`-returning) form and a synchronous `*Sync` form; `presign()` is
 * always synchronous and local.
 *
 * @example
 * ```ts
 * import { S3Client, S3Error } from "vael:s3";
 *
 * // Credentials, region, and endpoint come from the configured
 * // environment store; call-site overrides win over stored values.
 * const client = S3Client.fromEnv({ bucket: "my-bucket" });
 *
 * try {
 *   await client.write("hello.txt", "hello from VaelJS");
 *   const text = await client.file("hello.txt").text();
 *   const url = client.presign("hello.txt", { expiresIn: 3600 });
 *
 *   // Streaming reads are incremental and not bounded by maxReadBytes;
 *   // the reader is always released/cancelled in `finally`.
 *   const reader = client.file("hello.txt").stream().getReader();
 *   try {
 *     for (;;) {
 *       const { done } = await reader.read();
 *       if (done) break;
 *     }
 *   } finally {
 *     await reader.cancel();
 *     reader.releaseLock();
 *   }
 *
 *   // Multipart writer: parts flush as they fill; on any failure before
 *   // end() succeeds the upload is aborted server-side (best-effort).
 *   // Disposing an unfinished writer likewise aborts it.
 *   await using writer = client.file("big.bin").writer({ partSize: 1024 });
 *   await writer.write(new Uint8Array([104, 105]));
 *   await writer.end();
 * } catch (err) {
 *   if (err instanceof S3Error && err.code === "VAEL_S3_NOT_FOUND") {
 *     // Handle the missing object explicitly.
 *   }
 *   throw err;
 * } finally {
 *   client.close();
 * }
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:s3" {
  /** Default multipart upload threshold in bytes (8 MiB). */
  export const DEFAULT_MULTIPART_THRESHOLD_BYTES: 8388608;
  /** Default multipart part size in bytes (8 MiB). */
  export const DEFAULT_PART_SIZE_BYTES: 8388608;
  /** Maximum number of parts in one multipart upload. */
  export const MAX_PART_COUNT: 10000;
  /** Default buffered-read limit in bytes (64 MiB). */
  export const DEFAULT_MAX_READ_BYTES: 67108864;
  /** Default `max-keys` for a single list page. */
  export const DEFAULT_MAX_KEYS: 1000;

  /**
   * Stable machine-readable `VAEL_S3_*` error codes exposed on `S3Error.code`.
   *
   * @since 0.0.0-alpha.19
   */
  export type S3ErrorCode =
    | "VAEL_S3_INVALID_OPTION"
    | "VAEL_S3_AUTH"
    | "VAEL_S3_NOT_FOUND"
    | "VAEL_S3_ACCESS_DENIED"
    | "VAEL_S3_PRECONDITION"
    | "VAEL_S3_CONFLICT"
    | "VAEL_S3_FORBIDDEN"
    | "VAEL_S3_RATE_LIMITED"
    | "VAEL_S3_HTTP_STATUS"
    | "VAEL_S3_SSRF_BLOCKED"
    | "VAEL_S3_INSECURE_TRANSPORT"
    | "VAEL_S3_DNS_TIMEOUT"
    | "VAEL_S3_TIMEOUT"
    | "VAEL_S3_NETWORK"
    | "VAEL_S3_ABORTED"
    | "VAEL_S3_LIMIT"
    | "VAEL_S3_SERVICE"
    | "VAEL_S3_BODY_TOO_LARGE"
    | "VAEL_S3_MALFORMED_RESPONSE"
    | "VAEL_S3_CHECKSUM_MISMATCH"
    | "VAEL_S3_MULTIPART"
    | "VAEL_S3_INVALID_UTF8"
    | "VAEL_S3_INVALID_JSON"
    | "VAEL_S3_CLOSED";

  /**
   * Structured, credential-redacted S3 failure.
   *
   * @since 0.0.0-alpha.19
   */
  export class S3Error extends Error {
    override name: "S3Error";
    /** Machine-readable `VAEL_S3_*` code. */
    readonly code: S3ErrorCode;
    /** HTTP status, when the failure came from a response. */
    readonly status?: number;
    /** S3 XML `<Code>` value (e.g. `"NoSuchKey"`), when present. */
    readonly s3Code?: string;
    /** `x-amz-request-id` / XML `RequestId`, when present. */
    readonly requestId?: string;
    /** `x-amz-id-2` / XML `HostId`, when present. */
    readonly hostId?: string;
    /** Bucket involved, when known. */
    readonly bucket?: string;
    /** Key involved, when known. */
    readonly key?: string;
    /** Whether retrying may succeed. */
    readonly retryable: boolean;
    /** `Retry-After` hint in milliseconds, when present. */
    readonly retryAfterMs?: number;
    /**
     * @example
     * ```ts
     * const error = new S3Error("VAEL_S3_NOT_FOUND", "missing key");
     * ```
     */
    constructor(code: S3ErrorCode, message: string);
  }

  /** Addressing strategy for bucket/key URLs. */
  export type AddressingStyle = "auto" | "path" | "virtual-hosted";
  /** Supported object checksum algorithms. */
  export type ChecksumAlgorithm = "sha256" | "crc32" | "crc32c";
  /** Whether checksums are sent unless explicitly requested per write. */
  export type ChecksumPolicy = "when-required" | "always";
  /** Requester-pays marker. */
  export type RequestPayer = "requester";
  /** Canned ACL values accepted by S3-compatible providers. */
  export type S3Acl =
    | "private"
    | "public-read"
    | "public-read-write"
    | "authenticated-read"
    | "aws-exec-read"
    | "bucket-owner-read"
    | "bucket-owner-full-control";
  /** Storage class label (provider spellings pass through). */
  export type S3StorageClass =
    | "STANDARD"
    | "STANDARD_IA"
    | "ONEZONE_IA"
    | "INTELLIGENT_TIERING"
    | "GLACIER"
    | "DEEP_ARCHIVE"
    | "GLACIER_IR"
    | "REDUCED_REDUNDANCY"
    | string;

  /** A secret string or a redacted secret holder that can reveal one. */
  export type S3Secret = string | { reveal(): string };

  /** Credentials returned by a static object or a refreshing provider. */
  export interface S3Credentials {
    readonly accessKeyId: S3Secret;
    readonly secretAccessKey: S3Secret;
    readonly sessionToken?: S3Secret;
    /** Expiry (epoch ms, `Date`, or ISO string); cached results are refreshed before expiry (30s skew). */
    readonly expiresAt?: number | Date | string;
  }

  /**
   * Refreshing credential provider. May be sync or async; async results
   * are awaited by async methods. Synchronous (`*Sync`) methods call the
   * provider directly and throw `VAEL_S3_INVALID_OPTION` if it returns a
   * Promise.
   */
  export type S3CredentialsProvider = () => S3Credentials | Promise<S3Credentials>;

  /** Minimal structural shape of a `vael:config` snapshot for `fromConfig`. */
  export interface S3ConfigSnapshotLike {
    /**
     * @example
     * ```ts
     * const bucket = snapshot.get("bucket");
     * ```
     */
    get(key: string): unknown;
    /**
     * @example
     * ```ts
     * const secret = snapshot.getSecret("secretAccessKey");
     * ```
     */
    getSecret?(key: string): unknown;
  }

  /** Client construction options. */
  export interface S3ClientOptions {
    /** Default bucket; may be overridden per call. */
    readonly bucket?: string;
    /** S3 endpoint URL (e.g. `"https://<acct>.r2.cloudflarestorage.com"`, `"http://127.0.0.1:9000"`). */
    readonly endpoint?: string;
    /** AWS region or provider region (`"auto"` for R2). */
    readonly region?: string;
    readonly accessKeyId?: S3Secret;
    readonly secretAccessKey?: S3Secret;
    readonly sessionToken?: S3Secret;
    /** Static credentials object or refreshing provider function. */
    readonly credentials?: S3Credentials | S3CredentialsProvider;
    /** Explicit unauthenticated public-bucket mode. */
    readonly anonymous?: boolean;
    /** `"auto"` (default): virtual-hosted on AWS, path-style on custom endpoints. */
    readonly addressingStyle?: AddressingStyle;
    /** Alias: `true` selects virtual-hosted, `false` path-style. */
    readonly virtualHostedStyle?: boolean;
    /** Force path-style addressing when `true`. */
    readonly forcePathStyle?: boolean;
    readonly requestPayer?: RequestPayer;
    /** Default `"when-required"` for broad provider compatibility. */
    readonly checksumPolicy?: ChecksumPolicy;
    /** Default checksum algorithm when sending checksums. */
    readonly checksumAlgorithm?: ChecksumAlgorithm;
    /** Sign `UNSIGNED-PAYLOAD` over HTTPS (default `true`). */
    readonly unsignedPayload?: boolean;
    /** Explicit opt-in for `http://` endpoints. Default `false`. */
    readonly allowInsecureHttp?: boolean;
    /** Explicit opt-in for loopback/RFC1918/ULA endpoints. Default `false`. */
    readonly allowPrivateIps?: boolean;
    /** Per-request timeout in milliseconds (default `30_000`). */
    readonly timeoutMs?: number;
    /** Connect timeout in milliseconds, applied to the transport connect timeout. */
    readonly connectTimeoutMs?: number;
    /** Buffered-read limit in bytes (default `67_108_864`). */
    readonly maxReadBytes?: number;
    /** Multipart part size in bytes (default `8_388_608`). */
    readonly partSize?: number;
    /** Multipart threshold in bytes (default `8_388_608`). */
    readonly multipartThreshold?: number;
    /** Upload concurrency knob (`1..=16`, default `4`). */
    readonly queueSize?: number;
    /** Automatic retries for retryable failures (`0..=8`, default `2`). */
    readonly retry?: number;
  }

  /** Options shared by most calls. */
  export interface S3CallOptions {
    readonly bucket?: string;
    readonly signal?: AbortSignal;
    readonly requestPayer?: RequestPayer;
    readonly versionId?: string;
  }

  /** Options for buffered reads. */
  export interface S3ReadOptions extends S3CallOptions {
    readonly maxBytes?: number;
    readonly ifMatch?: string;
    readonly ifNoneMatch?: string;
    /** `If-Modified-Since` precondition (HTTP-date string). */
    readonly ifModifiedSince?: string;
    /** `If-Unmodified-Since` precondition (HTTP-date string). */
    readonly ifUnmodifiedSince?: string;
  }

  /** Options for writes. */
  export interface S3WriteOptions extends S3CallOptions {
    readonly type?: string;
    readonly contentDisposition?: string;
    readonly contentEncoding?: string;
    readonly cacheControl?: string;
    readonly acl?: S3Acl;
    readonly storageClass?: S3StorageClass;
    readonly metadata?: Record<string, string>;
    readonly ifMatch?: string;
    readonly ifNoneMatch?: string;
    readonly partSize?: number;
    readonly queueSize?: number;
    readonly multipartThreshold?: number;
    readonly checksumAlgorithm?: ChecksumAlgorithm;
  }

  /** Options for the streaming multipart writer. */
  export interface S3WriterOptions extends S3WriteOptions {
    /** Abort the multipart upload on dispose if `end()` has not succeeded (default `true`). */
    readonly abortOnDispose?: boolean;
  }

  /** Options for presigning. */
  export interface S3PresignOptions {
    readonly bucket?: string;
    readonly method?: "GET" | "HEAD" | "PUT" | "DELETE";
    /** Expiry in seconds (`1..=604_800`, default `3600`). */
    readonly expiresIn?: number;
    readonly type?: string;
    readonly contentDisposition?: string;
    readonly acl?: S3Acl;
    readonly responseContentType?: string;
    readonly responseContentDisposition?: string;
    readonly versionId?: string;
    readonly query?: Record<string, string>;
  }

  /** `HeadObject` result. */
  export interface S3Stat {
    readonly key: string;
    readonly size: number;
    readonly etag: string;
    readonly lastModified: Date;
    readonly type: string;
    readonly versionId?: string;
    readonly storageClass?: string;
    readonly checksums: Partial<Record<ChecksumAlgorithm, string>>;
    readonly metadata: Readonly<Record<string, string>>;
  }

  /** Successful write result. */
  export interface S3WriteResult {
    readonly key: string;
    readonly bucket: string;
    readonly etag: string;
    readonly size: number;
    readonly versionId?: string;
    readonly checksum?: { readonly algorithm: ChecksumAlgorithm; readonly value: string };
  }

  /** Options for `CopyObject`. */
  export interface S3CopyOptions extends S3CallOptions {
    readonly sourceBucket?: string;
    readonly sourceKey?: string;
    readonly sourceVersionId?: string;
    readonly metadataDirective?: "COPY" | "REPLACE";
    readonly metadata?: Record<string, string>;
    readonly type?: string;
    readonly storageClass?: S3StorageClass;
    readonly acl?: S3Acl;
  }

  /** Successful copy result. */
  export interface S3CopyResult {
    readonly etag: string;
    readonly lastModified?: Date;
    readonly versionId?: string;
  }

  /** Options for one `ListObjectsV2` page. */
  export interface S3ListOptions extends S3CallOptions {
    readonly prefix?: string;
    readonly delimiter?: string;
    readonly startAfter?: string;
    readonly continuationToken?: string;
    /** `1..=1000` (default `1000`). */
    readonly maxKeys?: number;
    readonly fetchOwner?: boolean;
  }

  /** One listed object. */
  export interface S3ObjectSummary {
    readonly key: string;
    readonly size: number;
    readonly etag: string;
    readonly lastModified: Date;
    readonly storageClass?: string;
    readonly owner?: { readonly id?: string; readonly displayName?: string };
  }

  /** One `ListObjectsV2` page. */
  export interface S3ListResult {
    readonly name: string;
    readonly prefix?: string;
    readonly delimiter?: string;
    readonly maxKeys: number;
    readonly keyCount: number;
    readonly isTruncated: boolean;
    readonly nextContinuationToken?: string;
    readonly contents: readonly S3ObjectSummary[];
    readonly commonPrefixes: readonly { readonly prefix: string }[];
  }

  /** Options for `DeleteObjects`. */
  export interface S3DeleteManyOptions extends S3CallOptions {
    readonly quiet?: boolean;
    /** Single-key `DeleteObject` fallback loop (e.g. for GCS HMAC). */
    readonly sequentialFallback?: boolean;
  }

  /** `DeleteObjects` result with per-key errors in-band. */
  export interface S3DeleteManyResult {
    readonly deleted: readonly {
      readonly key: string;
      readonly versionId?: string;
      readonly deleteMarker?: boolean;
    }[];
    readonly errors: readonly { readonly key: string; readonly code: string; readonly message: string }[];
  }

  /** Accepted write payloads. */
  export type S3WriteInput =
    | string
    | Uint8Array
    | ArrayBuffer
    | Blob
    | ReadableStream<Uint8Array>;

  /**
   * Streaming multipart writer with bounded buffering. Obtained from
   * `S3File.writer()` / `S3Client.writer(key)`.
   */
  export class S3MultipartWriter {
    readonly key: string;
    readonly bucket: string;
    readonly bytesWritten: number;
    readonly partsUploaded: number;
    /**
     * @example
     * ```ts
     * await file.write("hello");
     * ```
     */
    write(chunk: string | Uint8Array | ArrayBuffer): Promise<void>;
    /**
     * @example
     * ```ts
     * await writer.flush();
     * ```
     */
    flush(): Promise<void>;
    /**
     * @example
     * ```ts
     * const result = await writer.end();
     * ```
     */
    end(): Promise<S3WriteResult>;
    /**
     * @example
     * ```ts
     * await writer.abort();
     * ```
     */
    abort(): Promise<void>;
    /**
     * @example
     * ```ts
     * await writer[Symbol.asyncDispose]();
     * ```
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /** A branded, immutable view of one object (optionally a byte range). */
  export class S3File {
    readonly key: string;
    readonly bucket: string;
    readonly range?: { readonly start: number; readonly end?: number };
    /**
     * @example
     * ```ts
     * const text = await file.text();
     * ```
     */
    text(options?: S3ReadOptions): Promise<string>;
    /**
     * @example
     * ```ts
     * const text = file.textSync();
     * ```
     */
    textSync(options?: S3ReadOptions): string;
    /**
     * @example
     * ```ts
     * const value = await file.json();
     * ```
     */
    json<T = unknown>(options?: S3ReadOptions): Promise<T>;
    /**
     * @example
     * ```ts
     * const value = file.jsonSync();
     * ```
     */
    jsonSync<T = unknown>(options?: S3ReadOptions): T;
    /**
     * @example
     * ```ts
     * const bytes = await file.bytes();
     * ```
     */
    bytes(options?: S3ReadOptions): Promise<Uint8Array>;
    /**
     * @example
     * ```ts
     * const bytes = file.bytesSync();
     * ```
     */
    bytesSync(options?: S3ReadOptions): Uint8Array;
    /**
     * @example
     * ```ts
     * const buffer = await file.arrayBuffer();
     * ```
     */
    arrayBuffer(options?: S3ReadOptions): Promise<ArrayBuffer>;
    /**
     * @example
     * ```ts
     * const buffer = file.arrayBufferSync();
     * ```
     */
    arrayBufferSync(options?: S3ReadOptions): ArrayBuffer;
    /**
     * @example
     * ```ts
     * const stream = file.stream();
     * ```
     */
    stream(options?: S3ReadOptions): ReadableStream<Uint8Array>;
    /**
     * @example
     * ```ts
     * const part = file.slice(0, 10);
     * ```
     */
    slice(start?: number, end?: number, options?: { type?: string }): S3File;
    /**
     * @example
     * ```ts
     * const stat = await file.stat();
     * ```
     */
    stat(options?: S3CallOptions): Promise<S3Stat>;
    /**
     * @example
     * ```ts
     * const stat = file.statSync();
     * ```
     */
    statSync(options?: S3CallOptions): S3Stat;
    /**
     * @example
     * ```ts
     * const found = await file.exists();
     * ```
     */
    exists(options?: S3CallOptions): Promise<boolean>;
    /**
     * @example
     * ```ts
     * const found = file.existsSync();
     * ```
     */
    existsSync(options?: S3CallOptions): boolean;
    /**
     * @example
     * ```ts
     * await file.write("hello");
     * ```
     */
    write(data: S3WriteInput, options?: S3WriteOptions): Promise<S3WriteResult>;
    /**
     * @example
     * ```ts
     * file.writeSync("hello");
     * ```
     */
    writeSync(data: S3WriteInput, options?: S3WriteOptions): S3WriteResult;
    /**
     * @example
     * ```ts
     * const writer = file.writer({ partSize: 1024 });
     * ```
     */
    writer(options?: S3WriterOptions): S3MultipartWriter;
    /**
     * @example
     * ```ts
     * await client.delete("a.txt");
     * ```
     */
    delete(options?: S3CallOptions): Promise<void>;
    /**
     * @example
     * ```ts
     * client.deleteSync("a.txt");
     * ```
     */
    deleteSync(options?: S3CallOptions): void;
    /**
     * @example
     * ```ts
     * await file.copyTo("copy.txt");
     * ```
     */
    copyTo(
      dest: string | { readonly bucket?: string; readonly key: string },
      options?: S3CopyOptions,
    ): Promise<S3CopyResult>;
    /**
     * @example
     * ```ts
     * file.copyToSync("copy.txt");
     * ```
     */
    copyToSync(
      dest: string | { readonly bucket?: string; readonly key: string },
      options?: S3CopyOptions,
    ): S3CopyResult;
    /**
     * Pure local SigV4 presigned URL (zero network I/O). Synchronous.
     * @example
     * ```ts
     * const url = client.presign("hello.txt", { expiresIn: 3600 });
     * ```
     */
    presign(options?: S3PresignOptions): string;
  }

  /** Explicit S3 client. Construct with `new S3Client(options)`. */
  export class S3Client {
    readonly bucket?: string;
    readonly endpoint: string;
    readonly region: string;
    readonly addressingStyle: AddressingStyle;
    /**
     * @example
     * ```ts
     * const error = new S3Error("VAEL_S3_NOT_FOUND", "missing key");
     * ```
     */
    constructor(options: S3ClientOptions);
    /**
     * Build from `S3_*` / `AWS_*` environment variables plus overrides.
     * @example
     * ```ts
     * const client = S3Client.fromEnv({ bucket: "my-bucket" });
     * ```
     */
    static fromEnv(overrides?: Partial<S3ClientOptions>): S3Client;
    /**
     * Build from a `vael:config`-style snapshot under `prefix`.
     * @example
     * ```ts
     * const client = S3Client.fromConfig(snapshot, "s3.");
     * ```
     */
    static fromConfig(config: S3ConfigSnapshotLike, prefix?: string): S3Client;
    /**
     * @example
     * ```ts
     * const file = client.file("hello.txt");
     * ```
     */
    file(key: string, options?: { readonly bucket?: string; readonly type?: string }): S3File;
    /**
     * @example
     * ```ts
     * const text = await file.text();
     * ```
     */
    text(key: string, options?: S3ReadOptions): Promise<string>;
    /**
     * @example
     * ```ts
     * const text = file.textSync();
     * ```
     */
    textSync(key: string, options?: S3ReadOptions): string;
    /**
     * @example
     * ```ts
     * const value = await file.json();
     * ```
     */
    json<T = unknown>(key: string, options?: S3ReadOptions): Promise<T>;
    /**
     * @example
     * ```ts
     * const value = file.jsonSync();
     * ```
     */
    jsonSync<T = unknown>(key: string, options?: S3ReadOptions): T;
    /**
     * @example
     * ```ts
     * const bytes = await file.bytes();
     * ```
     */
    bytes(key: string, options?: S3ReadOptions): Promise<Uint8Array>;
    /**
     * @example
     * ```ts
     * const bytes = file.bytesSync();
     * ```
     */
    bytesSync(key: string, options?: S3ReadOptions): Uint8Array;
    /**
     * @example
     * ```ts
     * const buffer = await file.arrayBuffer();
     * ```
     */
    arrayBuffer(key: string, options?: S3ReadOptions): Promise<ArrayBuffer>;
    /**
     * @example
     * ```ts
     * const buffer = file.arrayBufferSync();
     * ```
     */
    arrayBufferSync(key: string, options?: S3ReadOptions): ArrayBuffer;
    /**
     * @example
     * ```ts
     * const stream = file.stream();
     * ```
     */
    stream(key: string, options?: S3ReadOptions): ReadableStream<Uint8Array>;
    /**
     * @example
     * ```ts
     * const stat = await file.stat();
     * ```
     */
    stat(key: string, options?: S3CallOptions): Promise<S3Stat>;
    /**
     * @example
     * ```ts
     * const stat = file.statSync();
     * ```
     */
    statSync(key: string, options?: S3CallOptions): S3Stat;
    /**
     * @example
     * ```ts
     * const found = await file.exists();
     * ```
     */
    exists(key: string, options?: S3CallOptions): Promise<boolean>;
    /**
     * @example
     * ```ts
     * const found = file.existsSync();
     * ```
     */
    existsSync(key: string, options?: S3CallOptions): boolean;
    /**
     * @example
     * ```ts
     * await file.write("hello");
     * ```
     */
    write(key: string, data: S3WriteInput, options?: S3WriteOptions): Promise<S3WriteResult>;
    /**
     * @example
     * ```ts
     * file.writeSync("hello");
     * ```
     */
    writeSync(key: string, data: S3WriteInput, options?: S3WriteOptions): S3WriteResult;
    /**
     * @example
     * ```ts
     * const writer = file.writer({ partSize: 1024 });
     * ```
     */
    writer(key: string, options?: S3WriterOptions): S3MultipartWriter;
    /**
     * @example
     * ```ts
     * await client.delete("a.txt");
     * ```
     */
    delete(key: string, options?: S3CallOptions): Promise<void>;
    /**
     * @example
     * ```ts
     * client.deleteSync("a.txt");
     * ```
     */
    deleteSync(key: string, options?: S3CallOptions): void;
    /**
     * @example
     * ```ts
     * await client.deleteMany(["a.txt", "b.txt"]);
     * ```
     */
    deleteMany(
      keys: readonly (string | { readonly key: string; readonly versionId?: string })[],
      options?: S3DeleteManyOptions,
    ): Promise<S3DeleteManyResult>;
    /**
     * @example
     * ```ts
     * client.deleteManySync(["a.txt", "b.txt"]);
     * ```
     */
    deleteManySync(
      keys: readonly (string | { readonly key: string; readonly versionId?: string })[],
      options?: S3DeleteManyOptions,
    ): S3DeleteManyResult;
    /**
     * @example
     * ```ts
     * await client.copyObject({ bucket: "src-bucket", key: "a.txt" }, { bucket: "dst-bucket", key: "b.txt" });
     * ```
     */
    copyObject(
      source: { readonly bucket?: string; readonly key: string },
      dest: { readonly bucket?: string; readonly key: string },
      options?: S3CopyOptions,
    ): Promise<S3CopyResult>;
    /**
     * @example
     * ```ts
     * client.copyObjectSync({ bucket: "src-bucket", key: "a.txt" }, { bucket: "dst-bucket", key: "b.txt" });
     * ```
     */
    copyObjectSync(
      source: { readonly bucket?: string; readonly key: string },
      dest: { readonly bucket?: string; readonly key: string },
      options?: S3CopyOptions,
    ): S3CopyResult;
    /**
     * @example
     * ```ts
     * const page = await client.list({ prefix: "logs/" });
     * ```
     */
    list(options?: S3ListOptions): Promise<S3ListResult>;
    /**
     * @example
     * ```ts
     * const page = client.listSync({ prefix: "logs/" });
     * ```
     */
    listSync(options?: S3ListOptions): S3ListResult;
    /**
     * @example
     * ```ts
     * for await (const item of client.listAll({ prefix: "logs/" })) { console.log(item.key); }
     * ```
     */
    listAll(
      options?: S3ListOptions & { readonly maxObjects?: number },
    ): AsyncIterable<S3ObjectSummary>;
    /**
     * Pure local SigV4 presigned URL (zero network I/O). Synchronous.
     * @example
     * ```ts
     * const url = client.presign("hello.txt", { expiresIn: 3600 });
     * ```
     */
    presign(key: string, options?: S3PresignOptions): string;
    /**
     * @example
     * ```ts
     * client.close();
     * ```
     */
    close(): void;
    /**
     * @example
     * ```ts
     * client[Symbol.dispose]();
     * ```
     */
    [Symbol.dispose](): void;
  }
}
