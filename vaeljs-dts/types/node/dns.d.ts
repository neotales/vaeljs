/**
 * Node-compatible DNS name resolution and `Resolver` APIs (`node:dns`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes on native targets
 * (excluded from `vjs-lite` wasm32 builds). Enabled by default
 * unless `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { lookup, promises as dnsPromises } from "node:dns";
 *
 * lookup("localhost", (err, address, family) => {
 *   console.log(err, address, family);
 * });
 * const res = await dnsPromises.lookup("localhost");
 * console.log(res.address, res.family);
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:dns" {
  /**
   * DNS address ordering preference accepted by `setDefaultResultOrder()` and `lookup()`.
   *
   * @since 0.0.0-alpha.2
   */
  export type ResultOrder = "ipv4first" | "ipv6first" | "verbatim";

  /**
   * Resolved IP address entry returned by `lookup(..., { all: true })`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface LookupAddress {
    /** IPv4 or IPv6 address string. @since 0.0.0-alpha.2 */
    address: string;
    /** Address family (`4` or `6`). @since 0.0.0-alpha.2 */
    family: number;
  }

  /**
   * Options accepted by `dns.lookup()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface LookupOptions {
    /** Address family constraint (`0`, `4`, `6`, `"IPv4"`, or `"IPv6"`). @since 0.0.0-alpha.2 */
    family?: number | "IPv4" | "IPv6";
    /** `getaddrinfo` hint flags (`ADDRCONFIG`, `V4MAPPED`, `ALL`). @since 0.0.0-alpha.2 */
    hints?: number;
    /** Return an array of all resolved addresses when `true`. @since 0.0.0-alpha.2 */
    all?: boolean;
    /** Address sorting order (`"ipv4first"`, `"ipv6first"`, `"verbatim"`). @since 0.0.0-alpha.2 */
    order?: ResultOrder;
    /** Support legacy verbatim boolean flag. @since 0.0.0-alpha.2 */
    verbatim?: boolean;
  }

  /**
   * Options accepted by `resolve4()` and `resolve6()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ResolveOptions {
    /** Include record TTL values when `true`. @since 0.0.0-alpha.2 */
    ttl?: boolean;
  }

  /**
   * Address record with TTL returned when `{ ttl: true }` is passed to `resolve4()` / `resolve6()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RecordWithTtl {
    /** Resolved IP address string. @since 0.0.0-alpha.2 */
    address: string;
    /** Time-to-live in seconds. @since 0.0.0-alpha.2 */
    ttl: number;
  }

  /**
   * MX mail-exchange record returned by `resolveMx()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MxRecord {
    /** Record type, always `"MX"`. @since 0.0.0-alpha.2 */
    type: "MX";
    /** Mail exchange preference priority. @since 0.0.0-alpha.2 */
    priority: number;
    /** Mail server hostname. @since 0.0.0-alpha.2 */
    exchange: string;
  }

  /**
   * CAA certification-authorization record returned by `resolveCaa()`.
   * The property tag (`issue`, `issuewild`, `iodef`, ...) is the
   * dynamic key holding the value.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CaaRecord {
    /** Issuer-critical flag byte (128 = critical). @since 0.0.0-alpha.2 */
    critical: number;
    /** Record type, always `"CAA"`. @since 0.0.0-alpha.2 */
    type: "CAA";
    /** `issue` CAA property value, when present. @since 0.0.0-alpha.2 */
    issue?: string;
    /** `issuewild` CAA property value, when present. @since 0.0.0-alpha.2 */
    issuewild?: string;
    /** `iodef` CAA property value, when present. @since 0.0.0-alpha.2 */
    iodef?: string;
    /** Any other CAA property tag. @since 0.0.0-alpha.2 */
    [tag: string]: string | number;
  }

  /**
   * TLSA certificate-association record returned by `resolveTlsa()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface TlsaRecord {
    /** Certificate usage selector. @since 0.0.0-alpha.2 */
    certUsage: number;
    /** Selector. @since 0.0.0-alpha.2 */
    selector: number;
    /** Matching type. @since 0.0.0-alpha.2 */
    match: number;
    /** Certificate association data. @since 0.0.0-alpha.2 */
    data: ArrayBuffer;
  }

  /**
   * NAPTR record returned by `resolveNaptr()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NaptrRecord {
    /** Flags string. @since 0.0.0-alpha.2 */
    flags: string;
    /** Service string. @since 0.0.0-alpha.2 */
    service: string;
    /** Regular expression substitution string. @since 0.0.0-alpha.2 */
    regexp: string;
    /** Replacement domain name. @since 0.0.0-alpha.2 */
    replacement: string;
    /** Rule order value. @since 0.0.0-alpha.2 */
    order: number;
    /** Rule preference value. @since 0.0.0-alpha.2 */
    preference: number;
  }

  /**
   * SOA start-of-authority record returned by `resolveSoa()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SoaRecord {
    /** Primary name server. @since 0.0.0-alpha.2 */
    nsname: string;
    /** Hostmaster email address in DNS notation. @since 0.0.0-alpha.2 */
    hostmaster: string;
    /** Zone serial number. @since 0.0.0-alpha.2 */
    serial: number;
    /** Refresh interval in seconds. @since 0.0.0-alpha.2 */
    refresh: number;
    /** Retry interval in seconds. @since 0.0.0-alpha.2 */
    retry: number;
    /** Expiration interval in seconds. @since 0.0.0-alpha.2 */
    expire: number;
    /** Minimum TTL in seconds. @since 0.0.0-alpha.2 */
    minttl: number;
  }

  /**
   * SRV service-location record returned by `resolveSrv()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SrvRecord {
    /** Record type, always `"SRV"`. @since 0.0.0-alpha.2 */
    type: "SRV";
    /** Priority of the target host. @since 0.0.0-alpha.2 */
    priority: number;
    /** Relative weight for records with equal priority. @since 0.0.0-alpha.2 */
    weight: number;
    /** Target TCP or UDP port. @since 0.0.0-alpha.2 */
    port: number;
    /** Target hostname. @since 0.0.0-alpha.2 */
    name: string;
  }

  /**
   * Union of typed DNS records returned by `resolveAny()`.
   *
   * @since 0.0.0-alpha.2
   */
  export type AnyRecord =
    | ({ type: "A" | "AAAA" } & RecordWithTtl)
    | ({ type: "MX" } & MxRecord)
    | ({ type: "NAPTR" } & NaptrRecord)
    | ({ type: "SOA" } & SoaRecord)
    | ({ type: "SRV" } & SrvRecord)
    | { type: "TXT"; entries: string[] }
    | CaaRecord
    | TlsaRecord
    | { type: "NS" | "PTR" | "CNAME"; value: string };

  /**
   * Options accepted by `new Resolver(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ResolverOptions {
    /** Per-attempt query timeout in milliseconds (`-1` or `0` selects the 5 s default). @since 0.0.0-alpha.2 */
    timeout?: number;
    /** Rounds over the server list per query (default `1`); values `1..=2147483647` are accepted and capped internally at `32` rounds per query; the overall budget is `timeout x tries`, capped by `maxTimeout`. @since 0.0.0-alpha.2 */
    tries?: number;
    /** Overall query budget cap in milliseconds (`0` or `-1` means no cap beyond `timeout x tries`). @since 0.0.0-alpha.2 */
    maxTimeout?: number;
  }

  /**
   * Independent callback-based DNS resolver instance.
   *
   * @since 0.0.0-alpha.2
   */
  export class Resolver {
    /**
     * Construct a new DNS `Resolver`.
     *
     * @param options Optional timeout and retry configuration.
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver({ timeout: 2000, tries: 2 });
     * resolver.setServers(["1.1.1.1"]);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: ResolverOptions);

    /**
     * Cancel all outstanding DNS queries on this resolver.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolve4("example.com", (err) => console.log(err?.message));
     * resolver.cancel();
     * ```
     * @since 0.0.0-alpha.2
     */
    cancel(): void;
    /**
     * Return the list of configured DNS server IP addresses.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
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
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.setServers(["8.8.8.8", "[2001:4860:4860::8888]"]);
     * ```
     * @since 0.0.0-alpha.2
     */
    setServers(servers: readonly string[]): void;
    /**
     * Set local source IPv4/IPv6 addresses for outgoing DNS queries.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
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
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolve("example.com", (err, addresses) => {
     *   if (!err) console.log(addresses);
     * });
     * ```
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolve("example.com", "MX", (err, records) => {
     *   if (!err) console.log(records);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolve(hostname: string, callback: (err: Error | null, addresses: string[]) => void): void;
    /** Resolve DNS records of explicit `rrtype` for `hostname`. @since 0.0.0-alpha.2 */
    resolve(
      hostname: string,
      rrtype: string,
      callback: (err: Error | null, addresses: unknown) => void,
    ): void;
    /**
     * Resolve IPv4 (`A`) records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolve4("example.com", (err, addresses) => {
     *   if (!err) console.log(addresses);
     * });
     * ```
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolve4("example.com", { ttl: true }, (err, records) => {
     *   if (!err) console.log(records);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolve4(hostname: string, callback: (err: Error | null, addresses: string[]) => void): void;
    /** Resolve IPv4 (`A`) records with options for `hostname`. @since 0.0.0-alpha.2 */
    resolve4(
      hostname: string,
      options: ResolveOptions,
      callback: (err: Error | null, addresses: string[] | RecordWithTtl[]) => void,
    ): void;
    /**
     * Resolve IPv6 (`AAAA`) records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolve6("example.com", (err, addresses) => {
     *   if (!err) console.log(addresses);
     * });
     * ```
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolve6("example.com", { ttl: true }, (err, records) => {
     *   if (!err) console.log(records);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolve6(hostname: string, callback: (err: Error | null, addresses: string[]) => void): void;
    /** Resolve IPv6 (`AAAA`) records with options for `hostname`. @since 0.0.0-alpha.2 */
    resolve6(
      hostname: string,
      options: ResolveOptions,
      callback: (err: Error | null, addresses: string[] | RecordWithTtl[]) => void,
    ): void;
    /**
     * Resolve all available DNS records (`ANY`) for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolveAny("example.com", (err, records) => {
     *   if (!err) console.log(records);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveAny(hostname: string, callback: (err: Error | null, addresses: AnyRecord[]) => void): void;
    /**
     * Resolve `CAA` records for `hostname`.
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     * const resolver = new Resolver();
     * resolver.resolveCaa("example.com", (err, records) => {
     *   if (!err) console.log(records);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveCaa(hostname: string, callback: (err: Error | null, addresses: CaaRecord[]) => void): void;
    /**
     * Resolve `CNAME` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolveCname("www.example.com", (err, aliases) => {
     *   if (!err) console.log(aliases);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveCname(hostname: string, callback: (err: Error | null, addresses: string[]) => void): void;
    /**
     * Resolve `MX` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolveMx("example.com", (err, records) => {
     *   if (!err) console.log(records);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveMx(hostname: string, callback: (err: Error | null, addresses: MxRecord[]) => void): void;
    /**
     * Resolve `NAPTR` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolveNaptr("example.com", (err, records) => {
     *   if (!err) console.log(records);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveNaptr(
      hostname: string,
      callback: (err: Error | null, addresses: NaptrRecord[]) => void,
    ): void;
    /**
     * Resolve `NS` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolveNs("example.com", (err, nameservers) => {
     *   if (!err) console.log(nameservers);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveNs(hostname: string, callback: (err: Error | null, addresses: string[]) => void): void;
    /**
     * Resolve `PTR` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolvePtr("1.0.0.127.in-addr.arpa", (err, names) => {
     *   if (!err) console.log(names);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolvePtr(hostname: string, callback: (err: Error | null, addresses: string[]) => void): void;
    /**
     * Resolve `SOA` record for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolveSoa("example.com", (err, soa) => {
     *   if (!err) console.log(soa.nsname, soa.serial);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveSoa(hostname: string, callback: (err: Error | null, address: SoaRecord) => void): void;
    /**
     * Resolve `SRV` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolveSrv("_xmpp._tcp.example.com", (err, records) => {
     *   if (!err) console.log(records);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveSrv(hostname: string, callback: (err: Error | null, addresses: SrvRecord[]) => void): void;
    /**
     * Resolve `TLSA` records for `hostname`.
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     * const resolver = new Resolver();
     * resolver.resolveTlsa("_443._tcp.example.com", (err, records) => {
     *   if (!err) console.log(records);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveTlsa(hostname: string, callback: (err: Error | null, addresses: TlsaRecord[]) => void): void;
    /**
     * Resolve `TXT` records for `hostname`.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.resolveTxt("example.com", (err, records) => {
     *   if (!err) console.log(records);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resolveTxt(hostname: string, callback: (err: Error | null, addresses: string[][]) => void): void;
    /**
     * Reverse-resolve IP address `ip` to hostnames.
     *
     * @example
     * ```ts
     * import { Resolver } from "node:dns";
     *
     * const resolver = new Resolver();
     * resolver.reverse("127.0.0.1", (err, hostnames) => {
     *   if (!err) console.log(hostnames);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    reverse(ip: string, callback: (err: Error | null, hostnames: string[]) => void): void;
  }

  /**
   * Promise-based DNS API surface (`node:dns/promises`).
   *
   * @since 0.0.0-alpha.2
   */
  export interface DnsPromises {
    /** Promise-based `Resolver` constructor. @since 0.0.0-alpha.2 */
    Resolver: typeof import("node:dns/promises").Resolver;
    /** Resolve `hostname` using OS `getaddrinfo`. @since 0.0.0-alpha.2 */
    lookup: typeof import("node:dns/promises").lookup;
    /** Reverse-resolve `(address, port)` to `{ hostname, service }`. @since 0.0.0-alpha.2 */
    lookupService: typeof import("node:dns/promises").lookupService;
    /** Resolve DNS records of `rrtype` for `hostname`. @since 0.0.0-alpha.2 */
    resolve: typeof import("node:dns/promises").resolve;
    /** Resolve IPv4 (`A`) records. @since 0.0.0-alpha.2 */
    resolve4: typeof import("node:dns/promises").resolve4;
    /** Resolve IPv6 (`AAAA`) records. @since 0.0.0-alpha.2 */
    resolve6: typeof import("node:dns/promises").resolve6;
    /** Resolve `ANY` records. @since 0.0.0-alpha.2 */
    resolveAny: typeof import("node:dns/promises").resolveAny;
    /** Resolve `CAA` records. @since 0.0.0-alpha.2 */
    resolveCaa: typeof import("node:dns/promises").resolveCaa;
    /** Resolve `CNAME` records. @since 0.0.0-alpha.2 */
    resolveCname: typeof import("node:dns/promises").resolveCname;
    /** Resolve `MX` records. @since 0.0.0-alpha.2 */
    resolveMx: typeof import("node:dns/promises").resolveMx;
    /** Resolve `NAPTR` records. @since 0.0.0-alpha.2 */
    resolveNaptr: typeof import("node:dns/promises").resolveNaptr;
    /** Resolve `NS` records. @since 0.0.0-alpha.2 */
    resolveNs: typeof import("node:dns/promises").resolveNs;
    /** Resolve `PTR` records. @since 0.0.0-alpha.2 */
    resolvePtr: typeof import("node:dns/promises").resolvePtr;
    /** Resolve `SOA` record. @since 0.0.0-alpha.2 */
    resolveSoa: typeof import("node:dns/promises").resolveSoa;
    /** Resolve `SRV` records. @since 0.0.0-alpha.2 */
    resolveSrv: typeof import("node:dns/promises").resolveSrv;
    /** Resolve `TLSA` records. @since 0.0.0-alpha.2 */
    resolveTlsa: typeof import("node:dns/promises").resolveTlsa;
    /** Resolve `TXT` records. @since 0.0.0-alpha.2 */
    resolveTxt: typeof import("node:dns/promises").resolveTxt;
    /** Reverse-resolve an IP address to hostnames. @since 0.0.0-alpha.2 */
    reverse: typeof import("node:dns/promises").reverse;
    /** Return configured DNS servers. @since 0.0.0-alpha.2 */
    getServers: typeof getServers;
    /** Configure DNS servers. @since 0.0.0-alpha.2 */
    setServers: typeof setServers;
    /** Return default `lookup()` result order. @since 0.0.0-alpha.2 */
    getDefaultResultOrder: typeof getDefaultResultOrder;
    /** Set default `lookup()` result order. @since 0.0.0-alpha.2 */
    setDefaultResultOrder: typeof setDefaultResultOrder;
  }

  /** `getaddrinfo` hint flag limiting results to configured address families. @since 0.0.0-alpha.2 */
  export const ADDRCONFIG: number;
  /** `getaddrinfo` hint flag returning both IPv4-mapped and IPv6 addresses. @since 0.0.0-alpha.2 */
  export const ALL: number;
  /** `getaddrinfo` hint flag returning IPv4-mapped IPv6 addresses when no native IPv6 exists. @since 0.0.0-alpha.2 */
  export const V4MAPPED: number;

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
   * Return the default result ordering used by `dns.lookup()` (`"verbatim"`,
   * `"ipv4first"`, or `"ipv6first"`).
   *
   * @returns Current default `ResultOrder`.
   * @example
   * ```ts
   * import { getDefaultResultOrder } from "node:dns";
   *
   * console.log(getDefaultResultOrder());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getDefaultResultOrder(): ResultOrder;

  /**
   * Set the default result ordering used by `dns.lookup()`.
   *
   * @param order `"ipv4first"`, `"ipv6first"`, or `"verbatim"`.
   * @example
   * ```ts
   * import { setDefaultResultOrder } from "node:dns";
   *
   * setDefaultResultOrder("ipv4first");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setDefaultResultOrder(order: ResultOrder): void;

  /**
   * Return the array of IP address strings currently configured for DNS resolution.
   *
   * @returns Array of DNS server IP strings.
   * @example
   * ```ts
   * import { getServers } from "node:dns";
   *
   * console.log(getServers());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getServers(): string[];

  /**
   * Replace the array of DNS server IP addresses used by default queries.
   *
   * @param servers Array of IPv4 or IPv6 server strings (with optional `:port`).
   * @example
   * ```ts
   * import { setServers } from "node:dns";
   *
   * setServers(["1.1.1.1", "8.8.8.8"]);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setServers(servers: readonly string[]): void;

  /**
   * Resolve `hostname` into the first found A (IPv4) or AAAA (IPv6) record via `getaddrinfo`.
   *
   * @param hostname Hostname or IP literal to resolve.
   * @param callback Callback invoked with `(err, address, family)`.
   * @example
   * ```ts
   * import { lookup } from "node:dns";
   *
   * lookup("localhost", (err, address, family) => {
   *   if (!err) console.log(address, family);
   * });
   * ```
   * @example
   * ```ts
   * import { lookup } from "node:dns";
   *
   * lookup("localhost", 4, (err, address, family) => {
   *   if (!err) console.log(address, family);
   * });
   * ```
   * @example
   * ```ts
   * import { lookup } from "node:dns";
   *
   * lookup("localhost", { all: true }, (err, addresses) => {
   *   if (!err) console.log(addresses);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function lookup(
    hostname: string,
    callback: (err: Error | null, address: string, family: number) => void,
  ): void;
  /**
   * Resolve `hostname` with `family` integer constraint.
   *
   * @param hostname Hostname or IP literal to resolve.
   * @param family Address family (`0`, `4`, or `6`).
   * @param callback Callback invoked with `(err, address, family)`.
   * @since 0.0.0-alpha.2
   */
  export function lookup(
    hostname: string,
    family: number,
    callback: (err: Error | null, address: string, family: number) => void,
  ): void;
  /**
   * Resolve `hostname` returning all matching `LookupAddress` records.
   *
   * @param hostname Hostname or IP literal to resolve.
   * @param options Lookup options with `all: true`.
   * @param callback Callback invoked with `(err, addresses)`.
   * @since 0.0.0-alpha.2
   */
  export function lookup(
    hostname: string,
    options: LookupOptions & { all: true },
    callback: (err: Error | null, addresses: LookupAddress[]) => void,
  ): void;
  /**
   * Resolve `hostname` with explicit `LookupOptions`.
   *
   * @param hostname Hostname or IP literal to resolve.
   * @param options Lookup options.
   * @param callback Callback invoked with `(err, addressOrList, family)`.
   * @since 0.0.0-alpha.2
   */
  export function lookup(
    hostname: string,
    options: LookupOptions,
    callback: (err: Error | null, address: string | LookupAddress[], family?: number) => void,
  ): void;

  /**
   * Resolve `(address, port)` into a hostname and service name via the OS
   * services database. Loopback addresses report `localhost`; other
   * addresses are returned in numeric form (no PTR reverse lookup).
   *
   * @param address IPv4 or IPv6 address string.
   * @param port Numeric port (`0..=65535`).
   * @param callback Callback invoked with `(err, hostname, service)`.
   * @example
   * ```ts
   * import { lookupService } from "node:dns";
   *
   * lookupService("127.0.0.1", 80, (err, hostname, service) => {
   *   if (!err) console.log(hostname, service);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function lookupService(
    address: string,
    port: number,
    callback: (err: Error | null, hostname: string, service: string) => void,
  ): void;

  /**
   * Resolve DNS records of `rrtype` (default `"A"`) for `hostname`.
   *
   * @param hostname Domain name to query.
   * @param callback Callback invoked with `(err, addresses)`.
   * @example
   * ```ts
   * import { resolve } from "node:dns";
   *
   * resolve("example.com", (err, addresses) => {
   *   if (!err) console.log(addresses);
   * });
   * ```
   * @example
   * ```ts
   * import { resolve } from "node:dns";
   *
   * resolve("example.com", "TXT", (err, records) => {
   *   if (!err) console.log(records);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolve(
    hostname: string,
    callback: (err: Error | null, addresses: string[]) => void,
  ): void;
  /**
   * Resolve DNS records of explicit `rrtype` for `hostname`.
   *
   * @param hostname Domain name to query.
   * @param rrtype DNS resource record type (`"A"`, `"AAAA"`, `"MX"`, `"TXT"`, etc.).
   * @param callback Callback invoked with `(err, addresses)`.
   * @since 0.0.0-alpha.2
   */
  export function resolve(
    hostname: string,
    rrtype: string,
    callback: (err: Error | null, addresses: unknown) => void,
  ): void;

  /**
   * Resolve IPv4 (`A`) records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolve4 } from "node:dns";
   *
   * resolve4("example.com", (err, addresses) => {
   *   if (!err) console.log(addresses);
   * });
   * ```
   * @example
   * ```ts
   * import { resolve4 } from "node:dns";
   *
   * resolve4("example.com", { ttl: true }, (err, records) => {
   *   if (!err) console.log(records);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolve4(
    hostname: string,
    callback: (err: Error | null, addresses: string[]) => void,
  ): void;
  /** Resolve IPv4 (`A`) records with options for `hostname`. @since 0.0.0-alpha.2 */
  export function resolve4(
    hostname: string,
    options: ResolveOptions,
    callback: (err: Error | null, addresses: string[] | RecordWithTtl[]) => void,
  ): void;

  /**
   * Resolve IPv6 (`AAAA`) records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolve6 } from "node:dns";
   *
   * resolve6("example.com", (err, addresses) => {
   *   if (!err) console.log(addresses);
   * });
   * ```
   * @example
   * ```ts
   * import { resolve6 } from "node:dns";
   *
   * resolve6("example.com", { ttl: true }, (err, records) => {
   *   if (!err) console.log(records);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolve6(
    hostname: string,
    callback: (err: Error | null, addresses: string[]) => void,
  ): void;
  /** Resolve IPv6 (`AAAA`) records with options for `hostname`. @since 0.0.0-alpha.2 */
  export function resolve6(
    hostname: string,
    options: ResolveOptions,
    callback: (err: Error | null, addresses: string[] | RecordWithTtl[]) => void,
  ): void;

  /**
   * Resolve all available (`ANY`) records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveAny } from "node:dns";
   *
   * resolveAny("example.com", (err, records) => {
   *   if (!err) console.log(records);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveAny(
    hostname: string,
    callback: (err: Error | null, addresses: AnyRecord[]) => void,
  ): void;

  /**
   * Resolve `CAA` records for `hostname`.
   * @example
   * ```ts
   * import { resolveCaa } from "node:dns";
   * resolveCaa("example.com", (err, records) => {
   *   if (!err) console.log(records);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveCaa(
    hostname: string,
    callback: (err: Error | null, addresses: CaaRecord[]) => void,
  ): void;

  /**
   * Resolve `CNAME` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveCname } from "node:dns";
   *
   * resolveCname("www.example.com", (err, aliases) => {
   *   if (!err) console.log(aliases);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveCname(
    hostname: string,
    callback: (err: Error | null, addresses: string[]) => void,
  ): void;

  /**
   * Resolve `MX` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveMx } from "node:dns";
   *
   * resolveMx("example.com", (err, records) => {
   *   if (!err) console.log(records);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveMx(
    hostname: string,
    callback: (err: Error | null, addresses: MxRecord[]) => void,
  ): void;

  /**
   * Resolve `NAPTR` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveNaptr } from "node:dns";
   *
   * resolveNaptr("example.com", (err, records) => {
   *   if (!err) console.log(records);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveNaptr(
    hostname: string,
    callback: (err: Error | null, addresses: NaptrRecord[]) => void,
  ): void;

  /**
   * Resolve `NS` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveNs } from "node:dns";
   *
   * resolveNs("example.com", (err, nameservers) => {
   *   if (!err) console.log(nameservers);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveNs(
    hostname: string,
    callback: (err: Error | null, addresses: string[]) => void,
  ): void;

  /**
   * Resolve `PTR` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolvePtr } from "node:dns";
   *
   * resolvePtr("1.0.0.127.in-addr.arpa", (err, names) => {
   *   if (!err) console.log(names);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolvePtr(
    hostname: string,
    callback: (err: Error | null, addresses: string[]) => void,
  ): void;

  /**
   * Resolve the `SOA` record for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveSoa } from "node:dns";
   *
   * resolveSoa("example.com", (err, soa) => {
   *   if (!err) console.log(soa.nsname, soa.serial);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveSoa(
    hostname: string,
    callback: (err: Error | null, address: SoaRecord) => void,
  ): void;

  /**
   * Resolve `SRV` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveSrv } from "node:dns";
   *
   * resolveSrv("_xmpp._tcp.example.com", (err, records) => {
   *   if (!err) console.log(records);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveSrv(
    hostname: string,
    callback: (err: Error | null, addresses: SrvRecord[]) => void,
  ): void;

  /**
   * Resolve `TLSA` records for `hostname`.
   * @example
   * ```ts
   * import { resolveTlsa } from "node:dns";
   * resolveTlsa("_443._tcp.example.com", (err, records) => {
   *   if (!err) console.log(records);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveTlsa(
    hostname: string,
    callback: (err: Error | null, addresses: TlsaRecord[]) => void,
  ): void;

  /**
   * Resolve `TXT` records for `hostname`.
   *
   * @example
   * ```ts
   * import { resolveTxt } from "node:dns";
   *
   * resolveTxt("example.com", (err, records) => {
   *   if (!err) console.log(records);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function resolveTxt(
    hostname: string,
    callback: (err: Error | null, addresses: string[][]) => void,
  ): void;

  /**
   * Reverse-resolve IP address `ip` to hostnames.
   *
   * @example
   * ```ts
   * import { reverse } from "node:dns";
   *
   * reverse("127.0.0.1", (err, hostnames) => {
   *   if (!err) console.log(hostnames);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function reverse(
    ip: string,
    callback: (err: Error | null, hostnames: string[]) => void,
  ): void;

  /**
   * Promise-based DNS API (`node:dns/promises`).
   *
   * @since 0.0.0-alpha.2
   */
  export const promises: DnsPromises;

  /**
   * Default export mirroring `node:dns` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Lookup hint constant `ADDRCONFIG`. @since 0.0.0-alpha.2 */
    readonly ADDRCONFIG: number;
    /** Lookup hint constant `ALL`. @since 0.0.0-alpha.2 */
    readonly ALL: number;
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
    /** Lookup hint constant `V4MAPPED`. @since 0.0.0-alpha.2 */
    readonly V4MAPPED: number;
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
    /** Promise-based DNS API (`node:dns/promises`). @since 0.0.0-alpha.2 */
    readonly promises: DnsPromises;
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
   * Default export object providing the `node:dns` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
