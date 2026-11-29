//! IP classification, CIDR/`BlockList` containment, and RFC 1035 DNS wire-format
//! codec helpers backing `node:net` and `node:dns`.
//!
//! All parsers operate on bounded slices without `unsafe` code and reject
//! malformed inputs, compression-pointer cycles, and oversized record counts
//! without panicking.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr as _;

use crate::error::NodeCoreError;

/// Maximum length in bytes of a single DNS label per RFC 1035.
pub const DNS_MAX_LABEL_LEN: usize = 63;

/// Maximum total length in bytes of a domain name (excluding the trailing root dot).
pub const DNS_MAX_NAME_LEN: usize = 253;

/// Maximum number of DNS compression-pointer jumps permitted while decoding one name.
pub const DNS_MAX_POINTER_JUMPS: usize = 16;

/// Maximum total resource records permitted in a single DNS response packet.
pub const DNS_MAX_RR_COUNT: usize = 512;

/// Maximum length in bytes of a single DNS character-string (e.g., TXT/NAPTR).
const DNS_MAX_CHAR_STRING_LEN: usize = 255;

/// DNS class IN (Internet).
const DNS_CLASS_IN: u16 = 1;

/// Supported DNS resource record types for [`build_dns_query`] and [`parse_dns_response`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[repr(u16)]
pub enum DnsRecordType {
    /// IPv4 address (`A`, 1).
    A = 1,
    /// Authoritative name server (`NS`, 2).
    Ns = 2,
    /// Canonical name alias (`CNAME`, 5).
    Cname = 5,
    /// Start of authority (`SOA`, 6).
    Soa = 6,
    /// Domain name pointer (`PTR`, 12).
    Ptr = 12,
    /// Mail exchange (`MX`, 15).
    Mx = 15,
    /// Text strings (`TXT`, 16).
    Txt = 16,
    /// IPv6 address (`AAAA`, 28).
    Aaaa = 28,
    /// Service locator (`SRV`, 33).
    Srv = 33,
    /// Naming authority pointer (`NAPTR`, 35).
    Naptr = 35,
    /// Any record (`ANY`, 255).
    Any = 255,
}

impl DnsRecordType {
    /// Returns the 16-bit wire-format QTYPE/TYPE code.
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self as u16
    }
}

impl TryFrom<u16> for DnsRecordType {
    type Error = NodeCoreError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::A),
            2 => Ok(Self::Ns),
            5 => Ok(Self::Cname),
            6 => Ok(Self::Soa),
            12 => Ok(Self::Ptr),
            15 => Ok(Self::Mx),
            16 => Ok(Self::Txt),
            28 => Ok(Self::Aaaa),
            33 => Ok(Self::Srv),
            35 => Ok(Self::Naptr),
            255 => Ok(Self::Any),
            _ => Err(NodeCoreError::InvalidInput {
                reason: "unsupported DNS record type",
            }),
        }
    }
}

/// Decoded payload of a DNS resource record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DnsRecordData {
    /// IPv4 address (`A`).
    A(Ipv4Addr),
    /// IPv6 address (`AAAA`).
    Aaaa(Ipv6Addr),
    /// Name server hostname (`NS`).
    Ns(String),
    /// Canonical alias hostname (`CNAME`).
    Cname(String),
    /// Pointer target hostname (`PTR`).
    Ptr(String),
    /// Mail exchange priority and target (`MX`).
    Mx {
        /// Preference value (lower is higher priority).
        preference: u16,
        /// Mail exchange domain name.
        exchange: String,
    },
    /// One or more character-string chunks (`TXT`).
    Txt(Vec<Vec<u8>>),
    /// Start of zone authority (`SOA`).
    Soa {
        /// Primary master name server.
        mname: String,
        /// Responsible mailbox domain name.
        rname: String,
        /// Zone serial number.
        serial: u32,
        /// Refresh interval in seconds.
        refresh: u32,
        /// Retry interval in seconds.
        retry: u32,
        /// Expiration limit in seconds.
        expire: u32,
        /// Minimum TTL in seconds.
        minimum: u32,
    },
    /// Service location record (`SRV`).
    Srv {
        /// Priority (lower is higher priority).
        priority: u16,
        /// Relative weight for same-priority records.
        weight: u16,
        /// Target TCP/UDP port.
        port: u16,
        /// Target host name.
        target: String,
    },
    /// Naming authority pointer (`NAPTR`).
    Naptr {
        /// Order field.
        order: u16,
        /// Preference field.
        preference: u16,
        /// Flags character-string.
        flags: String,
        /// Service character-string.
        service: String,
        /// Regular expression substitution character-string.
        regexp: String,
        /// Replacement domain name.
        replacement: String,
    },
    /// Uninterpreted or auxiliary record type encountered in the packet.
    Other {
        /// Wire-format RR TYPE.
        rtype: u16,
        /// Raw RDATA bytes.
        rdata: Vec<u8>,
    },
}

/// Single decoded DNS resource record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DnsRecord {
    /// Owner domain name.
    pub name: String,
    /// Wire-format RR TYPE.
    pub rtype: u16,
    /// Wire-format RR CLASS.
    pub class: u16,
    /// Time-to-live in seconds.
    pub ttl: u32,
    /// Decoded RR payload.
    pub data: DnsRecordData,
}

