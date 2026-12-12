//! Bounded DNS requests. UDP sockets are connected to the selected resolver,
//! and the shared wire parser verifies each untrusted response.

use std::net::{Ipv4Addr, Ipv6Addr, UdpSocket};

use vaeljs_node_core::net::{
    DnsRecordData, DnsRecordType, DnsResponse, build_dns_query, dns_data_to_json, dns_lookup_rows,
    dns_service, parse_dns_response_checked,
};

use super::*;

const DNS_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PACKET: usize = 4096;
const MAX_SERVERS: usize = 16;
// Compressed names can expand to 253 bytes per name across up to 512 records.
// Includes decoded DTOs, JSON conversion and completion payload.
pub(super) const RESPONSE_BYTES: usize = 1024 * 1024;
pub(super) const LOOKUP_BYTES: usize = 16 * 1024;

pub(super) fn servers() -> Vec<String> {
    #[cfg(windows)]
    return Vec::new();
    #[cfg(not(windows))]
    {
        let Ok(file) = std::fs::File::open("/etc/resolv.conf") else {
            return Vec::new();
        };
        let mut bytes = Vec::new();
        if file.take(16 * 1024).read_to_end(&mut bytes).is_err() {
            return Vec::new();
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return Vec::new();
        };
        text.lines()
            .filter_map(|line| {
                let mut words = line.split('#').next()?.split_whitespace();
                if words.next()? != "nameserver" {
                    return None;
                }
                let ip = words.next()?.parse::<IpAddr>().ok()?;
                Some(ip.to_string())
            })
            .take(MAX_SERVERS)
            .collect()
    }
}

pub(super) fn lookup_rows(addresses: Vec<SocketAddr>) -> Json {
    json!(dns_lookup_rows(addresses, 0))
}

pub(super) fn service(args: &Args<'_, '_>) -> Result<Json> {
    let address = args
        .text(0, 64)?
        .parse()
        .map_err(|_| INVALID.throw(args.0))?;
    Ok(json!(dns_service(address, args.port(1, true)?)))
}

fn server(raw: &str) -> Option<SocketAddr> {
    raw.parse::<IpAddr>()
        .map(|ip| SocketAddr::new(ip, 53))
        .ok()
        .or_else(|| {
            raw.parse::<SocketAddr>()
                .ok()
                .filter(|addr| addr.port() != 0)
        })
}

pub(super) struct Request {
    name: String,
    rrtype: DnsRecordType,
    servers: VecDeque<SocketAddr>,
    local_v4: Ipv4Addr,
    local_v6: Ipv6Addr,
}

impl Request {
    pub(super) fn parse(args: &Args<'_, '_>) -> Result<Self> {
        let name = host_name(args)?;
        let rrtype = match args.text(1, 8)?.to_ascii_uppercase().as_str() {
            "A" => DnsRecordType::A,
            "AAAA" => DnsRecordType::Aaaa,
            "CNAME" => DnsRecordType::Cname,
            "NS" => DnsRecordType::Ns,
            "PTR" => DnsRecordType::Ptr,
            "TXT" => DnsRecordType::Txt,
            "MX" => DnsRecordType::Mx,
            "SRV" => DnsRecordType::Srv,
            "SOA" => DnsRecordType::Soa,
            "NAPTR" => DnsRecordType::Naptr,
            "ANY" => DnsRecordType::Any,
            _ => return Err(INVALID.throw(args.0)),
        };
        let list = args.get::<rquickjs::Array<'_>>(2)?;
        if list.len() > MAX_SERVERS {
            return Err(INVALID.throw(args.0));
        }
        let mut servers = VecDeque::with_capacity(list.len());
        for i in 0..list.len() {
            let raw = bounded_text(args.0, list.get(i)?, 64)?;
            servers.push_back(server(&raw).ok_or_else(|| INVALID.throw(args.0))?);
        }
        let local = args.opts(3)?;
        let local_v4 = local
            .text("localIpv4", 64)?
            .map(|ip| ip.parse())
            .transpose()
            .map_err(|_| INVALID.throw(args.0))?
            .unwrap_or(Ipv4Addr::UNSPECIFIED);
        let local_v6 = local
            .text("localIpv6", 64)?
            .map(|ip| ip.parse())
            .transpose()
            .map_err(|_| INVALID.throw(args.0))?
            .unwrap_or(Ipv6Addr::UNSPECIFIED);
        Ok(Self {
            name,
            rrtype,
            servers,
            local_v4,
            local_v6,
        })
    }
}

