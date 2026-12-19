/**
 * Heap statistics and structured serialization for the current engine.
 *
 * V8 uses its native serialization format, including Node's default
 * ArrayBuffer view encoding, and emits wire format version 15 so Node
 * v26 deserializers can read VaelJS output for the common tag set
 * (values needing newer wire tags may still fail in Node).
 * Lite uses VaelJS wire format version 1; its buffers are not
 * interchangeable with Node or V8. Lite limits: 32 MiB output, depth
 * 256, 1,048,576 references, and array length 4,194,304; the V8
 * backend enforces the same 32 MiB output cap. The exported module
 * object is extensible (not frozen), matching Node. On the V8 backend
 * the deep preflight fails closed on every graph it cannot prove
 * within the cap (child-count/depth/step breaches, oversized
 * `Error.cause`/`RegExp`/boxed payloads, full-backing-buffer views
 * under a plain `Serializer`); enumerable getters are the one
 * deliberate exception — V8's serializer invokes each exactly once
 * during `writeValue` and the pinned rusty_v8 exposes no reallocation
 * hook to meter that growth mid-write, so preflight charges a bounded
 * amount per accessor without invoking it (invoking it preflight
 * would run user code twice).
 *
 * Invalid clone data raises a plain `Error` ("Unable to deserialize
 * cloned data…") with no `code`; genuine size violations raise
 * `RangeError` with code `ERR_OUT_OF_RANGE`; a non-view deserialize
 * argument raises `TypeError` with code `ERR_INVALID_ARG_TYPE`.
 *
 * @example
 * ```ts
 * import { deserialize, serialize } from "node:v8";
 * console.log(deserialize(serialize({ count: 42n })));
 * ```
 * @since 0.0.0-alpha.13
 */