/// Decoded DNS response message returned by [`parse_dns_response`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DnsResponse {
    /// Transaction identifier matching the query.
    pub id: u16,
    /// Response code (`0` = NOERROR, `3` = NXDOMAIN, etc.).
    pub rcode: u8,
    /// Authoritative answer (`AA`) flag.
    pub authoritative: bool,
    /// Truncation (`TC`) flag.
    pub truncated: bool,
    /// Recursion available (`RA`) flag.
    pub recursion_available: bool,
    /// Decoded Answer section records.
    pub answers: Vec<DnsRecord>,
    /// Decoded Authority section records.
    pub authorities: Vec<DnsRecord>,
    /// Decoded Additional section records.
    pub additionals: Vec<DnsRecord>,
}

/// Returns `4` if `input` is a valid IPv4 address, `6` if valid IPv6, or `0` otherwise.
///
/// Rejects leading/trailing whitespace, ports, brackets, leading-zero octets,
/// and IPv6 zone identifiers (e.g. `%eth0`).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::net::is_ip;
///
/// assert_eq!(is_ip("127.0.0.1"), 4);
/// assert_eq!(is_ip("::1"), 6);
/// assert_eq!(is_ip("127.0.0.1:80"), 0);
/// assert_eq!(is_ip("fe80::1%eth0"), 0);
/// ```
#[must_use]
pub fn is_ip(input: &str) -> u8 {
    if is_ipv4(input) {
        4
    } else if is_ipv6(input) {
        6
    } else {
        0
    }
}

/// Returns `true` if `input` is a strictly valid IPv4 address string.
#[must_use]
pub fn is_ipv4(input: &str) -> bool {
    parse_ipv4(input).is_some()
}

/// Returns `true` if `input` is a strictly valid IPv6 address string.
#[must_use]
pub fn is_ipv6(input: &str) -> bool {
    parse_ipv6(input).is_some()
}

/// Strictly parses an IPv4 address without whitespace, ports, or leading zeros.
#[must_use]
pub fn parse_ipv4(input: &str) -> Option<Ipv4Addr> {
    if input.is_empty() || !input.is_ascii() {
        return None;
    }
    Ipv4Addr::from_str(input).ok()
}

/// Strictly parses an IPv6 address without whitespace, brackets, ports, or zone IDs.
#[must_use]
pub fn parse_ipv6(input: &str) -> Option<Ipv6Addr> {
    if input.is_empty() || !input.is_ascii() {
        return None;
    }
    Ipv6Addr::from_str(input).ok()
}

/// Strictly parses either an IPv4 or IPv6 address.
#[must_use]
pub fn parse_ip(input: &str) -> Option<IpAddr> {
    if let Some(v4) = parse_ipv4(input) {
        Some(IpAddr::V4(v4))
    } else {
        parse_ipv6(input).map(IpAddr::V6)
    }
}

/// Returns `true` when `ip` falls inside the IPv4 CIDR `network / prefix`.
///
/// Returns [`NodeCoreError::InvalidInput`] if `prefix > 32`.
pub fn ipv4_in_subnet(ip: Ipv4Addr, network: Ipv4Addr, prefix: u8) -> Result<bool, NodeCoreError> {
    if prefix > 32 {
        return Err(NodeCoreError::InvalidInput {
            reason: "IPv4 CIDR prefix length must be in 0..=32",
        });
    }
    if prefix == 0 {
        return Ok(true);
    }
    let mask = u32::MAX << (32 - u32::from(prefix));
    Ok((u32::from(ip) & mask) == (u32::from(network) & mask))
}

/// Returns `true` when `ip` falls inside the IPv6 CIDR `network / prefix`.
///
/// Returns [`NodeCoreError::InvalidInput`] if `prefix > 128`.
pub fn ipv6_in_subnet(ip: Ipv6Addr, network: Ipv6Addr, prefix: u8) -> Result<bool, NodeCoreError> {
    if prefix > 128 {
        return Err(NodeCoreError::InvalidInput {
            reason: "IPv6 CIDR prefix length must be in 0..=128",
        });
    }
    if prefix == 0 {
        return Ok(true);
    }
    let mask = u128::MAX << (128 - u32::from(prefix));
    Ok((u128::from(ip) & mask) == (u128::from(network) & mask))
}

/// Checks CIDR subnet containment for an arbitrary [`IpAddr`].
///
/// Validates `prefix` against `network`'s address family (`<= 32` for IPv4,
/// `<= 128` for IPv6). Returns `Ok(false)` when `ip` and `network` have
/// different address families (unless `ip` is an IPv4-mapped IPv6 address and
/// `network` is IPv4, or vice versa).
pub fn ip_in_subnet(ip: IpAddr, network: IpAddr, prefix: u8) -> Result<bool, NodeCoreError> {
    match (ip, network) {
        (IpAddr::V4(a), IpAddr::V4(n)) => ipv4_in_subnet(a, n, prefix),
        (IpAddr::V6(a), IpAddr::V6(n)) => ipv6_in_subnet(a, n, prefix),
        (IpAddr::V6(a), IpAddr::V4(n)) => {
            if let Some(mapped) = a.to_ipv4_mapped() {
                ipv4_in_subnet(mapped, n, prefix)
            } else {
                // Still validate prefix range for consistency.
                ipv4_in_subnet(n, n, prefix)?;
                Ok(false)
            }
        }
        (IpAddr::V4(a), IpAddr::V6(n)) => {
            if n.to_ipv4_mapped().is_some() {
                ipv6_in_subnet(a.to_ipv6_mapped(), n, prefix)
            } else {
                ipv6_in_subnet(n, n, prefix)?;
                Ok(false)
            }
        }
    }
}

