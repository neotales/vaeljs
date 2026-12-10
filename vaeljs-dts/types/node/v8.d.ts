/**
 * Node-compatible `node:v8` surface.
 *
 * `startupSnapshot.isBuildingSnapshot()` is always `false`. Heap helpers return
 * numeric fields. Raw V8 wire `serialize` / `deserialize` throw
 * `ERR_NOT_IMPLEMENTED`. `setFlagsFromString()` is a no-op.
 *
 * @example
 * ```ts
 * import v8 from "node:v8";
 *
 * console.log(v8.startupSnapshot.isBuildingSnapshot());
 * console.log(v8.getHeapStatistics().used_heap_size);
 * ```
 *
 * @since 0.0.0-alpha.13
 */
declare module "node:v8" {
  /** Heap counters returned by `getHeapStatistics()`. */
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

  /** Code-space counters returned by `getHeapCodeStatistics()`. */
  export interface HeapCodeStatistics {
    code_and_metadata_size: number;
    bytecode_and_metadata_size: number;
    external_script_source_size: number;
    cpu_profiler_metadata_size: number;
  }

  /**
   * Snapshot hooks. This runtime is never building a startup snapshot.
   *
   */
  export interface StartupSnapshot {
    /**
     * Return whether a startup snapshot is being built.
     *
     * @returns Always `false`.
     * @example
     * ```ts
     * import { startupSnapshot } from "node:v8";
     *
     * if (!startupSnapshot.isBuildingSnapshot()) {
     *   console.log("runtime");
     * }
     * ```
     */
    isBuildingSnapshot(): boolean;
    /**
     * Register a callback invoked while serializing a snapshot.
     *
     * @param callback Function stored by Node; ignored here after validation.
     * @example
     * ```ts
     * import { startupSnapshot } from "node:v8";
     *
     * startupSnapshot.addSerializeCallback(() => undefined);
     * ```
     */
    addSerializeCallback(callback: () => void): void;
    /**
     * Register a callback invoked while deserializing a snapshot.
     *
     * @param callback Function stored by Node; ignored here after validation.
     * @example
     * ```ts
     * import { startupSnapshot } from "node:v8";
     *
     * startupSnapshot.addDeserializeCallback(() => undefined);
     * ```
     */
    addDeserializeCallback(callback: () => void): void;
    /**
     * Set the function used as the snapshot deserialize entrypoint.
     *
     * @param callback Function stored by Node; ignored here after validation.
     * @example
     * ```ts
     * import { startupSnapshot } from "node:v8";
     *
     * startupSnapshot.setDeserializeMainFunction(() => undefined);
     * ```
     */
    setDeserializeMainFunction(callback: () => void): void;
  }

  /**
   * Serializer for the V8 value wire format.
   *
   * `writeValue` throws `ERR_NOT_IMPLEMENTED`.
   *
   */
  export class Serializer {
    /**
     * Write the V8 serializer header. This runtime accepts the call and writes nothing.
     *
     * @example
     * ```ts
     * import { Serializer } from "node:v8";
     *
     * const serializer = new Serializer();
     * serializer.writeHeader();
     * ```
     */
    writeHeader(): void;
    /**
     * Serialize `value`. Not implemented.
     *
     * @param value Value Node would write.
     * @example
     * ```ts
     * import { Serializer } from "node:v8";
     *
     * const serializer = new Serializer();
     * serializer.writeHeader();
     * ```
     */
    writeValue(value: unknown): void;
    /**
     * Return bytes written so far.
     *
     * @returns An empty byte view.
     * @example
     * ```ts
     * import { Serializer } from "node:v8";
     *
     * console.log(new Serializer().releaseBuffer().byteLength);
     * ```
     */
    releaseBuffer(): Uint8Array;
    /**
     * Mark an `ArrayBuffer` for transfer. No-op.
     *
     * @param id Transfer id.
     * @param arrayBuffer Buffer Node would transfer.
     * @example
     * ```ts
     * import { Serializer } from "node:v8";
     *
     * new Serializer().transferArrayBuffer(1, new ArrayBuffer(8));
     * ```
     */
    transferArrayBuffer(id: number, arrayBuffer: ArrayBuffer): void;
    /**
     * Write a uint32. No-op.
     *
     * @param value Unsigned 32-bit value.
     * @example
     * ```ts
     * import { Serializer } from "node:v8";
     *
     * new Serializer().writeUint32(1);
     * ```
     */
    writeUint32(value: number): void;
    /**
     * Write a uint64. No-op.
     *
     * @param hi High 32 bits.
     * @param lo Low 32 bits.
     * @example
     * ```ts
     * import { Serializer } from "node:v8";
     *
     * new Serializer().writeUint64(0, 1);
     * ```
     */
    writeUint64(hi: number, lo: number): void;
    /**
     * Write a float64. No-op.
     *
     * @param value Number to write.
     * @example
     * ```ts
     * import { Serializer } from "node:v8";
     *
     * new Serializer().writeDouble(1.5);
     * ```
     */
    writeDouble(value: number): void;
    /**
     * Write raw bytes. No-op.
     *
     * @param bytes Bytes Node would append.
     * @example
     * ```ts
     * import { Serializer } from "node:v8";
     *
     * new Serializer().writeRawBytes(new Uint8Array([1, 2]));
     * ```
     */
    writeRawBytes(bytes: Uint8Array): void;
  }