pub(super) struct Query {
    request: Request,
    socket: Option<UdpSocket>,
    id: u16,
    packet: Vec<u8>,
    deadline: Instant,
    attempt: Instant,
    sent: bool,
    last: NetError,
    pub(super) permit: ByteReservation,
}

impl Query {
    pub(super) fn start(request: Request, permit: ByteReservation) -> NetResult<Self> {
        let id = vaeljs_std::crypto::envelope::random_bytes(2)
            .map_err(|_| NetError("EIO", "DNS transaction randomness unavailable"))?;
        let id = u16::from_be_bytes([id[0], id[1]]);
        let packet = build_dns_query(id, &request.name, request.rrtype.as_u16())
            .map_err(|_| NetError("EBADNAME", "Invalid DNS query name"))?;
        let now = Instant::now();
        Ok(Self {
            request,
            socket: None,
            id,
            packet,
            deadline: now + DNS_TIMEOUT,
            attempt: now,
            sent: false,
            last: NetError("ECONNREFUSED", "No reachable DNS server"),
            permit,
        })
    }

    fn open(&mut self, now: Instant) -> NetResult<()> {
        let count = self.request.servers.len() as u32;
        let addr = self.request.servers.pop_front().ok_or(self.last)?;
        self.attempt = now + self.deadline.saturating_duration_since(now) / count;
        let bind = if addr.is_ipv4() {
            SocketAddr::new(self.request.local_v4.into(), 0)
        } else {
            SocketAddr::new(self.request.local_v6.into(), 0)
        };
        let udp = UdpSocket::bind(bind).map_err(NetError::io)?;
        udp.set_nonblocking(true).map_err(NetError::io)?;
        udp.connect(addr).map_err(NetError::io)?;
        self.socket = Some(udp);
        self.sent = false;
        Ok(())
    }

    pub(super) fn poll(&mut self) -> Option<NetResult<Json>> {
        let now = Instant::now();
        if now >= self.deadline {
            return Some(Err(TIMEOUT));
        }
        if self.socket.is_some() && now >= self.attempt {
            self.socket = None;
            self.last = TIMEOUT;
        }
        if self.socket.is_none()
            && let Err(error) = self.open(now)
        {
            self.last = error;
            return self.request.servers.is_empty().then_some(Err(error));
        }
        let sock = self.socket.as_ref()?;
        let receive = (|| {
            if !self.sent {
                match ready(|| sock.send(&self.packet))? {
                    None => return Ok(None),
                    Some(n) if n == self.packet.len() => self.sent = true,
                    _ => return Err(NetError("EIO", "Incomplete DNS datagram send")),
                }
            }
            let mut packet = [0u8; MAX_PACKET + 1];
            let Some(n) = ready(|| match sock.recv(&mut packet) {
                #[cfg(windows)]
                Err(e) if e.raw_os_error() == Some(10040) => Ok(MAX_PACKET + 1),
                result => result,
            })?
            else {
                return Ok(None);
            };
            if !(12..=MAX_PACKET).contains(&n) || packet[2] & 0x7a != 0 {
                return Ok(None);
            }
            let response = parse_dns_response_checked(
                &packet[..n],
                self.id,
                &self.request.name,
                self.request.rrtype.as_u16(),
            )
            .ok();
            Ok(response.filter(|res| valid(res, &self.request.name, self.request.rrtype)))
        })();
        match receive {
            Ok(Some(response)) => Some(rows(response, self.request.rrtype)),
            Ok(None) => None,
            Err(error) => {
                self.socket = None;
                self.last = error;
                self.request.servers.is_empty().then_some(Err(error))
            }
        }
    }
}