/// Returns `true` when `ip` is inclusively within `[start, end]`.
///
/// Returns [`NodeCoreError::InvalidInput`] if `start > end`.
pub fn ipv4_in_range(ip: Ipv4Addr, start: Ipv4Addr, end: Ipv4Addr) -> Result<bool, NodeCoreError> {
    if start > end {
        return Err(NodeCoreError::InvalidInput {
            reason: "IPv4 range start must not exceed range end",
        });
    }
    Ok(ip >= start && ip <= end)
}

/// Returns `true` when `ip` is inclusively within `[start, end]`.
///
/// Returns [`NodeCoreError::InvalidInput`] if `start > end`.
pub fn ipv6_in_range(ip: Ipv6Addr, start: Ipv6Addr, end: Ipv6Addr) -> Result<bool, NodeCoreError> {
    if start > end {
        return Err(NodeCoreError::InvalidInput {
            reason: "IPv6 range start must not exceed range end",
        });
    }
    Ok(ip >= start && ip <= end)
}

/// Checks inclusive IP range containment for [`IpAddr`] values.
///
/// Validates that `start` and `end` share the same address family and satisfy
/// `start <= end`. Supports matching IPv4-mapped IPv6 addresses against IPv4 ranges.
pub fn ip_in_range(ip: IpAddr, start: IpAddr, end: IpAddr) -> Result<bool, NodeCoreError> {
    match (start, end) {
        (IpAddr::V4(s), IpAddr::V4(e)) => {
            if s > e {
                return Err(NodeCoreError::InvalidInput {
                    reason: "IPv4 range start must not exceed range end",
                });
            }
            match ip {
                IpAddr::V4(a) => Ok(a >= s && a <= e),
                IpAddr::V6(a) => Ok(a.to_ipv4_mapped().is_some_and(|m| m >= s && m <= e)),
            }
        }
        (IpAddr::V6(s), IpAddr::V6(e)) => {
            if s > e {
                return Err(NodeCoreError::InvalidInput {
                    reason: "IPv6 range start must not exceed range end",
                });
            }
            match ip {
                IpAddr::V6(a) => Ok(a >= s && a <= e),
                IpAddr::V4(a) => {
                    let mapped = a.to_ipv6_mapped();
                    Ok(mapped >= s && mapped <= e)
                }
            }
        }
        _ => Err(NodeCoreError::InvalidInput {
            reason: "IP range start and end must share the same address family",
        }),
    }
}

/// Builds an RFC 1035 DNS wire-format query packet for `(id, qname, qtype)`.
///
/// Validates that `qtype` is one of the supported record types, that every label
/// in `qname` is at most [`DNS_MAX_LABEL_LEN`] (63) bytes, and that the total
/// domain name length does not exceed [`DNS_MAX_NAME_LEN`] (253) bytes.
pub fn build_dns_query(id: u16, qname: &str, qtype: u16) -> Result<Vec<u8>, NodeCoreError> {
    let _ = DnsRecordType::try_from(qtype)?;
    let encoded_name = encode_dns_name(qname)?;

    let mut packet = Vec::with_capacity(12 + encoded_name.len() + 4);
    packet.extend_from_slice(&id.to_be_bytes());
    // Standard query, RD=1 (0x0100)
    packet.extend_from_slice(&0x0100u16.to_be_bytes());
    // QDCOUNT=1, ANCOUNT=0, NSCOUNT=0, ARCOUNT=0
    packet.extend_from_slice(&1u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&encoded_name);
    packet.extend_from_slice(&qtype.to_be_bytes());
    packet.extend_from_slice(&DNS_CLASS_IN.to_be_bytes());
    Ok(packet)
}

