/**
 * Node-compatible TLS/SSL encrypted sockets, servers, and certificate utilities
 * (`node:tls`).
 *
 * Available in both `vjs` and `vjs-lite`. Enabled by default
 * unless `--no-node-compat` is passed. Blocking `node:tls` also disables
 * the TLS capability used by `node:https`/`node:http2` (NTLS-04).
 * `SNICallback` is not supported (per-SNI selection uses `addContext()`),
 * and TLS over Unix-domain socket paths reports `ERR_NOT_IMPLEMENTED`.
 *
 * @example
 * ```ts
 * import { DEFAULT_MIN_VERSION, getCiphers } from "node:tls";
 *
 * console.log(DEFAULT_MIN_VERSION, getCiphers().length);
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:tls" {
  /**
   * Supported TLS protocol version identifiers.
   *
   * @since 0.0.0-alpha.2
   */
  export type SecureVersion = "TLSv1.3" | "TLSv1.2" | "TLSv1.1" | "TLSv1";

  /**
   * Decoded X.509 certificate metadata returned by `TLSSocket.getPeerCertificate()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PeerCertificate {
    /** Certificate subject distinguished-name fields. @since 0.0.0-alpha.2 */
    subject: Record<string, string | string[]>;
    /** Certificate issuer distinguished-name fields. @since 0.0.0-alpha.2 */
    issuer: Record<string, string | string[]>;
    /** Comma-separated Subject Alternative Name entries. @since 0.0.0-alpha.2 */
    subjectaltname?: string;
    /** Authority Information Access URIs keyed by extension name. @since 0.0.0-alpha.2 */
    infoAccess?: Record<string, string[]>;
    /** Validity start date string. @since 0.0.0-alpha.2 */
    valid_from: string;
    /** Validity expiration date string. @since 0.0.0-alpha.2 */
    valid_to: string;
    /** SHA-1 fingerprint string. @since 0.0.0-alpha.2 */
    fingerprint: string;
    /** SHA-256 fingerprint string. @since 0.0.0-alpha.2 */
    fingerprint256: string;
    /** SHA-512 fingerprint string. @since 0.0.0-alpha.2 */
    fingerprint512?: string;
    /** Hexadecimal certificate serial number. @since 0.0.0-alpha.2 */
    serialNumber: string;
    /** Raw DER-encoded certificate bytes. @since 0.0.0-alpha.2 */
    raw: Uint8Array;
  }

  /**
   * Peer certificate including the issuing certificate chain when `detailed: true`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface DetailedPeerCertificate extends PeerCertificate {
    /** Issuing CA certificate in the verified chain. @since 0.0.0-alpha.2 */
    issuerCertificate: DetailedPeerCertificate;
  }

  /**
   * Negotiated TLS cipher suite and protocol details.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CipherNameAndProtocol {
    /** OpenSSL-style cipher suite name. @since 0.0.0-alpha.2 */
    name: string;
    /** IANA standard cipher suite name. @since 0.0.0-alpha.2 */
    standardName: string;
    /** Negotiated TLS protocol version string. @since 0.0.0-alpha.2 */
    version: string;
  }

  /**
   * Opaque secure context object created by `createSecureContext()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SecureContext {
    /** Internal secure context handle. @since 0.0.0-alpha.2 */
    context: unknown;
  }

  /**
   * Options accepted by `createSecureContext()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SecureContextOptions {
    /** Trusted CA certificates (PEM string or bytes). @since 0.0.0-alpha.2 */
    ca?: string | Uint8Array | Array<string | Uint8Array>;
    /** Certificate chain(s) in PEM format. @since 0.0.0-alpha.2 */
    cert?: string | Uint8Array | Array<string | Uint8Array>;
    /** Private key(s) in PEM format. @since 0.0.0-alpha.2 */
    key?:
      | string
      | Uint8Array
      | Array<string | Uint8Array | { pem: string | Uint8Array; passphrase?: string }>;
    /** Passphrase protecting encrypted private keys or PKCS#12 bundles. @since 0.0.0-alpha.2 */
    passphrase?: string;
    /** PKCS#12 certificate/key bundle(s). @since 0.0.0-alpha.2 */
    pfx?:
      | string
      | Uint8Array
      | Array<string | Uint8Array | { buf: string | Uint8Array; passphrase?: string }>;
    /** Cipher suite specification string. @since 0.0.0-alpha.2 */
    ciphers?: string;
    /** Named ECDH curve(s). @since 0.0.0-alpha.2 */
    ecdhCurve?: string;
    /** Minimum allowed TLS version. @since 0.0.0-alpha.2 */
    minVersion?: SecureVersion;
    /** Maximum allowed TLS version. @since 0.0.0-alpha.2 */
    maxVersion?: SecureVersion;
    /** Legacy SSL/TLS method identifier. @since 0.0.0-alpha.2 */
    secureProtocol?: string;
    /** Prefer server cipher order when negotiating. @since 0.0.0-alpha.2 */
    honorCipherOrder?: boolean;
    /** Advertised ALPN protocol names. @since 0.0.0-alpha.2 */
    ALPNProtocols?: string[] | Uint8Array[] | Uint8Array;
    /** TLS session timeout in seconds. @since 0.0.0-alpha.2 */
    sessionTimeout?: number;
    /** 48-byte TLS session ticket encryption keys. @since 0.0.0-alpha.2 */
    ticketKeys?: Uint8Array;
    /** Certificate revocation list(s) in PEM format. @since 0.0.0-alpha.2 */
    crl?: string | Uint8Array | Array<string | Uint8Array>;
    /** Diffie-Hellman parameters in PEM format. @since 0.0.0-alpha.2 */
    dhparam?: string | Uint8Array;
    /** Supported signature algorithms list. @since 0.0.0-alpha.2 */
    sigalgs?: string;
  }

  /**
   * Options accepted by `new TLSSocket(socket, options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface TLSSocketOptions extends SecureContextOptions {
    /** Configure socket in TLS server mode when `true`. @since 0.0.0-alpha.2 */
    isServer?: boolean;
    /** Owning TLS server instance, if applicable. @since 0.0.0-alpha.2 */
    server?: Server;
    /** Request a client certificate during handshake. @since 0.0.0-alpha.2 */
    requestCert?: boolean;
    /** Reject peers whose certificate fails trust verification (default `true`). @since 0.0.0-alpha.2 */
    rejectUnauthorized?: boolean;
    /** Callback selecting a `SecureContext` dynamically from SNI `servername`. @since 0.0.0-alpha.2 */
    SNICallback?: (
      servername: string,
      cb: (err: Error | null, ctx?: SecureContext) => void,
    ) => void;
    /** Resumable TLS session bytes. @since 0.0.0-alpha.2 */
    session?: Uint8Array;
    /** Request OCSP stapling response from peer. @since 0.0.0-alpha.2 */
    requestOCSP?: boolean;
    /** Pre-built `SecureContext` instance. @since 0.0.0-alpha.2 */
    secureContext?: SecureContext;
  }

  /**
   * Options accepted by `createServer()` and `new Server()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface TlsOptions extends SecureContextOptions {
    /** TLS handshake timeout in milliseconds. @since 0.0.0-alpha.2 */
    handshakeTimeout?: number;
    /** Request client certificate authentication. @since 0.0.0-alpha.2 */
    requestCert?: boolean;
    /** Reject clients without valid certificates (default `true` when `requestCert` is set). @since 0.0.0-alpha.2 */
    rejectUnauthorized?: boolean;
    /** Callback selecting a `SecureContext` dynamically from SNI `servername`. @since 0.0.0-alpha.2 */
    SNICallback?: (
      servername: string,
      cb: (err: Error | null, ctx?: SecureContext) => void,
    ) => void;
    /** Disable Nagle's algorithm (`TCP_NODELAY`). @since 0.0.0-alpha.2 */
    noDelay?: boolean;
    /** Enable TCP keep-alive probes. @since 0.0.0-alpha.2 */
    keepAlive?: boolean;
    /** Allow half-open TCP sockets. @since 0.0.0-alpha.2 */
    allowHalfOpen?: boolean;
    /** Pause accepted sockets before emitting `"secureConnection"`. @since 0.0.0-alpha.2 */
    pauseOnConnect?: boolean;
    /** Pre-built `SecureContext` instance. @since 0.0.0-alpha.2 */
    secureContext?: SecureContext;
  }

  /**
   * Options accepted by `tls.connect()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ConnectionOptions extends SecureContextOptions {
    /** Remote hostname or IP address (default `"localhost"`). @since 0.0.0-alpha.2 */
    host?: string;
    /** Remote TCP port (`0..=65535`). @since 0.0.0-alpha.2 */
    port?: number;
    /** Unix socket or named pipe path. @since 0.0.0-alpha.2 */
    path?: string;
    /** SNI server name for certificate verification. @since 0.0.0-alpha.2 */
    servername?: string;
    /** Custom hostname/certificate verification callback. @since 0.0.0-alpha.2 */
    checkServerIdentity?: typeof checkServerIdentity;
    /** Reject servers with invalid certificates (default `true`). @since 0.0.0-alpha.2 */
    rejectUnauthorized?: boolean;
    /** Socket inactivity timeout in milliseconds. @since 0.0.0-alpha.2 */
    timeout?: number;
    /** Existing duplex socket to wrap with TLS. @since 0.0.0-alpha.2 */
    socket?: unknown;
    /** Pre-built `SecureContext` instance. @since 0.0.0-alpha.2 */
    secureContext?: SecureContext;
    /** Resumable TLS session bytes. @since 0.0.0-alpha.2 */
    session?: Uint8Array;
  }

  /**
   * Encrypted duplex TLS socket wrapping a TCP or duplex stream.
   *
   * @since 0.0.0-alpha.2
   */
  export class TLSSocket {
    /** Always `true` for a `TLSSocket`. @since 0.0.0-alpha.2 */
    readonly encrypted: boolean;
    /** `true` if the peer certificate passed verification. @since 0.0.0-alpha.2 */
    readonly authorized: boolean;
    /** Verification error code (`UNABLE_TO_VERIFY_LEAF_SIGNATURE`, …) when unauthorized, else `null`. @since 0.0.0-alpha.2 */
    readonly authorizationError: string | null;
    /** Negotiated ALPN protocol string, `false`, or `null`. @since 0.0.0-alpha.2 */
    readonly alpnProtocol: string | false | null;
    /** Requested SNI server name, if present. @since 0.0.0-alpha.2 */
    readonly servername?: string | false;
    /** Bound local IP address. @since 0.0.0-alpha.2 */
    readonly localAddress?: string;
    /** Bound local port. @since 0.0.0-alpha.2 */
    readonly localPort?: number;
    /** Remote peer IP address. @since 0.0.0-alpha.2 */
    readonly remoteAddress?: string;
    /** Remote peer port. @since 0.0.0-alpha.2 */
    readonly remotePort?: number;
    /** Whether `destroy()` has been called. @since 0.0.0-alpha.2 */
    readonly destroyed: boolean;
    /** Whether the socket is readable. @since 0.0.0-alpha.2 */
    readonly readable: boolean;
    /** Whether the socket is writable. @since 0.0.0-alpha.2 */
    readonly writable: boolean;

    /**
     * Wrap an existing stream or socket in TLS encryption.
     *
     * @param socket Underlying TCP socket or duplex stream.
     * @param options Optional TLS socket configuration.
     * @example
     * ```ts
     * import { Socket } from "node:net";
     * import { TLSSocket } from "node:tls";
     *
     * const raw = new Socket();
     * const tlsSocket = new TLSSocket(raw, { servername: "example.com" });
     * console.log(tlsSocket.encrypted); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(socket: unknown, options?: TLSSocketOptions);

    /**
     * Return the peer certificate object (or `{}` if none).
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com", () => {
     *   const cert = socket.getPeerCertificate(true);
     *   console.log(cert.subject, cert.issuerCertificate?.subject);
     * });
     * ```
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com", () => {
     *   console.log(socket.getPeerCertificate().fingerprint256);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    getPeerCertificate(detailed: true): DetailedPeerCertificate;
    /** Return the peer certificate object. @since 0.0.0-alpha.2 */
    getPeerCertificate(detailed?: false): PeerCertificate;
    /** Return the peer certificate object. @since 0.0.0-alpha.2 */
    getPeerCertificate(detailed?: boolean): PeerCertificate | DetailedPeerCertificate;

    /**
     * Return negotiated cipher suite and TLS version details.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com", () => {
     *   const cipher = socket.getCipher();
     *   console.log(cipher.name, cipher.version);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    getCipher(): CipherNameAndProtocol;
    /**
     * Return the negotiated TLS protocol string (for example `"TLSv1.3"`), or `null`.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com", () => {
     *   console.log(socket.getProtocol());
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    getProtocol(): string | null;
    /**
     * Return serialized TLS session data, if available.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com");
     * socket.on("session", () => {
     *   console.log(socket.getSession()?.byteLength);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    getSession(): Uint8Array | undefined;
    /**
     * Whether this connection resumed a previous TLS session. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * console.log(socket.isSessionReused());
     * ```
     */
    isSessionReused(): boolean;
    /**
     * Return this server socket's own certificate, or `{}` on clients. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * console.log(socket.getCertificate().subject);
     * ```
     */
    getCertificate(detailed?: boolean): PeerCertificate | DetailedPeerCertificate | Record<string, never>;
    /**
     * Negotiated ephemeral key-exchange group info, or `null`. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * console.log(socket.getEphemeralKeyInfo());
     * ```
     */
    getEphemeralKeyInfo(): { type: string; name: string; size?: number } | null;
    /**
     * Shared signature algorithms (this engine reports the negotiated set as empty). @since 0.0.0-alpha.2
     * @example
     * ```ts
     * console.log(socket.getSharedSigalgs());
     * ```
     */
    getSharedSigalgs(): string[];
    /**
     * Set the SNI servername before the handshake starts. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * socket.setServername("example.com");
     * ```
     */
    setServername(name: string): void;
    /**
     * Disable client-initiated renegotiation (already refused by this engine). @since 0.0.0-alpha.2
     * @example
     * ```ts
     * socket.disableRenegotiation();
     * ```
     */
    disableRenegotiation(): void;
    /**
     * Export keying material; reports `ERR_NOT_IMPLEMENTED` via the callback on this engine. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * socket.exportKeyingMaterial("label", ctx, 32, (err, material) => console.log(material));
     * ```
     */
    exportKeyingMaterial(
      label: string,
      context: Uint8Array,
      length: number,
      callback: (err: Error | null, material?: Uint8Array) => void,
    ): void;
    /**
     * Export keying material (length-first form). @since 0.0.0-alpha.2
     * @example
     * ```ts
     * socket.exportKeyingMaterial("label", ctx, 32, (err, material) => console.log(material));
     * ```
     */
    exportKeyingMaterial(
      length: number,
      label: string,
      context: Uint8Array,
      callback: (err: Error | null, material?: Uint8Array) => void,
    ): void;
    /**
     * Enable or disable `TCP_NODELAY` on the underlying socket. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * socket.setNoDelay(true);
     * ```
     */
    setNoDelay(noDelay?: boolean): this;
    /**
     * Enable or disable TCP keep-alive probes on the underlying socket. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * socket.setKeepAlive(true, 10000);
     * ```
     */
    setKeepAlive(enable?: boolean, initialDelay?: number): this;
    /**
     * Keep the event loop active while the socket is open. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * socket.ref();
     * ```
     */
    ref(): this;
    /**
     * Allow the event loop to exit if this socket is the only active handle. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * socket.unref();
     * ```
     */
    unref(): this;
    /**
     * Close the socket after pending writes drain. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * socket.destroySoon();
     * ```
     */
    destroySoon(): void;
    /**
     * Send TCP RST and destroy the socket immediately. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * socket.resetAndDestroy();
     * ```
     */
    resetAndDestroy(): this;
    /**
     * Initiate TLS renegotiation where supported.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com", () => {
     *   socket.renegotiate({ rejectUnauthorized: true }, (err) => {
     *     if (err) console.error(err);
     *   });
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    renegotiate(
      options: { rejectUnauthorized?: boolean; requestCert?: boolean },
      callback: (err: Error | null) => void,
    ): boolean | undefined;
    /**
     * Configure maximum plaintext fragment size per TLS record.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com");
     * socket.setMaxSendFragment(1024);
     * ```
     * @since 0.0.0-alpha.2
     */
    setMaxSendFragment(size: number): boolean;
    /**
     * Set socket inactivity timeout in milliseconds.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com");
     * socket.setTimeout(5000, () => socket.destroy());
     * ```
     * @since 0.0.0-alpha.2
     */
    setTimeout(timeout: number, callback?: () => void): this;
    /**
     * Write encrypted data to the socket.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com", () => {
     *   socket.write("GET / HTTP/1.1\r\nHost: example.com\r\n\r\n");
     * });
     * ```
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com", () => {
     *   socket.write("PING\r\n", "utf8", () => console.log("sent"));
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    write(chunk: string | Uint8Array, callback?: (err?: Error | null) => void): boolean;
    /** Write string data with encoding to the socket. @since 0.0.0-alpha.2 */
    write(chunk: string, encoding: string, callback?: (err?: Error | null) => void): boolean;
    /**
     * Half-close the TLS socket.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com", () => {
     *   socket.end();
     * });
     * ```
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com", () => {
     *   socket.end("QUIT\r\n", () => console.log("closed"));
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    end(callback?: () => void): this;
    /** Write a final chunk and half-close the TLS socket. @since 0.0.0-alpha.2 */
    end(chunk: string | Uint8Array, callback?: () => void): this;
    /**
     * Destroy the TLS socket immediately.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com");
     * socket.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(error?: Error): this;
    /**
     * Pause `"data"` event emission.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com");
     * socket.pause();
     * ```
     * @since 0.0.0-alpha.2
     */
    pause(): this;
    /**
     * Resume `"data"` event emission.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com");
     * socket.pause().resume();
     * ```
     * @since 0.0.0-alpha.2
     */
    resume(): this;
    /**
     * Set encoding for decoded `"data"` chunks.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com");
     * socket.setEncoding("utf8");
     * ```
     * @since 0.0.0-alpha.2
     */
    setEncoding(encoding?: string): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com");
     * socket.on("data", (chunk) => console.log(chunk));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com");
     * socket.once("secureConnect", () => console.log("TLS ready"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com");
     * const onData = (chunk: unknown) => console.log(chunk);
     * socket.on("data", onData).off("data", onData);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com");
     * socket.on("custom", (msg) => console.log(msg));
     * socket.emit("custom", "ready");
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
    /**
     * Iterate asynchronously over decrypted chunks.
     *
     * @example
     * ```ts
     * import { connect } from "node:tls";
     *
     * const socket = connect(443, "example.com");
     * for await (const chunk of socket) {
     *   console.log(chunk);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncIterator](): AsyncIterableIterator<any>;
  }

  /**
   * TLS-enabled TCP server accepting inbound `TLSSocket` connections.
   *
   * @since 0.0.0-alpha.2
   */
  export class Server {
    /** `true` while the server is listening. @since 0.0.0-alpha.2 */
    readonly listening: boolean;

    /**
     * Construct a `tls.Server` with an optional `"secureConnection"` listener.
     *
     * @param secureConnectionListener Callback invoked with each authenticated `TLSSocket`.
     * @example
     * ```ts
     * import { Server } from "node:tls";
     *
     * const server = new Server((socket) => {
     *   socket.end("hello\n");
     * });
     * ```
     * @example
     * ```ts
     * import { Server } from "node:tls";
     *
     * const server = new Server({ key: "...", cert: "..." }, (socket) => {
     *   socket.end("secure\n");
     * });
     * server.listen(0, "127.0.0.1");
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(secureConnectionListener?: (socket: TLSSocket) => void);
    /**
     * Construct a `tls.Server` with explicit `options` and optional listener.
     *
     * @param options TLS server certificates and handshake options.
     * @param secureConnectionListener Callback invoked with each authenticated `TLSSocket`.
     * @since 0.0.0-alpha.2
     */
    constructor(
      options: TlsOptions,
      secureConnectionListener?: (socket: TLSSocket) => void,
    );

    /**
     * Start listening for TLS connections on `port`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.listen(8443, "127.0.0.1", () => console.log("listening"));
     * ```
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.listen({ port: 0, host: "127.0.0.1" }, () => console.log(server.address()));
     * ```
     * @since 0.0.0-alpha.2
     */
    listen(port?: number, hostname?: string, listeningListener?: () => void): this;
    /** Start listening on `port` with optional listener. @since 0.0.0-alpha.2 */
    listen(port?: number, listeningListener?: () => void): this;
    /** Start listening using explicit options. @since 0.0.0-alpha.2 */
    listen(options: { port?: number; host?: string; backlog?: number; path?: string }, listeningListener?: () => void): this;
    /**
     * Stop accepting new TLS connections.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." }).listen(0);
     * server.close(() => console.log("closed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    close(callback?: (err?: Error) => void): this;
    /**
     * Return bound local address metadata or `null`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." }).listen(0, "127.0.0.1", () => {
     *   console.log(server.address());
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    address(): { address: string; family: string; port: number } | string | null;
    /** Maximum concurrent TLS connections accepted by this server. @since 0.0.0-alpha.2 */
    maxConnections: number;
    /**
     * Asynchronously retrieve the current number of active connections. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * server.getConnections((err, count) => console.log(count));
     * ```
     */
    getConnections(cb: (error: Error | null, count: number) => void): this;
    /**
     * Immediately destroy all open connections handled by this server. @since 0.0.0-alpha.2
     * @example
     * ```ts
     * server.closeAllConnections();
     * ```
     */
    closeAllConnections(): void;
    /**
     * Register an SNI hostname-specific `SecureContextOptions`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.addContext("api.example.com", { key: "...", cert: "..." });
     * ```
     * @since 0.0.0-alpha.2
     */
    addContext(hostname: string, context: SecureContextOptions): void;
    /**
     * Replace the server's default TLS credentials and options.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.setSecureContext({ key: "...", cert: "..." });
     * ```
     * @since 0.0.0-alpha.2
     */
    setSecureContext(options: SecureContextOptions): void;
    /**
     * Return the current 48-byte TLS session ticket keys.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * const keys = server.getTicketKeys();
     * console.log(keys.byteLength); // 48
     * ```
     * @since 0.0.0-alpha.2
     */
    getTicketKeys(): Uint8Array;
    /**
     * Replace the 48-byte TLS session ticket keys.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.setTicketKeys(new Uint8Array(48));
     * ```
     * @since 0.0.0-alpha.2
     */
    setTicketKeys(keys: Uint8Array): void;
    /**
     * Keep the event loop active while listening.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." }).listen(0);
     * server.unref().ref();
     * ```
     * @since 0.0.0-alpha.2
     */
    ref(): this;
    /**
     * Allow the event loop to exit if the server is the only active handle.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." }).listen(0);
     * server.unref();
     * ```
     * @since 0.0.0-alpha.2
     */
    unref(): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.on("secureConnection", (socket) => socket.end("ok\n"));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.once("listening", () => console.log("TLS server listening"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * const onErr = (err: Error) => console.error(err);
     * server.on("tlsClientError", onErr).off("tlsClientError", onErr);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.on("keylog", (line) => console.log(line));
     * server.emit("keylog", new Uint8Array());
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
    /**
     * Close the server asynchronously when disposed via `await using`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:tls";
     *
     * {
     *   await using server = createServer({ key: "...", cert: "..." }).listen(0);
     *   console.log(server.address());
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /** Default cipher suite specification string. @since 0.0.0-alpha.2 */
  export const DEFAULT_CIPHERS: string;
  /** Default ECDH curve name. @since 0.0.0-alpha.2 */
  export const DEFAULT_ECDH_CURVE: string;
  /** Default maximum supported TLS version. @since 0.0.0-alpha.2 */
  export const DEFAULT_MAX_VERSION: SecureVersion;
  /** Default minimum supported TLS version. @since 0.0.0-alpha.2 */
  export const DEFAULT_MIN_VERSION: SecureVersion;
  /** Bundled PEM-encoded root CA certificates trusted by default. @since 0.0.0-alpha.2 */
  export const rootCertificates: readonly string[];

  /**
   * Verify that `cert` is valid for `hostname` according to RFC 6125 / SAN rules.
   *
   * @param hostname Expected server hostname or IP address.
   * @param cert Peer certificate metadata to verify.
   * @returns `undefined` when valid, or an `Error` describing the mismatch.
   * @example
   * ```ts
   * import { checkServerIdentity, connect } from "node:tls";
   *
   * const socket = connect(443, "example.com", () => {
   *   const err = checkServerIdentity("example.com", socket.getPeerCertificate());
   *   console.log(err === undefined);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function checkServerIdentity(hostname: string, cert: PeerCertificate): Error | undefined;

  /**
   * Open an encrypted TLS client connection using `options`.
   *
   * @param options TLS connection options.
   * @param secureConnectListener Optional `"secureConnect"` listener.
   * @returns Connected `TLSSocket`.
   * @example
   * ```ts
   * import { connect } from "node:tls";
   *
   * const socket = connect({ host: "example.com", port: 443, servername: "example.com" }, () => {
   *   console.log("authorized:", socket.authorized);
   *   socket.end();
   * });
   * ```
   * @example
   * ```ts
   * import { connect } from "node:tls";
   *
   * const socket = connect(443, "example.com", { minVersion: "TLSv1.2" }, () => {
   *   console.log(socket.getProtocol());
   * });
   * ```
   * @example
   * ```ts
   * import { connect } from "node:tls";
   *
   * const socket = connect(8443, { rejectUnauthorized: false }, () => {
   *   socket.end("hello\n");
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function connect(
    options: ConnectionOptions,
    secureConnectListener?: () => void,
  ): TLSSocket;
  /**
   * Open an encrypted TLS client connection to `port` and optional `host`.
   *
   * @param port Remote TCP port.
   * @param host Remote hostname or IP address.
   * @param options Optional TLS connection options.
   * @param secureConnectListener Optional `"secureConnect"` listener.
   * @returns Connected `TLSSocket`.
   * @since 0.0.0-alpha.2
   */
  export function connect(
    port: number,
    host?: string,
    options?: ConnectionOptions,
    secureConnectListener?: () => void,
  ): TLSSocket;
  /**
   * Open an encrypted TLS client connection to `port` on localhost with `options`.
   *
   * @param port Remote TCP port.
   * @param options Optional TLS connection options.
   * @param secureConnectListener Optional `"secureConnect"` listener.
   * @returns Connected `TLSSocket`.
   * @since 0.0.0-alpha.2
   */
  export function connect(
    port: number,
    options?: ConnectionOptions,
    secureConnectListener?: () => void,
  ): TLSSocket;

  /**
   * Create a reusable `SecureContext` from PEM certificates, keys, and TLS policy.
   *
   * @param options Secure context configuration.
   * @returns Initialized `SecureContext`.
   * @example
   * ```ts
   * import { createSecureContext } from "node:tls";
   *
   * const ctx = createSecureContext({ minVersion: "TLSv1.2", maxVersion: "TLSv1.3" });
   * console.log(ctx.context !== undefined);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createSecureContext(options?: SecureContextOptions): SecureContext;

  /**
   * Create a new TLS `Server`.
   *
   * @param secureConnectionListener Optional `"secureConnection"` listener.
   * @returns New `tls.Server` instance.
   * @example
   * ```ts
   * import { createServer } from "node:tls";
   *
   * const server = createServer((socket) => {
   *   socket.end("connected\n");
   * });
   * ```
   * @example
   * ```ts
   * import { createServer } from "node:tls";
   *
   * const server = createServer({ key: "...", cert: "...", minVersion: "TLSv1.2" }, (socket) => {
   *   socket.end("ok\n");
   * });
   * server.listen(0, "127.0.0.1");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createServer(secureConnectionListener?: (socket: TLSSocket) => void): Server;
  /**
   * Create a new TLS `Server` with explicit `options`.
   *
   * @param options TLS server configuration.
   * @param secureConnectionListener Optional `"secureConnection"` listener.
   * @returns New `tls.Server` instance.
   * @since 0.0.0-alpha.2
   */
  export function createServer(
    options: TlsOptions,
    secureConnectionListener?: (socket: TLSSocket) => void,
  ): Server;

  /**
   * Return the list of supported TLS cipher suite names in lowercase.
   *
   * @returns Array of cipher suite names.
   * @example
   * ```ts
   * import { getCiphers } from "node:tls";
   *
   * console.log(getCiphers().slice(0, 5));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getCiphers(): string[];

  /**
   * Default export mirroring `node:tls` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Default cipher string. @since 0.0.0-alpha.2 */
    readonly DEFAULT_CIPHERS: string;
    /** Default ECDH curve. @since 0.0.0-alpha.2 */
    readonly DEFAULT_ECDH_CURVE: string;
    /** Default maximum TLS version. @since 0.0.0-alpha.2 */
    readonly DEFAULT_MAX_VERSION: SecureVersion;
    /** Default minimum TLS version. @since 0.0.0-alpha.2 */
    readonly DEFAULT_MIN_VERSION: SecureVersion;
    /** `Server` constructor. @since 0.0.0-alpha.2 */
    Server: typeof Server;
    /** `TLSSocket` constructor. @since 0.0.0-alpha.2 */
    TLSSocket: typeof TLSSocket;
    /** Verify certificate SAN/CN against hostname. @since 0.0.0-alpha.2 */
    checkServerIdentity: typeof checkServerIdentity;
    /** Open a TLS client connection. @since 0.0.0-alpha.2 */
    connect: typeof connect;
    /** Create a `SecureContext`. @since 0.0.0-alpha.2 */
    createSecureContext: typeof createSecureContext;
    /** Create a TLS server. @since 0.0.0-alpha.2 */
    createServer: typeof createServer;
    /** Return supported cipher suite names. @since 0.0.0-alpha.2 */
    getCiphers: typeof getCiphers;
    /** Bundled root CA certificates. @since 0.0.0-alpha.2 */
    readonly rootCertificates: readonly string[];
  };
  /**
   * Default export object providing the `node:tls` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