  /**
   * Deserializer for the V8 value wire format.
   *
   * `readValue` throws `ERR_NOT_IMPLEMENTED`.
   *
   */
  export class Deserializer {
    /**
     * Read the serializer header.
     *
     * @returns `true`.
     * @example
     * ```ts
     * import { Deserializer } from "node:v8";
     *
     * console.log(new Deserializer().readHeader());
     * ```
     */
    readHeader(): boolean;
    /**
     * Read a serialized value. Not implemented.
     *
     * @returns Never returns; throws `ERR_NOT_IMPLEMENTED`.
     * @example
     * ```ts
     * import { Deserializer } from "node:v8";
     *
     * const decoder = new Deserializer();
     * decoder.readHeader();
     * ```
     */
    readValue(): unknown;
    /**
     * Accept a transferred `ArrayBuffer`. No-op.
     *
     * @param id Transfer id.
     * @param arrayBuffer Buffer Node would attach.
     * @example
     * ```ts
     * import { Deserializer } from "node:v8";
     *
     * new Deserializer().transferArrayBuffer(1, new ArrayBuffer(8));
     * ```
     */
    transferArrayBuffer(id: number, arrayBuffer: ArrayBuffer): void;
    /**
     * Return the wire format version.
     *
     * @returns `0`.
     * @example
     * ```ts
     * import { Deserializer } from "node:v8";
     *
     * console.log(new Deserializer().getWireFormatVersion());
     * ```
     */
    getWireFormatVersion(): number;
    /**
     * Read a uint32.
     *
     * @returns `0`.
     * @example
     * ```ts
     * import { Deserializer } from "node:v8";
     *
     * console.log(new Deserializer().readUint32());
     * ```
     */
    readUint32(): number;
    /**
     * Read a uint64 as `[hi, lo]`.
     *
     * @returns `[0, 0]`.
     * @example
     * ```ts
     * import { Deserializer } from "node:v8";
     *
     * console.log(new Deserializer().readUint64()[1]);
     * ```
     */
    readUint64(): [number, number];
    /**
     * Read a float64.
     *
     * @returns `0`.
     * @example
     * ```ts
     * import { Deserializer } from "node:v8";
     *
     * console.log(new Deserializer().readDouble());
     * ```
     */
    readDouble(): number;
    /**
     * Read raw bytes.
     *
     * @param length Requested length.
     * @returns An empty byte view.
     * @example
     * ```ts
     * import { Deserializer } from "node:v8";
     *
     * console.log(new Deserializer().readRawBytes(4).byteLength);
     * ```
     */
    readRawBytes(length: number): Uint8Array;
  }

  /** Snapshot API. Always reports that no snapshot is being built. */
  export const startupSnapshot: StartupSnapshot;