fn encode_dns_name(qname: &str) -> Result<Vec<u8>, NodeCoreError> {
    if qname.is_empty() {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS domain name must not be empty",
        });
    }
    if qname == "." {
        return Ok(vec![0]);
    }

    let trimmed = qname.strip_suffix('.').unwrap_or(qname);
    if trimmed.is_empty() {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS domain name must not contain empty labels",
        });
    }
    if trimmed.len() > DNS_MAX_NAME_LEN {
        return Err(NodeCoreError::InputTooLarge {
            limit: DNS_MAX_NAME_LEN,
            actual: Some(trimmed.len()),
        });
    }

    let mut out = Vec::with_capacity(trimmed.len() + 2);
    for label in trimmed.split('.') {
        if label.is_empty() {
            return Err(NodeCoreError::InvalidInput {
                reason: "DNS domain name must not contain empty labels",
            });
        }
        if label.len() > DNS_MAX_LABEL_LEN {
            return Err(NodeCoreError::InputTooLarge {
                limit: DNS_MAX_LABEL_LEN,
                actual: Some(label.len()),
            });
        }
        if !label.bytes().all(|b| b.is_ascii() && b > 0x20 && b != 0x7f) {
            return Err(NodeCoreError::InvalidInput {
                reason: "DNS label contains invalid or non-ASCII bytes",
            });
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    Ok(out)
}

/// Parses an RFC 1035 DNS wire-format response packet, enforcing strict bounds,
/// compression-pointer cycle protection (`MAX_POINTER_JUMPS = 16`, backward-only
/// targets), and bounded RR counts (`<= 512`).
pub fn parse_dns_response(
    packet: &[u8],
    expected_id: u16,
    qtype: u16,
) -> Result<DnsResponse, NodeCoreError> {
    parse_dns_response_inner(packet, expected_id, qtype, None)
}

/// Parses an RFC 1035 DNS wire-format response packet and additionally verifies
/// that `qdcount == 1` echoes the expected `(qname, qtype)` and `QCLASS = IN`.
pub fn parse_dns_response_checked(
    packet: &[u8],
    expected_id: u16,
    expected_name: &str,
    qtype: u16,
) -> Result<DnsResponse, NodeCoreError> {
    parse_dns_response_inner(packet, expected_id, qtype, Some(expected_name))
}

fn parse_dns_response_inner(
    packet: &[u8],
    expected_id: u16,
    qtype: u16,
    expected_name: Option<&str>,
) -> Result<DnsResponse, NodeCoreError> {
    let _ = DnsRecordType::try_from(qtype)?;
    if packet.len() < 12 {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS response packet is shorter than 12-byte header",
        });
    }

    let id = read_u16(packet, 0)?;
    if id != expected_id {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS response transaction ID does not match query",
        });
    }

    let flags = read_u16(packet, 2)?;
    if (flags & 0x8000) == 0 {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS packet does not have the response (QR) bit set",
        });
    }

    let qdcount = usize::from(read_u16(packet, 4)?);
    let ancount = usize::from(read_u16(packet, 6)?);
    let nscount = usize::from(read_u16(packet, 8)?);
    let arcount = usize::from(read_u16(packet, 10)?);

    let total_rr = ancount.saturating_add(nscount).saturating_add(arcount);
    if total_rr > DNS_MAX_RR_COUNT {
        return Err(NodeCoreError::InputTooLarge {
            limit: DNS_MAX_RR_COUNT,
            actual: Some(total_rr),
        });
    }
    if qdcount > DNS_MAX_RR_COUNT {
        return Err(NodeCoreError::InputTooLarge {
            limit: DNS_MAX_RR_COUNT,
            actual: Some(qdcount),
        });
    }
    if expected_name.is_some() && qdcount != 1 {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS response question count does not match query",
        });
    }

    let mut offset = 12usize;
    for q_idx in 0..qdcount {
        let (qname, next) = decode_dns_name(packet, offset)?;
        offset = next.checked_add(4).ok_or(NodeCoreError::InvalidInput {
            reason: "DNS question section overflows packet",
        })?;
        if offset > packet.len() {
            return Err(NodeCoreError::InvalidInput {
                reason: "DNS question section is truncated",
            });
        }
        if q_idx == 0
            && let Some(exp_name) = expected_name
        {
            let expected_trimmed = exp_name.trim_end_matches('.');
            let actual_trimmed = qname.trim_end_matches('.');
            if !actual_trimmed.eq_ignore_ascii_case(expected_trimmed) {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS response question name does not match query",
                });
            }
            let resp_qtype = read_u16(packet, next)?;
            let resp_qclass = read_u16(packet, next + 2)?;
            if resp_qtype != qtype || resp_qclass != 1 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS response question type or class does not match query",
                });
            }
        }
    }

    let answers = parse_rr_section(packet, &mut offset, ancount)?;
    let authorities = parse_rr_section(packet, &mut offset, nscount)?;
    let additionals = parse_rr_section(packet, &mut offset, arcount)?;

    Ok(DnsResponse {
        id,
        rcode: (flags & 0x000f) as u8,
        authoritative: (flags & 0x0400) != 0,
        truncated: (flags & 0x0200) != 0,
        recursion_available: (flags & 0x0080) != 0,
        answers,
        authorities,
        additionals,
    })
}

fn parse_rr_section(
    packet: &[u8],
    offset: &mut usize,
    count: usize,
) -> Result<Vec<DnsRecord>, NodeCoreError> {
    let mut records = Vec::with_capacity(count.min(64));
    for _ in 0..count {
        let (name, after_name) = decode_dns_name(packet, *offset)?;
        let header_end = after_name
            .checked_add(10)
            .ok_or(NodeCoreError::InvalidInput {
                reason: "DNS resource record header overflows packet",
            })?;
        if header_end > packet.len() {
            return Err(NodeCoreError::InvalidInput {
                reason: "DNS resource record header is truncated",
            });
        }

        let rtype = read_u16(packet, after_name)?;
        let class = read_u16(packet, after_name + 2)?;
        let ttl = read_u32(packet, after_name + 4)?;
        let rdlength = usize::from(read_u16(packet, after_name + 8)?);

        let rdata_start = header_end;
        let rdata_end = rdata_start
            .checked_add(rdlength)
            .ok_or(NodeCoreError::InvalidInput {
                reason: "DNS RDATA length overflows packet",
            })?;
        if rdata_end > packet.len() {
            return Err(NodeCoreError::InvalidInput {
                reason: "DNS RDATA is truncated",
            });
        }

        let data = parse_rdata(packet, rtype, rdata_start, rdata_end)?;
        *offset = rdata_end;
        records.push(DnsRecord {
            name,
            rtype,
            class,
            ttl,
            data,
        });
    }
    Ok(records)
}

