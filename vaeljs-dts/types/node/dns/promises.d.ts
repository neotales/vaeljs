/**
 * Node-compatible promise-based DNS resolution and `Resolver` APIs
 * (`node:dns/promises`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes on native targets
 * (excluded from `vjs-lite` wasm32 builds). Enabled by default
 * unless `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { lookup, resolve4 } from "node:dns/promises";
 *
 * const entry = await lookup("localhost");
 * console.log(entry.address, entry.family);
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:dns/promises" {
  /**
   * Independent promise-based DNS resolver instance.
   *
   * @since 0.0.0-alpha.2
   */
  export class Resolver {
    /**
     * Construct a promise-based DNS `Resolver`.
     *
     * @param options Optional timeout and retry configuration. `tries` accepts values `1..=2147483647` and is capped internally at `32` rounds per query (see `ResolverOptions` in `node:dns`).
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver({ timeout: 2000, tries: 2 });
     * resolver.setServers(["1.1.1.1"]);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: import("node:dns").ResolverOptions);

    /**
     * Cancel all outstanding DNS queries on this resolver.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * const query = resolver.resolve4("example.com").catch(() => []);
     * resolver.cancel();
     * await query;
     * ```
     * @since 0.0.0-alpha.2
     */
    cancel(): void;
    /**
     * Return the list of configured DNS server IP addresses.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * console.log(resolver.getServers());
     * ```
     * @since 0.0.0-alpha.2
     */
    getServers(): string[];
    /**
     * Set the DNS server IP addresses used by this resolver.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * resolver.setServers(["8.8.8.8", "1.1.1.1"]);
     * ```
     * @since 0.0.0-alpha.2
     */
    setServers(servers: readonly string[]): void;
    /**
     * Set local source IPv4/IPv6 addresses for outgoing DNS queries.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * resolver.setLocalAddress("0.0.0.0");
     * ```
     * @since 0.0.0-alpha.2
     */
    setLocalAddress(ipv4?: string, ipv6?: string): void;
    /**
     * Resolve DNS records of `rrtype` (default `"A"`) for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * console.log(await resolver.resolve("example.com"));
     * ```
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * console.log(await resolver.resolve("example.com", "MX"));
     * ```
     * @since 0.0.0-alpha.2
     */
    resolve(hostname: string, rrtype?: string): Promise<unknown>;
    /**
     * Resolve IPv4 (`A`) records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * const ips = await resolver.resolve4("example.com");
     * console.log(ips);
     * ```
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * const records = await resolver.resolve4("example.com", { ttl: true });
     * console.log(records);
     * ```
     * @since 0.0.0-alpha.2
     */
    resolve4(hostname: string): Promise<string[]>;
    /** Resolve IPv4 (`A`) records with TTL metadata when `options.ttl` is `true`. @since 0.0.0-alpha.2 */
    resolve4(
      hostname: string,
      options: import("node:dns").ResolveOptions & { ttl: true },
    ): Promise<import("node:dns").RecordWithTtl[]>;
    /** Resolve IPv4 (`A`) records with options for `hostname`. @since 0.0.0-alpha.2 */
    resolve4(
      hostname: string,
      options?: import("node:dns").ResolveOptions,
    ): Promise<string[] | import("node:dns").RecordWithTtl[]>;
    /**
     * Resolve IPv6 (`AAAA`) records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * const ips = await resolver.resolve6("example.com");
     * console.log(ips);
     * ```
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * const records = await resolver.resolve6("example.com", { ttl: true });
     * console.log(records);
     * ```
     * @since 0.0.0-alpha.2
     */
    resolve6(hostname: string): Promise<string[]>;
    /** Resolve IPv6 (`AAAA`) records with TTL metadata when `options.ttl` is `true`. @since 0.0.0-alpha.2 */
    resolve6(
      hostname: string,
      options: import("node:dns").ResolveOptions & { ttl: true },
    ): Promise<import("node:dns").RecordWithTtl[]>;
    /** Resolve IPv6 (`AAAA`) records with options for `hostname`. @since 0.0.0-alpha.2 */
    resolve6(
      hostname: string,
      options?: import("node:dns").ResolveOptions,
    ): Promise<string[] | import("node:dns").RecordWithTtl[]>;
    /**
     * Resolve `ANY` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * console.log(await resolver.resolveAny("example.com"));
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveAny(hostname: string): Promise<import("node:dns").AnyRecord[]>;
    /**
     * Resolve `CAA` records for `hostname`.
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     * const resolver = new Resolver();
     * console.log(await resolver.resolveCaa("example.com"));
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveCaa(hostname: string): Promise<import("node:dns").CaaRecord[]>;
    /**
     * Resolve `CNAME` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * console.log(await resolver.resolveCname("www.example.com"));
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveCname(hostname: string): Promise<string[]>;
    /**
     * Resolve `MX` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * console.log(await resolver.resolveMx("example.com"));
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveMx(hostname: string): Promise<import("node:dns").MxRecord[]>;
    /**
     * Resolve `NAPTR` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * console.log(await resolver.resolveNaptr("example.com"));
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveNaptr(hostname: string): Promise<import("node:dns").NaptrRecord[]>;
    /**
     * Resolve `NS` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * console.log(await resolver.resolveNs("example.com"));
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveNs(hostname: string): Promise<string[]>;
    /**
     * Resolve `PTR` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * console.log(await resolver.resolvePtr("1.0.0.127.in-addr.arpa"));
     * ```
     * @since 0.0.0-alpha.2
     */
    resolvePtr(hostname: string): Promise<string[]>;
    /**
     * Resolve `SOA` record for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * const soa = await resolver.resolveSoa("example.com");
     * console.log(soa.nsname, soa.serial);
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveSoa(hostname: string): Promise<import("node:dns").SoaRecord>;
    /**
     * Resolve `SRV` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * console.log(await resolver.resolveSrv("_xmpp._tcp.example.com"));
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveSrv(hostname: string): Promise<import("node:dns").SrvRecord[]>;
    /**
     * Resolve `TLSA` records for `hostname`.
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     * const resolver = new Resolver();
     * console.log(await resolver.resolveTlsa("_443._tcp.example.com"));
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveTlsa(hostname: string): Promise<import("node:dns").TlsaRecord[]>;
    /**
     * Resolve `TXT` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * console.log(await resolver.resolveTxt("example.com"));
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveTxt(hostname: string): Promise<string[][]>;
    /**
     * Reverse-resolve IP address `ip` to hostnames.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns/promises";
     *
     * const resolver = new Resolver();
     * console.log(await resolver.reverse("127.0.0.1"));
     * ```
     * @since 0.0.0-alpha.2
     */
    reverse(ip: string): Promise<string[]>;
  }

  /** DNS error code: address family not supported. @since 0.0.0-alpha.2 */
  export const BADFAMILY: string;
  /** DNS error code: invalid flags passed to query. @since 0.0.0-alpha.2 */
  export const BADFLAGS: string;
  /** DNS error code: invalid hints value. @since 0.0.0-alpha.2 */
  export const BADHINTS: string;
  /** DNS error code: malformed hostname. @since 0.0.0-alpha.2 */
  export const BADNAME: string;
  /** DNS error code: malformed DNS query. @since 0.0.0-alpha.2 */
  export const BADQUERY: string;
  /** DNS error code: malformed DNS reply. @since 0.0.0-alpha.2 */
  export const BADRESP: string;
  /** DNS error code: malformed IP string. @since 0.0.0-alpha.2 */
  export const BADSTR: string;
  /** DNS error code: query cancelled. @since 0.0.0-alpha.2 */
  export const CANCELLED: string;
  /** DNS error code: could not contact DNS servers. @since 0.0.0-alpha.2 */
  export const CONNREFUSED: string;
  /** DNS error code: channel is being destroyed. @since 0.0.0-alpha.2 */
  export const DESTRUCTION: string;
  /** DNS error code: end of file. @since 0.0.0-alpha.2 */
  export const EOF: string;
  /** DNS error code: error reading configuration file. @since 0.0.0-alpha.2 */
  export const FILE: string;
  /** DNS error code: DNS server reports query format error. @since 0.0.0-alpha.2 */
  export const FORMERR: string;
  /** DNS error code: error loading `iphlpapi.dll` on Windows. @since 0.0.0-alpha.2 */
  export const LOADIPHLPAPI: string;
  /** DNS error code: DNS server returned no data. @since 0.0.0-alpha.2 */
  export const NODATA: string;
  /** DNS error code: out of memory. @since 0.0.0-alpha.2 */
  export const NOMEM: string;
  /** DNS error code: non-existent host name. @since 0.0.0-alpha.2 */
  export const NONAME: string;
  /** DNS error code: domain name not found (`ENOTFOUND`). @since 0.0.0-alpha.2 */
  export const NOTFOUND: string;
  /** DNS error code: DNS server does not implement requested operation. @since 0.0.0-alpha.2 */
  export const NOTIMP: string;
  /** DNS error code: resolver library not initialized. @since 0.0.0-alpha.2 */
  export const NOTINITIALIZED: string;
  /** DNS error code: DNS server refused query. @since 0.0.0-alpha.2 */
  export const REFUSED: string;
  /** DNS error code: DNS server returned general failure. @since 0.0.0-alpha.2 */
  export const SERVFAIL: string;
  /** DNS error code: timeout contacting DNS servers. @since 0.0.0-alpha.2 */
  export const TIMEOUT: string;
  /** DNS error code: error finding network parameters on Windows. @since 0.0.0-alpha.2 */
  export const ADDRGETNETWORKPARAMS: string;

  /**
   * Return the default result ordering used by `lookup()`.
   *
   * @example
   * ```ts
   * import { getDefaultResultOrder } from "node:dns/promises";
   *
   * console.log(getDefaultResultOrder());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getDefaultResultOrder(): import("node:dns").ResultOrder;

  /**
   * Set the default result ordering used by `lookup()`.
   *
   * @example
   * ```ts
   * import { setDefaultResultOrder } from "node:dns/promises";
   *
   * setDefaultResultOrder("verbatim");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setDefaultResultOrder(order: import("node:dns").ResultOrder): void;

  /**
   * Return the array of configured DNS server IP strings.
   *
   * @example
   * ```ts
   * import { getServers } from "node:dns/promises";
   *
   * console.log(getServers());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getServers(): string[];

  /**
   * Replace the array of configured DNS server IP strings.
   *
   * @example
   * ```ts
   * import { setServers } from "node:dns/promises";
   *
   * setServers(["1.1.1.1", "8.8.8.8"]);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setServers(servers: readonly string[]): void;

  /**
   * Resolve `hostname` into all matching addresses via OS `getaddrinfo`.
   *
   * @param hostname Hostname or IP literal.
   * @param options Lookup options with `all: true`.
   * @returns Promise resolving to an array of `LookupAddress` objects.
   * @example
   * ```ts
   * import { lookup } from "node:dns/promises";
   *
   * const addresses = await lookup("localhost", { all: true });
   * console.log(addresses);
   * ```
   * @example
   * ```ts
   * import { lookup } from "node:dns/promises";
   *
   * const { address, family } = await lookup("localhost", 4);
   * console.log(address, family);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function lookup(
    hostname: string,
    options: import("node:dns").LookupOptions & { all: true },
  ): Promise<import("node:dns").LookupAddress[]>;
  /**
   * Resolve `hostname` into the first matching `{ address, family }` via OS `getaddrinfo`.
   *
   * @param hostname Hostname or IP literal.
   * @param options Optional family integer or `LookupOptions`.
   * @returns Promise resolving to a `LookupAddress`.
   * @since 0.0.0-alpha.2
   */
  export function lookup(
    hostname: string,
    options?: number | import("node:dns").LookupOptions,
  ): Promise<import("node:dns").LookupAddress>;

  /**
   * Reverse-resolve `(address, port)` to `{ hostname, service }` via the OS
   * services database. Loopback reports `localhost`; other addresses are
   * returned numerically (no PTR reverse lookup).
   *
   * @param address IPv4 or IPv6 address string.
   * @param port Numeric port (`0..=65535`).
   * @returns Promise resolving to `{ hostname, service }`.
   * @example
   * ```ts
   * import { lookupService } from "node:dns/promises";
   *
   * const info = await lookupService("127.0.0.1", 80);
   * console.log(info.hostname, info.service);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function lookupService(
    address: string,
    port: number,
  ): Promise<{ hostname: string; service: string }>;

  /**
   * Resolve DNS records of `rrtype` (default `"A"`) for `hostname`.
   *
   * @example
   * ```ts
   * import { resolve } from "node:dns/promises";
   *
   * console.log(await resolve("example.com"));
   * ```
   * @example
   * ```ts
   * import { resolve } from "node:dns/promises";
   *
   * console.log(await resolve("example.com", "TXT"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolve(hostname: string, rrtype?: string): Promise<unknown>;

  /**
   * Resolve IPv4 (`A`) records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolve4 } from "node:dns/promises";
   *
   * console.log(await resolve4("example.com"));
   * ```
   * @example
   * ```ts
   * import { resolve4 } from "node:dns/promises";
   *
   * console.log(await resolve4("example.com", { ttl: true }));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolve4(hostname: string): Promise<string[]>;
  /** Resolve IPv4 (`A`) records with TTL metadata when `options.ttl` is `true`. @since 0.0.0-alpha.2 */
  export function resolve4(
    hostname: string,
    options: import("node:dns").ResolveOptions & { ttl: true },
  ): Promise<import("node:dns").RecordWithTtl[]>;
  /** Resolve IPv4 (`A`) records with options for `hostname`. @since 0.0.0-alpha.2 */
  export function resolve4(
    hostname: string,
    options?: import("node:dns").ResolveOptions,
  ): Promise<string[] | import("node:dns").RecordWithTtl[]>;

  /**
   * Resolve IPv6 (`AAAA`) records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolve6 } from "node:dns/promises";
   *
   * console.log(await resolve6("example.com"));
   * ```
   * @example
   * ```ts
   * import { resolve6 } from "node:dns/promises";
   *
   * console.log(await resolve6("example.com", { ttl: true }));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolve6(hostname: string): Promise<string[]>;
  /** Resolve IPv6 (`AAAA`) records with TTL metadata when `options.ttl` is `true`. @since 0.0.0-alpha.2 */
  export function resolve6(
    hostname: string,
    options: import("node:dns").ResolveOptions & { ttl: true },
  ): Promise<import("node:dns").RecordWithTtl[]>;
  /** Resolve IPv6 (`AAAA`) records with options for `hostname`. @since 0.0.0-alpha.2 */
  export function resolve6(
    hostname: string,
    options?: import("node:dns").ResolveOptions,
  ): Promise<string[] | import("node:dns").RecordWithTtl[]>;

  /**
   * Resolve `ANY` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveAny } from "node:dns/promises";
   *
   * console.log(await resolveAny("example.com"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveAny(hostname: string): Promise<import("node:dns").AnyRecord[]>;
  /**
   * Resolve `CAA` records for `hostname`.
   * @example
   * ```ts
   * import { resolveCaa } from "node:dns/promises";
   * console.log(await resolveCaa("example.com"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveCaa(hostname: string): Promise<import("node:dns").CaaRecord[]>;
  /**
   * Resolve `CNAME` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveCname } from "node:dns/promises";
   *
   * console.log(await resolveCname("www.example.com"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveCname(hostname: string): Promise<string[]>;
  /**
   * Resolve `MX` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveMx } from "node:dns/promises";
   *
   * console.log(await resolveMx("example.com"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveMx(hostname: string): Promise<import("node:dns").MxRecord[]>;
  /**
   * Resolve `NAPTR` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveNaptr } from "node:dns/promises";
   *
   * console.log(await resolveNaptr("example.com"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveNaptr(hostname: string): Promise<import("node:dns").NaptrRecord[]>;
  /**
   * Resolve `NS` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveNs } from "node:dns/promises";
   *
   * console.log(await resolveNs("example.com"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveNs(hostname: string): Promise<string[]>;
  /**
   * Resolve `PTR` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolvePtr } from "node:dns/promises";
   *
   * console.log(await resolvePtr("1.0.0.127.in-addr.arpa"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolvePtr(hostname: string): Promise<string[]>;
  /**
   * Resolve `SOA` record for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveSoa } from "node:dns/promises";
   *
   * const soa = await resolveSoa("example.com");
   * console.log(soa.nsname, soa.serial);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveSoa(hostname: string): Promise<import("node:dns").SoaRecord>;
  /**
   * Resolve `SRV` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveSrv } from "node:dns/promises";
   *
   * console.log(await resolveSrv("_xmpp._tcp.example.com"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveSrv(hostname: string): Promise<import("node:dns").SrvRecord[]>;
  /**
   * Resolve `TLSA` records for `hostname`.
   * @example
   * ```ts
   * import { resolveTlsa } from "node:dns/promises";
   * console.log(await resolveTlsa("_443._tcp.example.com"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveTlsa(hostname: string): Promise<import("node:dns").TlsaRecord[]>;
  /**
   * Resolve `TXT` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveTxt } from "node:dns/promises";
   *
   * console.log(await resolveTxt("example.com"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveTxt(hostname: string): Promise<string[][]>;
  /**
   * Reverse-resolve IP address `ip` to hostnames.
   *
   * @example
   * ```ts
   * import { reverse } from "node:dns/promises";
   *
   * console.log(await reverse("127.0.0.1"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function reverse(ip: string): Promise<string[]>;

  /**
   * Default export mirroring `node:dns/promises` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Error constant `BADFAMILY`. @since 0.0.0-alpha.2 */
    readonly BADFAMILY: string;
    /** Error constant `BADFLAGS`. @since 0.0.0-alpha.2 */
    readonly BADFLAGS: string;
    /** Error constant `BADHINTS`. @since 0.0.0-alpha.2 */
    readonly BADHINTS: string;
    /** Error constant `BADNAME`. @since 0.0.0-alpha.2 */
    readonly BADNAME: string;
    /** Error constant `BADQUERY`. @since 0.0.0-alpha.2 */
    readonly BADQUERY: string;
    /** Error constant `BADRESP`. @since 0.0.0-alpha.2 */
    readonly BADRESP: string;
    /** Error constant `BADSTR`. @since 0.0.0-alpha.2 */
    readonly BADSTR: string;
    /** Error constant `CANCELLED`. @since 0.0.0-alpha.2 */
    readonly CANCELLED: string;
    /** Error constant `CONNREFUSED`. @since 0.0.0-alpha.2 */
    readonly CONNREFUSED: string;
    /** Error constant `DESTRUCTION`. @since 0.0.0-alpha.2 */
    readonly DESTRUCTION: string;
    /** Error constant `EOF`. @since 0.0.0-alpha.2 */
    readonly EOF: string;
    /** Error constant `FILE`. @since 0.0.0-alpha.2 */
    readonly FILE: string;
    /** Error constant `FORMERR`. @since 0.0.0-alpha.2 */
    readonly FORMERR: string;
    /** Error constant `LOADIPHLPAPI`. @since 0.0.0-alpha.2 */
    readonly LOADIPHLPAPI: string;
    /** Error constant `NODATA`. @since 0.0.0-alpha.2 */
    readonly NODATA: string;
    /** Error constant `NOMEM`. @since 0.0.0-alpha.2 */
    readonly NOMEM: string;
    /** Error constant `NONAME`. @since 0.0.0-alpha.2 */
    readonly NONAME: string;
    /** Error constant `NOTFOUND`. @since 0.0.0-alpha.2 */
    readonly NOTFOUND: string;
    /** Error constant `NOTIMP`. @since 0.0.0-alpha.2 */
    readonly NOTIMP: string;
    /** Error constant `NOTINITIALIZED`. @since 0.0.0-alpha.2 */
    readonly NOTINITIALIZED: string;
    /** Error constant `REFUSED`. @since 0.0.0-alpha.2 */
    readonly REFUSED: string;
    /** `Resolver` constructor. @since 0.0.0-alpha.2 */
    Resolver: typeof Resolver;
    /** Error constant `SERVFAIL`. @since 0.0.0-alpha.2 */
    readonly SERVFAIL: string;
    /** Error constant `TIMEOUT`. @since 0.0.0-alpha.2 */
    readonly TIMEOUT: string;
    /** Error constant `ADDRGETNETWORKPARAMS`. @since 0.0.0-alpha.2 */
    readonly ADDRGETNETWORKPARAMS: string;
    /** Get default `lookup()` result order. @since 0.0.0-alpha.2 */
    getDefaultResultOrder: typeof getDefaultResultOrder;
    /** Get configured DNS servers. @since 0.0.0-alpha.2 */
    getServers: typeof getServers;
    /** Resolve hostname via OS `getaddrinfo`. @since 0.0.0-alpha.2 */
    lookup: typeof lookup;
    /** Reverse-resolve address and port via the OS services database. @since 0.0.0-alpha.2 */
    lookupService: typeof lookupService;
    /** Resolve DNS records by type. @since 0.0.0-alpha.2 */
    resolve: typeof resolve;
    /** Resolve IPv4 (`A`) records. @since 0.0.0-alpha.2 */
    resolve4: typeof resolve4;
    /** Resolve IPv6 (`AAAA`) records. @since 0.0.0-alpha.2 */
    resolve6: typeof resolve6;
    /** Resolve `ANY` records. @since 0.0.0-alpha.2 */
    resolveAny: typeof resolveAny;
    /** Resolve `CAA` records. @since 0.0.0-alpha.2 */
    resolveCaa: typeof resolveCaa;
    /** Resolve `CNAME` records. @since 0.0.0-alpha.2 */
    resolveCname: typeof resolveCname;
    /** Resolve `MX` records. @since 0.0.0-alpha.2 */
    resolveMx: typeof resolveMx;
    /** Resolve `NAPTR` records. @since 0.0.0-alpha.2 */
    resolveNaptr: typeof resolveNaptr;
    /** Resolve `NS` records. @since 0.0.0-alpha.2 */
    resolveNs: typeof resolveNs;
    /** Resolve `PTR` records. @since 0.0.0-alpha.2 */
    resolvePtr: typeof resolvePtr;
    /** Resolve `SOA` record. @since 0.0.0-alpha.2 */
    resolveSoa: typeof resolveSoa;
    /** Resolve `SRV` records. @since 0.0.0-alpha.2 */
    resolveSrv: typeof resolveSrv;
    /** Resolve `TLSA` records. @since 0.0.0-alpha.2 */
    resolveTlsa: typeof resolveTlsa;
    /** Resolve `TXT` records. @since 0.0.0-alpha.2 */
    resolveTxt: typeof resolveTxt;
    /** Reverse-resolve IP address to hostnames. @since 0.0.0-alpha.2 */
    reverse: typeof reverse;
    /** Set default `lookup()` result order. @since 0.0.0-alpha.2 */
    setDefaultResultOrder: typeof setDefaultResultOrder;
    /** Configure DNS servers. @since 0.0.0-alpha.2 */
    setServers: typeof setServers;
  };
  /**
   * Default export object providing the `node:dns/promises` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