fn valid(response: &DnsResponse, name: &str, rrtype: DnsRecordType) -> bool {
    if response.truncated
        || response.rcode > 5
        || response
            .answers
            .iter()
            .chain(&response.authorities)
            .chain(&response.additionals)
            .any(|rr| rr.class != 1)
    {
        return false;
    }
    let mut chain = vec![if name == "." {
        name
    } else {
        name.trim_end_matches('.')
    }];
    loop {
        let Some(owner) = chain.last() else {
            return false;
        };
        let mut cnames = response.answers.iter().filter_map(|rr| {
            if rr.name.eq_ignore_ascii_case(owner)
                && let DnsRecordData::Cname(target) = &rr.data
            {
                return Some(target.as_str());
            }
            None
        });
        let Some(target) = cnames.next() else { break };
        if chain.len() >= 16
            || cnames.next().is_some()
            || chain.iter().any(|name| name.eq_ignore_ascii_case(target))
        {
            return false;
        }
        chain.push(target);
    }
    let terminal = chain[chain.len() - 1];
    response.answers.iter().all(|rr| {
        if matches!(rrtype, DnsRecordType::Any | DnsRecordType::Cname)
            || matches!(rr.data, DnsRecordData::Cname(_))
        {
            chain.iter().any(|name| rr.name.eq_ignore_ascii_case(name))
        } else {
            rr.name.eq_ignore_ascii_case(terminal)
        }
    })
}

fn rows(response: DnsResponse, rrtype: DnsRecordType) -> NetResult<Json> {
    match response.rcode {
        0 => {}
        1 => return Err(NetError("EFORMERR", "DNS query returned FORMERR")),
        2 => return Err(NetError("ESERVFAIL", "DNS query returned SERVFAIL")),
        3 => return Err(NOT_FOUND),
        4 => return Err(NetError("ENOTIMP", "DNS query returned NOTIMP")),
        5 => return Err(NetError("EREFUSED", "DNS query returned REFUSED")),
        _ => return Err(NetError("EBADRESP", "Invalid DNS response code")),
    }
    let any = rrtype == DnsRecordType::Any;
    let values = response
        .answers
        .into_iter()
        .filter(|r| any || r.rtype == rrtype.as_u16())
        .filter_map(|r| dns_data_to_json(r.data, r.ttl, any))
        .collect::<Vec<_>>();
    if values.is_empty() {
        Err(NetError("ENODATA", "DNS query returned no records"))
    } else {
        Ok(Json::Array(values))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vaeljs_node_core::net::DnsRecord;

    #[test]
    fn ordinary_queries_require_data_on_the_terminal_cname_owner() {
        let record = |name: &str, kind: DnsRecordType, data| DnsRecord {
            name: name.into(),
            rtype: kind.as_u16(),
            class: 1,
            ttl: 1,
            data,
        };
        let cname = |name, target: &str| {
            record(
                name,
                DnsRecordType::Cname,
                DnsRecordData::Cname(target.into()),
            )
        };
        let address = |name| {
            record(
                name,
                DnsRecordType::A,
                DnsRecordData::A([192, 0, 2, 1].into()),
            )
        };
        let mut response = DnsResponse {
            id: 1,
            rcode: 0,
            authoritative: false,
            truncated: false,
            recursion_available: true,
            answers: vec![
                cname("Start.example", "middle.example"),
                cname("Middle.example", "end.example"),
                address("End.example"),
            ],
            authorities: vec![],
            additionals: vec![],
        };
        assert!(valid(&response, "start.example.", DnsRecordType::A));
        response.answers.push(address("middle.example"));
        assert!(!valid(&response, "start.example", DnsRecordType::A));
        assert!(valid(&response, "start.example", DnsRecordType::Any));
        assert!(valid(&response, "start.example", DnsRecordType::Cname));
    }
}