fn parse_rdata(
    packet: &[u8],
    rtype: u16,
    start: usize,
    end: usize,
) -> Result<DnsRecordData, NodeCoreError> {
    let rdata = &packet[start..end];
    match rtype {
        1 => {
            if rdata.len() != 4 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS A record must be exactly 4 bytes",
                });
            }
            Ok(DnsRecordData::A(Ipv4Addr::new(
                rdata[0], rdata[1], rdata[2], rdata[3],
            )))
        }
        28 => {
            if rdata.len() != 16 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS AAAA record must be exactly 16 bytes",
                });
            }
            let octets: [u8; 16] = rdata.try_into().map_err(|_| NodeCoreError::InvalidInput {
                reason: "DNS AAAA record must be exactly 16 bytes",
            })?;
            Ok(DnsRecordData::Aaaa(Ipv6Addr::from(octets)))
        }
        2 | 5 | 12 => {
            let (target, next) = decode_dns_name(packet, start)?;
            if next != end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS name RDATA contains trailing bytes",
                });
            }
            Ok(match rtype {
                2 => DnsRecordData::Ns(target),
                5 => DnsRecordData::Cname(target),
                _ => DnsRecordData::Ptr(target),
            })
        }
        15 => {
            if rdata.len() < 3 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS MX record is truncated",
                });
            }
            let preference = read_u16(packet, start)?;
            let (exchange, next) = decode_dns_name(packet, start + 2)?;
            if next != end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS MX record contains trailing bytes",
                });
            }
            Ok(DnsRecordData::Mx {
                preference,
                exchange,
            })
        }
        16 => {
            let mut chunks = Vec::new();
            let mut pos = 0usize;
            while pos < rdata.len() {
                let len = usize::from(rdata[pos]);
                pos += 1;
                if pos + len > rdata.len() {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "DNS TXT character-string is truncated",
                    });
                }
                chunks.push(rdata[pos..pos + len].to_vec());
                pos += len;
            }
            Ok(DnsRecordData::Txt(chunks))
        }
        6 => {
            let (mname, after_mname) = decode_dns_name(packet, start)?;
            if after_mname > end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS SOA mname exceeds RDATA bounds",
                });
            }
            let (rname, after_rname) = decode_dns_name(packet, after_mname)?;
            if after_rname + 20 != end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS SOA record has invalid fixed-field length",
                });
            }
            let serial = read_u32(packet, after_rname)?;
            let refresh = read_u32(packet, after_rname + 4)?;
            let retry = read_u32(packet, after_rname + 8)?;
            let expire = read_u32(packet, after_rname + 12)?;
            let minimum = read_u32(packet, after_rname + 16)?;
            Ok(DnsRecordData::Soa {
                mname,
                rname,
                serial,
                refresh,
                retry,
                expire,
                minimum,
            })
        }
        33 => {
            if rdata.len() < 7 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS SRV record is truncated",
                });
            }
            let priority = read_u16(packet, start)?;
            let weight = read_u16(packet, start + 2)?;
            let port = read_u16(packet, start + 4)?;
            let (target, next) = decode_dns_name(packet, start + 6)?;
            if next != end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS SRV record contains trailing bytes",
                });
            }
            Ok(DnsRecordData::Srv {
                priority,
                weight,
                port,
                target,
            })
        }
        35 => {
            if rdata.len() < 7 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS NAPTR record is truncated",
                });
            }
            let order = read_u16(packet, start)?;
            let preference = read_u16(packet, start + 2)?;
            let mut pos = start + 4;
            let flags = read_char_string(packet, &mut pos, end)?;
            let service = read_char_string(packet, &mut pos, end)?;
            let regexp = read_char_string(packet, &mut pos, end)?;
            if pos >= end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS NAPTR replacement field is missing",
                });
            }
            let (replacement, next) = decode_dns_name(packet, pos)?;
            if next != end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS NAPTR record contains trailing bytes",
                });
            }
            Ok(DnsRecordData::Naptr {
                order,
                preference,
                flags,
                service,
                regexp,
                replacement,
            })
        }
        _ => Ok(DnsRecordData::Other {
            rtype,
            rdata: rdata.to_vec(),
        }),
    }
}

fn read_char_string(packet: &[u8], pos: &mut usize, end: usize) -> Result<String, NodeCoreError> {
    if *pos >= end {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS character-string length byte missing",
        });
    }
    let len = usize::from(packet[*pos]);
    if len > DNS_MAX_CHAR_STRING_LEN || *pos + 1 + len > end {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS character-string exceeds RDATA bounds",
        });
    }
    let slice = &packet[*pos + 1..*pos + 1 + len];
    *pos += 1 + len;
    Ok(String::from_utf8_lossy(slice).into_owned())
}