  /**
   * Return a cached-data version tag.
   *
   * @returns `0`.
   * @example
   * ```ts
   * import { cachedDataVersionTag } from "node:v8";
   *
   * console.log(cachedDataVersionTag());
   * ```
   */
  export function cachedDataVersionTag(): number;

  /**
   * Return heap statistics with numeric fields.
   *
   * @returns Heap counters. Values are `0` because this runtime has no V8 heap sampler.
   * @example
   * ```ts
   * import { getHeapStatistics } from "node:v8";
   *
   * console.log(getHeapStatistics().heap_size_limit);
   * ```
   */
  export function getHeapStatistics(): HeapStatistics;

  /**
   * Return per-space heap statistics.
   *
   * @returns An empty array.
   * @example
   * ```ts
   * import { getHeapSpaceStatistics } from "node:v8";
   *
   * console.log(getHeapSpaceStatistics().length);
   * ```
   */
  export function getHeapSpaceStatistics(): unknown[];

  /**
   * Return code-space heap statistics.
   *
   * @returns Zeroed code counters.
   * @example
   * ```ts
   * import { getHeapCodeStatistics } from "node:v8";
   *
   * console.log(getHeapCodeStatistics().code_and_metadata_size);
   * ```
   */
  export function getHeapCodeStatistics(): HeapCodeStatistics;

  /**
   * Capture a heap snapshot. Not implemented.
   *
   * @returns Never returns; throws `ERR_NOT_IMPLEMENTED`.
   * @example
   * ```ts
   * import { getHeapStatistics } from "node:v8";
   *
   * console.log(typeof getHeapStatistics());
   * ```
   */
  export function getHeapSnapshot(): unknown;

  /**
   * Apply V8 flags. Safe no-op after validating that `flags` is a string.
   *
   * @param flags Flag string Node would pass to V8.
   * @example
   * ```ts
   * import { setFlagsFromString } from "node:v8";
   *
   * setFlagsFromString("--no-turbo");
   * ```
   */
  export function setFlagsFromString(flags: string): void;

  /**
   * Start coverage collection. No-op.
   *
   * @example
   * ```ts
   * import { takeCoverage } from "node:v8";
   *
   * takeCoverage();
   * ```
   */
  export function takeCoverage(): void;

  /**
   * Stop coverage collection. No-op.
   *
   * @example
   * ```ts
   * import { stopCoverage } from "node:v8";
   *
   * stopCoverage();
   * ```
   */
  export function stopCoverage(): void;

  /**
   * Serialize a value with the V8 wire format. Not implemented.
   *
   * @param value Value Node would serialize.
   * @returns Never returns; throws `ERR_NOT_IMPLEMENTED`.
   * @example
   * ```ts
   * import { getHeapStatistics } from "node:v8";
   *
   * console.log(getHeapStatistics().used_heap_size >= 0);
   * ```
   */
  export function serialize(value: unknown): Uint8Array;

  /**
   * Deserialize a V8 wire buffer. Not implemented.
   *
   * @param buffer Bytes produced by `serialize`.
   * @returns Never returns; throws `ERR_NOT_IMPLEMENTED`.
   * @example
   * ```ts
   * import { cachedDataVersionTag } from "node:v8";
   *
   * console.log(cachedDataVersionTag() === 0);
   * ```
   */
  export function deserialize(buffer: Uint8Array): unknown;

  /**
   * Default export of the `node:v8` module.
   *
   */
  const _default: {
    startupSnapshot: StartupSnapshot;
    Serializer: typeof Serializer;
    Deserializer: typeof Deserializer;
    cachedDataVersionTag: typeof cachedDataVersionTag;
    getHeapStatistics: typeof getHeapStatistics;
    getHeapSpaceStatistics: typeof getHeapSpaceStatistics;
    getHeapCodeStatistics: typeof getHeapCodeStatistics;
    getHeapSnapshot: typeof getHeapSnapshot;
    setFlagsFromString: typeof setFlagsFromString;
    takeCoverage: typeof takeCoverage;
    stopCoverage: typeof stopCoverage;
    serialize: typeof serialize;
    deserialize: typeof deserialize;
  };
  export default _default;
}