declare module "node:v8" {
  export interface HeapStatistics {
    total_heap_size: number;
    total_heap_size_executable: number;
    total_physical_size: number;
    total_available_size: number;
    used_heap_size: number;
    heap_size_limit: number;
    malloced_memory: number;
    peak_malloced_memory: number;
    does_zap_garbage: number;
    number_of_native_contexts: number;
    number_of_detached_contexts: number;
    total_global_handles_size: number;
    used_global_handles_size: number;
    external_memory: number;
  }
  export interface HeapSpaceStatistics {
    space_name: string;
    space_size: number;
    space_used_size: number;
    space_available_size: number;
    physical_space_size: number;
  }
  export interface HeapCodeStatistics {
    code_and_metadata_size: number;
    bytecode_and_metadata_size: number;
    external_script_source_size: number;
    cpu_profiler_metadata_size: number;
  }
  export interface CppHeapStatistics {
    committed_size_bytes: number;
    resident_size_bytes: number;
    used_size_bytes: number;
    space_statistics: unknown[];
    type_names: string[];
    detail_level: string;
  }
  export interface PromiseHooks {
    /** @example
     * ```ts
     * import { promiseHooks } from "node:v8";
     * const hook = promiseHooks.createHook({});
     * hook.enable();
     * ```
     */
    createHook(hooks?: Record<string, unknown>): { enable(): unknown; disable(): unknown };
    /** @example
     * ```ts
     * import { promiseHooks } from "node:v8";
     * promiseHooks.onInit();
     * ```
     */
    onInit(): void;
    /** @example
     * ```ts
     * import { promiseHooks } from "node:v8";
     * promiseHooks.onBefore();
     * ```
     */
    onBefore(): void;
    /** @example
     * ```ts
     * import { promiseHooks } from "node:v8";
     * promiseHooks.onAfter();
     * ```
     */
    onAfter(): void;
    /** @example
     * ```ts
     * import { promiseHooks } from "node:v8";
     * promiseHooks.onSettled();
     * ```
     */
    onSettled(): void;
  }
  /**
   * Heap GC profiler handle type (constructible; no profiling methods are exposed).
   * @example
   * ```ts
   * import { GCProfiler } from "node:v8";
   * const profiler = new GCProfiler();
   * console.log(profiler instanceof GCProfiler);
   * ```
   */
  export class GCProfiler {
    /** @example
     * ```ts
     * import { GCProfiler } from "node:v8";
     * const profiler = new GCProfiler();
     * console.log(profiler instanceof GCProfiler);
     * ```
     */
    constructor();
  }
  export interface StartupSnapshot {
    /** @example
     * ```ts
     * import { startupSnapshot } from "node:v8";
     * console.log(startupSnapshot.isBuildingSnapshot());
     * ```
     */
    isBuildingSnapshot(): false;
    /** Validates the callback, then throws `ERR_NOT_BUILDING_SNAPSHOT`
     * (`isBuildingSnapshot()` is always false in VaelJS), matching Node.
     * @example
     * ```ts
     * import { startupSnapshot as snapshot } from "node:v8";
     * if (snapshot.isBuildingSnapshot()) snapshot.addSerializeCallback(() => {});
     * ```
     */
    addSerializeCallback(callback: (...args: any[]) => unknown, data?: unknown): void;
    /** @example
     * ```ts
     * import { startupSnapshot as snapshot } from "node:v8";
     * if (snapshot.isBuildingSnapshot()) snapshot.addDeserializeCallback(() => {});
     * ```
     */
    addDeserializeCallback(callback: (...args: any[]) => unknown, data?: unknown): void;
    /** @example
     * ```ts
     * import { startupSnapshot as snapshot } from "node:v8";
     * if (snapshot.isBuildingSnapshot()) snapshot.setDeserializeMainFunction(() => {});
     * ```
     */
    setDeserializeMainFunction(callback: (...args: any[]) => unknown, data?: unknown): void;
  }
  /** Writes at most 32 MiB of cumulative output before each `releaseBuffer()`.
   * An over-budget write throws a `RangeError` (`ERR_OUT_OF_RANGE`).
   * After a failed `writeValue()` the partial value is discarded. On the
   * VaelJS V8 engine the serializer is then poisoned: its internal
   * reference table may hold ids for the discarded definitions, so every
   * later `writeValue()`/`releaseBuffer()` throws a plain `Error`
   * ("Serializer is unusable after a failed writeValue()") instead of
   * silently emitting corrupt cross-references. (Node keeps the writer
   * alive and can produce an undecodable stream in that case; the Lite
   * engine rolls back its own reference table and stays usable.)
   */
  export class Serializer {
    /** @example
     * ```ts
     * import { Serializer } from "node:v8";
     * new Serializer().writeHeader();
     * ```
     */
    writeHeader(): void;
    /** @example
     * ```ts
     * import { Serializer } from "node:v8";
     * new Serializer().writeValue({ count: 42 });
     * ```
     */
    writeValue(value: unknown): boolean;
    /** Returns the bytes written so far and clears the writer's output buffer.
     * @example
     * ```ts
     * import { Serializer } from "node:v8";
     * const writer = new Serializer();
     * writer.writeHeader();
     * console.log(writer.releaseBuffer().length);
     * ```
     */
    releaseBuffer(): import("node:buffer").Buffer;
    /** Registers a buffer supplied separately to the reader; does not detach it.
     * @example
     * ```ts
     * import { Serializer } from "node:v8";
     * new Serializer().transferArrayBuffer(1, new ArrayBuffer(8));
     * ```
     */
    transferArrayBuffer(id: number, arrayBuffer: ArrayBuffer): void;
    /** @example
     * ```ts
     * import { Serializer } from "node:v8";
     * new Serializer().writeUint32(1);
     * ```
     */
    writeUint32(value: number): void;
    /** @example
     * ```ts
     * import { Serializer } from "node:v8";
     * new Serializer().writeUint64(0, 1);
     * ```
     */
    writeUint64(hi: number, lo: number): void;
    /** @example
     * ```ts
     * import { Serializer } from "node:v8";
     * new Serializer().writeDouble(1.5);
     * ```
     */
    writeDouble(value: number): void;
    /** @example
     * ```ts
     * import { Serializer } from "node:v8";
     * new Serializer().writeRawBytes(new Uint8Array([1, 2]));
     * ```
     */
    writeRawBytes(bytes: ArrayBufferView): void;
  }
  export class Deserializer {
    /** @example
     * ```ts
     * import { Deserializer, serialize } from "node:v8";
     * const reader = new Deserializer(serialize(42));
     * ```
     */
    constructor(buffer: ArrayBufferView);
    /** @example
     * ```ts
     * import { Deserializer, serialize } from "node:v8";
     * console.log(new Deserializer(serialize(42)).readHeader());
     * ```
     */
    readHeader(): boolean;
    /** @example
     * ```ts
     * import { Deserializer, serialize } from "node:v8";
     * const reader = new Deserializer(serialize(42));
     * reader.readHeader();
     * console.log(reader.readValue());
     * ```
     */
    readValue(): unknown;
    /** @example
     * ```ts
     * import { Deserializer, serialize } from "node:v8";
     * new Deserializer(serialize(null)).transferArrayBuffer(1, new ArrayBuffer(8));
     * ```
     */
    transferArrayBuffer(id: number, arrayBuffer: ArrayBuffer | SharedArrayBuffer): void;
    /** Zero before reading a header; Lite reports 1 after a successful header read.
     * @example
     * ```ts
     * import { Deserializer, serialize } from "node:v8";
     * const reader = new Deserializer(serialize(42));
     * reader.readHeader();
     * console.log(reader.getWireFormatVersion());
     * ```
     */
    getWireFormatVersion(): number;
    /** @example
     * ```ts
     * import { Deserializer, Serializer } from "node:v8";
     * const writer = new Serializer();
     * writer.writeUint32(42);
     * console.log(new Deserializer(writer.releaseBuffer()).readUint32());
     * ```
     */
    readUint32(): number;
    /** @example
     * ```ts
     * import { Deserializer, Serializer } from "node:v8";
     * const writer = new Serializer();
     * writer.writeUint64(0, 42);
     * console.log(new Deserializer(writer.releaseBuffer()).readUint64());
     * ```
     */
    readUint64(): [number, number];
    /** @example
     * ```ts
     * import { Deserializer, Serializer } from "node:v8";
     * const writer = new Serializer();
     * writer.writeDouble(1.5);
     * console.log(new Deserializer(writer.releaseBuffer()).readDouble());
     * ```
     */
    readDouble(): number;
    /** @example
     * ```ts
     * import { Deserializer, Serializer } from "node:v8";
     * const writer = new Serializer();
     * writer.writeRawBytes(new Uint8Array([1]));
     * console.log(new Deserializer(writer.releaseBuffer()).readRawBytes(1));
     * ```
     */
    readRawBytes(length: number): import("node:buffer").Buffer;
  }
  /** V8 encodes view bytes without unrelated bytes from their backing buffer. */
  export class DefaultSerializer extends Serializer {}
  export class DefaultDeserializer extends Deserializer {}
  export const startupSnapshot: StartupSnapshot;
  /** Returns zero; code-cache version tagging is not implemented.
   * @example
   * ```ts
   * import { cachedDataVersionTag } from "node:v8";
   * console.log(cachedDataVersionTag());
   * ```
   */
  export function cachedDataVersionTag(): number;
  /** Byte counters; Lite reports zero for unavailable V8-only counters
   * and caches its heap walk for 250 ms between calls.
   * @example
   * ```ts
   * import { getHeapStatistics } from "node:v8";
   * console.log(getHeapStatistics().used_heap_size);
   * ```
   */
  export function getHeapStatistics(): HeapStatistics;
  /** Returns an empty list on Lite.
   * @example
   * ```ts
   * import { getHeapSpaceStatistics } from "node:v8";
   * console.log(getHeapSpaceStatistics().map((space) => space.space_name));
   * ```
   */
  export function getHeapSpaceStatistics(): HeapSpaceStatistics[];
  /** V8 code and metadata counters, or zero counters on Lite.
   * @example
   * ```ts
   * import { getHeapCodeStatistics } from "node:v8";
   * console.log(getHeapCodeStatistics().bytecode_and_metadata_size);
   * ```
   */
  export function getHeapCodeStatistics(): HeapCodeStatistics;
  /** C++ heap counters derived from `getHeapStatistics()` (space detail is empty).
   * @example
   * ```ts
   * import { getCppHeapStatistics } from "node:v8";
   * console.log(getCppHeapStatistics().used_size_bytes);
   * ```
   */
  export function getCppHeapStatistics(): CppHeapStatistics;
  /** Promise-hook registration surface; hooks are no-ops in VaelJS.
   * @example
   * ```ts
   * import { promiseHooks } from "node:v8";
   * const hook = promiseHooks.createHook({});
   * console.log(typeof hook.enable);
   * ```
   */
  export const promiseHooks: PromiseHooks;
  /** Throws `ERR_NOT_IMPLEMENTED` (heap snapshots are never written).
   * @example
   * ```ts
   * import { writeHeapSnapshot } from "node:v8";
   * try { writeHeapSnapshot(); } catch (error) { console.log(String(error)); }
   * ```
   */
  export function writeHeapSnapshot(filename?: string, options?: unknown): string;
  /** Throws `ERR_NOT_IMPLEMENTED` for a valid constructor argument.
   * @example
   * ```ts
   * import { queryObjects } from "node:v8";
   * try { queryObjects(Date); } catch (error) { console.log(String(error)); }
   * ```
   */
  export function queryObjects(constructor: Function): unknown[];
  /** Validates and records no state (no snapshot is taken on limit).
   * @example
   * ```ts
   * import { setHeapSnapshotNearHeapLimit } from "node:v8";
   * setHeapSnapshotNearHeapLimit(1024);
   * ```
   */
  export function setHeapSnapshotNearHeapLimit(limit: number): void;
  /** Validates arguments and records no state. Argument order is `(limit, callback)`.
   * @example
   * ```ts
   * import { setHeapProfileNearHeapLimit } from "node:v8";
   * setHeapProfileNearHeapLimit(1024, () => {});
   * ```
   */
  export function setHeapProfileNearHeapLimit(limit: number, callback?: (...args: any[]) => unknown): void;
  /** Throws `ERR_NOT_IMPLEMENTED` for a valid options argument.
   * @example
   * ```ts
   * import { startCpuProfile } from "node:v8";
   * try { startCpuProfile(); } catch (error) { console.log(String(error)); }
   * ```
   */
  export function startCpuProfile(options?: object): unknown;
  /** Throws `ERR_NOT_IMPLEMENTED`.
   * @example
   * ```ts
   * import { startHeapProfile } from "node:v8";
   * try { startHeapProfile(); } catch (error) { console.log(String(error)); }
   * ```
   */
  export function startHeapProfile(options?: unknown): unknown;
  /** Whether every UTF-16 code unit of `content` fits in one byte (< 256).
   * @example
   * ```ts
   * import { isStringOneByteRepresentation } from "node:v8";
   * console.log(isStringOneByteRepresentation("abc"));
   * ```
   */
  export function isStringOneByteRepresentation(content: string): boolean;
  /** Throws `ERR_NOT_IMPLEMENTED`.
   * @example
   * ```ts
   * import { getHeapSnapshot } from "node:v8";
   * try { getHeapSnapshot(); } catch (error) { console.log(String(error)); }
   * ```
   */
  export function getHeapSnapshot(): never;
  /** No-op. Runtime flags cannot be changed through this API.
   * @example
   * ```ts
   * import { setFlagsFromString } from "node:v8";
   * setFlagsFromString("");
   * ```
   */
  export function setFlagsFromString(flags: string): void;
  /** No-op.
   * @example
   * ```ts
   * import { takeCoverage } from "node:v8";
   * takeCoverage();
   * ```
   */
  export function takeCoverage(): void;
  /** No-op.
   * @example
   * ```ts
   * import { stopCoverage } from "node:v8";
   * stopCoverage();
   * ```
   */
  export function stopCoverage(): void;
  /** Encode a structured value into at most 32 MiB of wire data.
   * @example
   * ```ts
   * import { serialize } from "node:v8";
   * const bytes = serialize({ count: 42n });
   * ```
   */
  export function serialize(value: unknown): import("node:buffer").Buffer;
  /** Decode bytes written by the engine's corresponding serializer.
   * @example
   * ```ts
   * import { deserialize, serialize } from "node:v8";
   * console.log(deserialize(serialize({ count: 42n })));
   * ```
   */
  export function deserialize(buffer: ArrayBufferView): unknown;
  const v8: {
    startupSnapshot: typeof startupSnapshot;
    Serializer: typeof Serializer;
    Deserializer: typeof Deserializer;
    DefaultSerializer: typeof DefaultSerializer;
    DefaultDeserializer: typeof DefaultDeserializer;
    cachedDataVersionTag: typeof cachedDataVersionTag;
    getHeapStatistics: typeof getHeapStatistics;
    getHeapSpaceStatistics: typeof getHeapSpaceStatistics;
    getHeapCodeStatistics: typeof getHeapCodeStatistics;
    getHeapSnapshot: typeof getHeapSnapshot;
    getCppHeapStatistics: typeof getCppHeapStatistics;
    GCProfiler: typeof GCProfiler;
    promiseHooks: typeof promiseHooks;
    writeHeapSnapshot: typeof writeHeapSnapshot;
    queryObjects: typeof queryObjects;
    setHeapSnapshotNearHeapLimit: typeof setHeapSnapshotNearHeapLimit;
    setHeapProfileNearHeapLimit: typeof setHeapProfileNearHeapLimit;
    startCpuProfile: typeof startCpuProfile;
    startHeapProfile: typeof startHeapProfile;
    isStringOneByteRepresentation: typeof isStringOneByteRepresentation;
    setFlagsFromString: typeof setFlagsFromString;
    takeCoverage: typeof takeCoverage;
    stopCoverage: typeof stopCoverage;
    serialize: typeof serialize;
    deserialize: typeof deserialize;
  };
  export default v8;
}