fn decode_dns_name(packet: &[u8], start_offset: usize) -> Result<(String, usize), NodeCoreError> {
    let mut labels: Vec<String> = Vec::new();
    let mut total_len = 0usize;
    let mut offset = start_offset;
    let mut return_offset: Option<usize> = None;
    let mut jumps = 0usize;

    loop {
        if offset >= packet.len() {
            return Err(NodeCoreError::InvalidInput {
                reason: "DNS domain name extends past packet end",
            });
        }
        let len_byte = packet[offset];
        match len_byte & 0xC0 {
            0x00 => {
                let label_len = usize::from(len_byte);
                if label_len == 0 {
                    let final_next = return_offset.unwrap_or(offset + 1);
                    if labels.is_empty() {
                        return Ok((".".to_owned(), final_next));
                    }
                    return Ok((labels.join("."), final_next));
                }
                if label_len > DNS_MAX_LABEL_LEN {
                    return Err(NodeCoreError::InputTooLarge {
                        limit: DNS_MAX_LABEL_LEN,
                        actual: Some(label_len),
                    });
                }
                let label_start = offset + 1;
                let label_end = label_start + label_len;
                if label_end > packet.len() {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "DNS label extends past packet end",
                    });
                }
                let added = label_len + usize::from(!labels.is_empty());
                total_len += added;
                if total_len > DNS_MAX_NAME_LEN {
                    return Err(NodeCoreError::InputTooLarge {
                        limit: DNS_MAX_NAME_LEN,
                        actual: Some(total_len),
                    });
                }
                let label_bytes = &packet[label_start..label_end];
                if !label_bytes
                    .iter()
                    .all(|&b| b.is_ascii() && b >= 0x21 && b != 0x7f)
                {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "DNS response label contains invalid bytes",
                    });
                }
                labels.push(String::from_utf8_lossy(label_bytes).into_owned());
                offset = label_end;
            }
            0xC0 => {
                if offset + 1 >= packet.len() {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "truncated DNS compression pointer",
                    });
                }
                jumps += 1;
                if jumps > DNS_MAX_POINTER_JUMPS {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "DNS compression pointer jump limit exceeded",
                    });
                }
                let ptr = ((usize::from(len_byte & 0x3F)) << 8) | usize::from(packet[offset + 1]);
                // Enforce strict backward progress past the 12-byte header to eliminate cycles.
                if ptr < 12 || ptr >= offset {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "invalid or cyclic DNS compression pointer target",
                    });
                }
                if return_offset.is_none() {
                    return_offset = Some(offset + 2);
                }
                offset = ptr;
            }
            _ => {
                return Err(NodeCoreError::InvalidInput {
                    reason: "invalid DNS label type bits",
                });
            }
        }
    }
}

fn read_u16(packet: &[u8], offset: usize) -> Result<u16, NodeCoreError> {
    let bytes: [u8; 2] = packet
        .get(offset..offset + 2)
        .and_then(|s| s.try_into().ok())
        .ok_or(NodeCoreError::InvalidInput {
            reason: "truncated 16-bit integer in DNS packet",
        })?;
    Ok(u16::from_be_bytes(bytes))
}

fn read_u32(packet: &[u8], offset: usize) -> Result<u32, NodeCoreError> {
    let bytes: [u8; 4] = packet
        .get(offset..offset + 4)
        .and_then(|s| s.try_into().ok())
        .ok_or(NodeCoreError::InvalidInput {
            reason: "truncated 32-bit integer in DNS packet",
        })?;
    Ok(u32::from_be_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::NodeCoreErrorCode;

    #[test]
    fn ip_classification_is_strict() {
        assert_eq!(is_ip("0.0.0.0"), 4);
        assert_eq!(is_ip("192.168.1.1"), 4);
        assert_eq!(is_ip("::1"), 6);
        assert_eq!(is_ip("2001:db8::1"), 6);
        assert_eq!(is_ip("::ffff:127.0.0.1"), 6);

        // Reject whitespace, ports, brackets, leading zeros, zone IDs
        for bad in [
            "",
            " 127.0.0.1",
            "127.0.0.1 ",
            "127.0.0.1:8080",
            "01.02.03.04",
            "256.0.0.1",
            "[::1]",
            "[::1]:443",
            "fe80::1%eth0",
            "example.com",
        ] {
            assert_eq!(is_ip(bad), 0, "expected 0 for {bad:?}");
            assert!(!is_ipv4(bad));
            assert!(!is_ipv6(bad));
        }
    }

    #[test]
    fn blocklist_subnet_and_range_containment() {
        let v4: Ipv4Addr = "10.20.30.40".parse().unwrap();
        let net4: Ipv4Addr = "10.20.0.0".parse().unwrap();
        assert!(ipv4_in_subnet(v4, net4, 16).unwrap());
        assert!(!ipv4_in_subnet(v4, net4, 24).unwrap());
        assert!(ipv4_in_subnet(v4, net4, 0).unwrap());
        assert_eq!(
            ipv4_in_subnet(v4, net4, 33).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        let v6: Ipv6Addr = "2001:db8:abcd::1".parse().unwrap();
        let net6: Ipv6Addr = "2001:db8::".parse().unwrap();
        assert!(ipv6_in_subnet(v6, net6, 32).unwrap());
        assert!(!ipv6_in_subnet(v6, net6, 64).unwrap());
        assert_eq!(
            ipv6_in_subnet(v6, net6, 129).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        // IPv4-mapped IPv6 against IPv4 subnet and range
        let mapped: IpAddr = "::ffff:10.20.30.40".parse().unwrap();
        assert!(ip_in_subnet(mapped, IpAddr::V4(net4), 16).unwrap());
        assert!(
            ip_in_range(
                mapped,
                IpAddr::V4("10.20.0.1".parse().unwrap()),
                IpAddr::V4("10.20.255.254".parse().unwrap()),
            )
            .unwrap()
        );

        // Inverted range rejected
        assert_eq!(
            ip_in_range(
                IpAddr::V4(v4),
                IpAddr::V4("10.20.0.10".parse().unwrap()),
                IpAddr::V4("10.20.0.1".parse().unwrap()),
            )
            .unwrap_err()
            .code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    #[test]
    fn dns_query_builds_and_validates_bounds() {
        let pkt = build_dns_query(0x1234, "example.com", DnsRecordType::A.as_u16()).unwrap();
        assert_eq!(&pkt[0..2], &[0x12, 0x34]);
        assert_eq!(&pkt[2..4], &[0x01, 0x00]); // RD=1
        assert_eq!(&pkt[4..6], &[0x00, 0x01]); // QDCOUNT=1
        // Labels: 7 example 3 com 0
        assert_eq!(pkt[12], 7);
        assert_eq!(&pkt[13..20], b"example");
        assert_eq!(pkt[20], 3);
        assert_eq!(&pkt[21..24], b"com");
        assert_eq!(pkt[24], 0);
        assert_eq!(&pkt[25..29], &[0x00, 0x01, 0x00, 0x01]);

        let root_pkt = build_dns_query(1, ".", DnsRecordType::Ns.as_u16()).unwrap();
        assert_eq!(root_pkt[12], 0);

        assert_eq!(
            build_dns_query(1, "", 1).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            build_dns_query(1, "a..b", 1).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            build_dns_query(1, &format!("{}.com", "a".repeat(64)), 1)
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InputTooLarge
        );
        let long_name = vec!["a".repeat(50); 5].join("."); // 5*50 + 4 = 254 > 253
        assert_eq!(
            build_dns_query(1, &long_name, 1).unwrap_err().code(),
            NodeCoreErrorCode::InputTooLarge
        );
        assert_eq!(
            build_dns_query(1, "example.com", 9999).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    fn build_test_response(
        id: u16,
        flags: u16,
        question: &[u8],
        answers: &[u8],
        ancount: u16,
    ) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&id.to_be_bytes());
        p.extend_from_slice(&flags.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes()); // qdcount
        p.extend_from_slice(&ancount.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());
        p.extend_from_slice(question);
        p.extend_from_slice(answers);
        p
    }

    #[test]
    fn dns_response_decodes_all_supported_record_types() {
        // Question: example.com, A (1), IN (1)
        let mut q = encode_dns_name("example.com").unwrap();
        let q_len = q.len();
        q.extend_from_slice(&1u16.to_be_bytes());
        q.extend_from_slice(&1u16.to_be_bytes());

        // Compressed pointer to offset 12 (example.com)
        let ptr_name = [0xC0u8, 12u8];
        let mut ans = Vec::new();

        // 1. A: 93.184.216.34
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&300u32.to_be_bytes());
        ans.extend_from_slice(&4u16.to_be_bytes());
        ans.extend_from_slice(&[93, 184, 216, 34]);

        // 2. AAAA: 2001:db8::1
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&28u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&300u32.to_be_bytes());
        ans.extend_from_slice(&16u16.to_be_bytes());
        let v6: Ipv6Addr = "2001:db8::1".parse().unwrap();
        ans.extend_from_slice(&v6.octets());

        // 3. MX: 10 mail.example.com (using compression pointer to offset 12)
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&15u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&600u32.to_be_bytes());
        let mut mx_rdata = vec![0x00, 10]; // pref 10
        mx_rdata.push(4);
        mx_rdata.extend_from_slice(b"mail");
        mx_rdata.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&(mx_rdata.len() as u16).to_be_bytes());
        ans.extend_from_slice(&mx_rdata);

        // 4. TXT: "v=spf1" " -all"
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&16u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&120u32.to_be_bytes());
        let mut txt_rdata = Vec::new();
        txt_rdata.push(6);
        txt_rdata.extend_from_slice(b"v=spf1");
        txt_rdata.push(5);
        txt_rdata.extend_from_slice(b" -all");
        ans.extend_from_slice(&(txt_rdata.len() as u16).to_be_bytes());
        ans.extend_from_slice(&txt_rdata);

        // 5. SRV: 0 5 5060 sip.example.com
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&33u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&60u32.to_be_bytes());
        let mut srv_rdata = Vec::new();
        srv_rdata.extend_from_slice(&0u16.to_be_bytes());
        srv_rdata.extend_from_slice(&5u16.to_be_bytes());
        srv_rdata.extend_from_slice(&5060u16.to_be_bytes());
        srv_rdata.extend_from_slice(&encode_dns_name("sip.example.com").unwrap());
        ans.extend_from_slice(&(srv_rdata.len() as u16).to_be_bytes());
        ans.extend_from_slice(&srv_rdata);

        // 6. SOA
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&6u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&60u32.to_be_bytes());
        let mut soa_rdata = Vec::new();
        soa_rdata.extend_from_slice(&encode_dns_name("ns1.example.com").unwrap());
        soa_rdata.extend_from_slice(&encode_dns_name("hostmaster.example.com").unwrap());
        soa_rdata.extend_from_slice(&1u32.to_be_bytes());
        soa_rdata.extend_from_slice(&7200u32.to_be_bytes());
        soa_rdata.extend_from_slice(&900u32.to_be_bytes());
        soa_rdata.extend_from_slice(&1209600u32.to_be_bytes());
        soa_rdata.extend_from_slice(&86400u32.to_be_bytes());
        ans.extend_from_slice(&(soa_rdata.len() as u16).to_be_bytes());
        ans.extend_from_slice(&soa_rdata);

        // 7. NAPTR
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&35u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&60u32.to_be_bytes());
        let mut naptr_rdata = Vec::new();
        naptr_rdata.extend_from_slice(&100u16.to_be_bytes());
        naptr_rdata.extend_from_slice(&10u16.to_be_bytes());
        naptr_rdata.push(1);
        naptr_rdata.extend_from_slice(b"s");
        naptr_rdata.push(7);
        naptr_rdata.extend_from_slice(b"SIP+D2U");
        naptr_rdata.push(0);
        naptr_rdata.extend_from_slice(&encode_dns_name("_sip._udp.example.com").unwrap());
        ans.extend_from_slice(&(naptr_rdata.len() as u16).to_be_bytes());
        ans.extend_from_slice(&naptr_rdata);

        // 8. NS / CNAME / PTR
        for (rtype, target) in [
            (2u16, "ns1.example.com"),
            (5, "alias.example.com"),
            (12, "host.example.com"),
        ] {
            ans.extend_from_slice(&ptr_name);
            ans.extend_from_slice(&rtype.to_be_bytes());
            ans.extend_from_slice(&1u16.to_be_bytes());
            ans.extend_from_slice(&300u32.to_be_bytes());
            let name_bytes = encode_dns_name(target).unwrap();
            ans.extend_from_slice(&(name_bytes.len() as u16).to_be_bytes());
            ans.extend_from_slice(&name_bytes);
        }

        let _ = q_len;
        let pkt = build_test_response(0x4242, 0x8180, &q, &ans, 10);
        let parsed = parse_dns_response(&pkt, 0x4242, 255).unwrap();
        assert_eq!(parsed.id, 0x4242);
        assert_eq!(parsed.rcode, 0);
        assert!(parsed.recursion_available);
        assert_eq!(parsed.answers.len(), 10);
        assert_eq!(
            parsed.answers[0].data,
            DnsRecordData::A(Ipv4Addr::new(93, 184, 216, 34))
        );
        assert_eq!(parsed.answers[1].data, DnsRecordData::Aaaa(v6));
        assert_eq!(
            parsed.answers[2].data,
            DnsRecordData::Mx {
                preference: 10,
                exchange: "mail.example.com".to_owned()
            }
        );
        assert_eq!(
            parsed.answers[3].data,
            DnsRecordData::Txt(vec![b"v=spf1".to_vec(), b" -all".to_vec()])
        );
        assert_eq!(
            parsed.answers[4].data,
            DnsRecordData::Srv {
                priority: 0,
                weight: 5,
                port: 5060,
                target: "sip.example.com".to_owned()
            }
        );
        assert!(matches!(
            parsed.answers[5].data,
            DnsRecordData::Soa { serial: 1, .. }
        ));
        assert!(matches!(
            parsed.answers[6].data,
            DnsRecordData::Naptr {
                order: 100,
                preference: 10,
                ..
            }
        ));
        assert_eq!(
            parsed.answers[7].data,
            DnsRecordData::Ns("ns1.example.com".to_owned())
        );
        assert_eq!(
            parsed.answers[8].data,
            DnsRecordData::Cname("alias.example.com".to_owned())
        );
        assert_eq!(
            parsed.answers[9].data,
            DnsRecordData::Ptr("host.example.com".to_owned())
        );
    }

    #[test]
    fn dns_parser_rejects_compression_bombs_and_malformed_packets() {
        // 1. Self-referential pointer loop at offset 12 -> 12
        let self_loop = [
            0x00, 0x01, 0x81, 0x80, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 12, 0x00,
            0x01, 0x00, 0x01,
        ];
        assert_eq!(
            parse_dns_response(&self_loop, 1, 1).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        // 2. Mutual 2-cycle pointer loop (12 -> 14, 14 -> 12)
        let two_cycle = [
            0x00, 0x01, 0x81, 0x80, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 14, 0xC0,
            12, 0x00, 0x01, 0x00, 0x01,
        ];
        assert_eq!(
            parse_dns_response(&two_cycle, 1, 1).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        // 3. Pointer into header (offset < 12)
        let header_ptr = [
            0x00, 0x01, 0x81, 0x80, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00,
            0x00, 0x01, 0x00, 0x01,
        ];
        assert_eq!(
            parse_dns_response(&header_ptr, 1, 1).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        // 4. Chain of 18 backward pointers (> DNS_MAX_POINTER_JUMPS = 16)
        let mut chain = vec![
            0x00, 0x01, 0x81, 0x80, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        // offset 12: "a" + root
        chain.extend_from_slice(&[1, b'a', 0]); // len 3, ends at 15
        // offset 15..51: 18 pointers, each pointing 2 bytes back (start at 12)
        let mut prev = 12u16;
        for _ in 0..18 {
            let cur = chain.len() as u16;
            chain.push(0xC0 | ((prev >> 8) as u8));
            chain.push((prev & 0xFF) as u8);
            prev = cur;
        }
        // Question points to last pointer at `prev` (or decode directly at `prev`)
        assert_eq!(
            decode_dns_name(&chain, usize::from(prev))
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidInput
        );

        // 5. Oversized RR count (> 512)
        let too_many_rrs = [
            0x00, 0x01, 0x81, 0x80, 0x00, 0x00, 0x02, 0x01, 0x00, 0x00, 0x00,
            0x00, // ancount=513
        ];
        assert_eq!(
            parse_dns_response(&too_many_rrs, 1, 1).unwrap_err().code(),
            NodeCoreErrorCode::InputTooLarge
        );

        // 6. Truncated inputs must never panic
        for len in 0..=12 {
            assert!(parse_dns_response(&self_loop[..len], 1, 1).is_err());
        }
    }
}
