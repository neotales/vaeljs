//! Bounded DNS requests. UDP sockets are connected to the selected resolver,
//! and the shared wire parser verifies each untrusted response.

use std::net::{Ipv4Addr, Ipv6Addr, TcpStream, UdpSocket};

use vaeljs_node_core::net::{
    DnsRecordType, DnsResponse, build_dns_query, dns_answers_to_json, dns_lookup_rows_hints,
    dns_service, parse_dns_response_checked,
};

use super::*;

const DNS_TIMEOUT: Duration = Duration::from_secs(5);
/// NDNS-16: DNS wire-query timeouts report `ETIMEOUT` (matching
/// `dns.TIMEOUT` and the V8 backend), not the generic net `ETIMEDOUT`.
const DNS_TIMEOUT_ERR: NetError = NetError("ETIMEOUT", "DNS query timed out");
const MAX_PACKET: usize = 4096;
const MAX_SERVERS: usize = 16;
// Compressed names can expand to 253 bytes per name across up to 512
// records, but a 4 KiB wire packet bounds the decoded expansion far
// below the old 1 MiB reservation (NDNS-10); 256 KiB covers decoded
// DTOs, JSON conversion and the completion payload with headroom.
pub(super) const RESPONSE_BYTES: usize = 256 * 1024;
pub(super) const LOOKUP_BYTES: usize = 16 * 1024;

pub(super) fn servers() -> Vec<String> {
    // NDNS-21: shared mtime-cached reader (also used by V8).
    vaeljs_node_core::net::system_dns_servers_cached()
}

pub(super) fn lookup_rows(addresses: Vec<SocketAddr>, family: u8, hints: u32) -> Json {
    json!(dns_lookup_rows_hints(addresses, family, hints))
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
    all_servers: Vec<SocketAddr>,
    local_v4: Ipv4Addr,
    local_v6: Ipv6Addr,
    /// NDNS-05: overall budget (timeout x tries, capped by maxTimeout).
    budget: Duration,
    /// NDNS-05: per-attempt timeout; every server attempt is bounded by
    /// this (and by the overall deadline), never the whole budget.
    per_attempt: Duration,
    /// NDNS-05: rounds over the server list.
    tries: u32,
    /// NDNS-04: JS Resolver cancel token, if any.
    token: Option<u32>,
}

impl Request {
    pub(super) fn token(&self) -> Option<u32> {
        self.token
    }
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
            "CAA" => DnsRecordType::Caa,
            "TLSA" => DnsRecordType::Tlsa,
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
        // NDNS-05: Resolver timeout/tries/maxTimeout forwarded by JS.
        let query_opts = args.opts(4)?;
        const MAX_BUDGET_MS: f64 = 2_147_483_647.0;
        let number = |name: &str| -> Result<Option<f64>> {
            match query_opts.get::<f64>(name)? {
                Some(value)
                    if value.is_finite()
                        && value.fract() == 0.0
                        && (-1.0..=MAX_BUDGET_MS).contains(&value) =>
                {
                    Ok(Some(value))
                }
                Some(_) => Err(INVALID.throw(args.0)),
                None => Ok(None),
            }
        };
        let timeout_ms = match number("timeoutMs")? {
            Some(0.0) | Some(-1.0) | None => DNS_TIMEOUT.as_millis() as u64,
            Some(ms) => ms as u64,
        };
        let tries = match number("tries")? {
            Some(value) if value >= 1.0 => (value as u32).clamp(1, 32),
            Some(_) => return Err(INVALID.throw(args.0)),
            None => 1,
        };
        let max_timeout_ms = match number("maxTimeoutMs")? {
            Some(value) if value > 0.0 => value as u64,
            _ => 0,
        };
        let mut budget_ms = timeout_ms.saturating_mul(u64::from(tries));
        if max_timeout_ms > 0 {
            budget_ms = budget_ms.min(max_timeout_ms);
        }
        budget_ms = budget_ms.min(2_147_483_647);
        let token = match query_opts.get::<f64>("token")? {
            Some(value) if value.fract() == 0.0 && (1.0..=4294967295.0).contains(&value) => {
                Some(value as u32)
            }
            Some(_) => return Err(INVALID.throw(args.0)),
            None => None,
        };
        let all_servers: Vec<SocketAddr> = servers.iter().copied().collect();
        Ok(Self {
            name,
            rrtype,
            servers,
            all_servers,
            local_v4,
            local_v6,
            budget: Duration::from_millis(budget_ms),
            per_attempt: Duration::from_millis(timeout_ms.min(2_147_483_647)),
            tries,
            token,
        })
    }
}

/// NDNS-07: nonblocking TCP fallback phases, polled by the driver
/// exactly like the UDP socket (zero extra OS threads, instant
/// cancellation on `Query` drop, no slowloris: every phase is bounded
/// by the attempt deadline).
#[derive(Clone, Copy, PartialEq, Eq)]
enum TcpPhase {
    Connecting,
    Writing,
    ReadingLen,
    ReadingBody,
}

pub(super) struct Query {
    request: Request,
    socket: Option<UdpSocket>,
    server: Option<SocketAddr>,
    /// NDNS-07: in-flight nonblocking TCP fallback state.
    tcp: Option<TcpStream>,
    tcp_phase: TcpPhase,
    tcp_framed: Vec<u8>,
    tcp_write_off: usize,
    tcp_len_buf: [u8; 2],
    tcp_len_off: usize,
    tcp_buf: Vec<u8>,
    tcp_off: usize,
    rounds_left: u32,
    id: u16,
    packet: Vec<u8>,
    deadline: Instant,
    attempt: Instant,
    sent: bool,
    last: NetError,
    pub(super) permit: ByteReservation,
}

impl Query {
    /// NDNS-04: JS cancel token for this query, if supplied.
    pub(super) fn token(&self) -> Option<u32> {
        self.request.token
    }

    pub(super) fn start(request: Request, permit: ByteReservation) -> NetResult<Self> {
        let id = vaeljs_std::crypto::envelope::random_bytes(2)
            .map_err(|_| NetError("EIO", "DNS transaction randomness unavailable"))?;
        let id = u16::from_be_bytes([id[0], id[1]]);
        let packet = build_dns_query(id, &request.name, request.rrtype.as_u16())
            .map_err(|_| NetError("EBADNAME", "Invalid DNS query name"))?;
        let now = Instant::now();
        // NDNS-14: an explicitly empty server list is an error, never a
        // fall back to system servers.
        let last = if request.servers.is_empty() {
            NetError("UNKNOWN_ARES_ERROR", "No DNS servers configured")
        } else {
            NetError("ECONNREFUSED", "No reachable DNS server")
        };
        let rounds_left = request.tries;
        let budget = request.budget;
        Ok(Self {
            request,
            socket: None,
            server: None,
            tcp: None,
            tcp_phase: TcpPhase::Connecting,
            tcp_framed: Vec::new(),
            tcp_write_off: 0,
            tcp_len_buf: [0; 2],
            tcp_len_off: 0,
            tcp_buf: Vec::new(),
            tcp_off: 0,
            rounds_left,
            id,
            packet,
            deadline: now
                .checked_add(budget)
                .unwrap_or_else(|| now + Duration::from_millis(2_147_483_647)),
            attempt: now,
            sent: false,
            last,
            permit,
        })
    }

    fn open(&mut self, now: Instant) -> NetResult<()> {
        let count = self.request.servers.len() as u32;
        let addr = self.request.servers.pop_front().ok_or(self.last)?;
        // Per-attempt bound first, then the per-round server share, then
        // the overall deadline (NDNS-05/NDNS-09).
        let per_attempt = now
            .checked_add(self.request.per_attempt)
            .unwrap_or(self.deadline);
        let share = now
            .checked_add(self.deadline.saturating_duration_since(now) / count)
            .unwrap_or(self.deadline);
        self.attempt = per_attempt.min(share).min(self.deadline);
        let bind = if addr.is_ipv4() {
            SocketAddr::new(self.request.local_v4.into(), 0)
        } else {
            SocketAddr::new(self.request.local_v6.into(), 0)
        };
        let udp = UdpSocket::bind(bind).map_err(NetError::io)?;
        udp.set_nonblocking(true).map_err(NetError::io)?;
        udp.connect(addr).map_err(NetError::io)?;
        self.socket = Some(udp);
        self.server = Some(addr);
        self.sent = false;
        Ok(())
    }

    /// NDNS-07: starts the nonblocking TCP fallback to `addr`, honoring
    /// the `setLocalAddress` binds. All phases are bounded by
    /// `self.attempt`; dropping the query (cancellation) drops the
    /// socket immediately — no detached thread, no slowloris hold.
    fn start_tcp(&mut self, addr: SocketAddr) -> NetResult<()> {
        let local = if addr.is_ipv4() {
            SocketAddr::new(self.request.local_v4.into(), 0)
        } else {
            SocketAddr::new(self.request.local_v6.into(), 0)
        };
        let stream =
            vaeljs_node_core::net::connect_tcp_nonblocking(local, addr).map_err(NetError::io)?;
        let mut framed = Vec::with_capacity(self.packet.len() + 2);
        framed.extend_from_slice(
            &u16::try_from(self.packet.len())
                .unwrap_or(u16::MAX)
                .to_be_bytes(),
        );
        framed.extend_from_slice(&self.packet);
        self.tcp_framed = framed;
        self.tcp_write_off = 0;
        self.tcp_len_buf = [0; 2];
        self.tcp_len_off = 0;
        self.tcp_buf = Vec::new();
        self.tcp_off = 0;
        self.tcp_phase = TcpPhase::Connecting;
        self.tcp = Some(stream);
        Ok(())
    }

    /// Advances the TCP fallback by one nonblocking step.
    /// `None` = in progress, `Some(Err)` = terminal failure.
    fn poll_tcp(&mut self, now: Instant) -> Option<NetResult<DnsResponse>> {
        if now >= self.attempt {
            return Some(Err(DNS_TIMEOUT_ERR));
        }
        let stream = self.tcp.as_ref()?;
        match self.tcp_phase {
            TcpPhase::Connecting => {
                match vaeljs_node_core::net::tcp_connect_error(stream) {
                    Ok(Some(error)) => return Some(Err(NetError::io(error))),
                    Ok(None) => {}
                    Err(error) => return Some(Err(NetError::io(error))),
                }
                match stream.peer_addr() {
                    Ok(_) => self.tcp_phase = TcpPhase::Writing,
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::NotConnected | std::io::ErrorKind::WouldBlock
                        ) =>
                    {
                        return None;
                    }
                    Err(error) => return Some(Err(NetError::io(error))),
                }
            }
            TcpPhase::Writing | TcpPhase::ReadingLen | TcpPhase::ReadingBody => {}
        }
        match self.tcp_phase {
            TcpPhase::Connecting => None,
            TcpPhase::Writing => {
                match ready(|| {
                    use std::io::Write as _;
                    (&*stream).write(&self.tcp_framed[self.tcp_write_off..])
                }) {
                    Ok(Some(0)) => Some(Err(NetError("EPIPE", "DNS TCP socket is not writable"))),
                    Ok(Some(n)) => {
                        self.tcp_write_off += n;
                        if self.tcp_write_off >= self.tcp_framed.len() {
                            self.tcp_phase = TcpPhase::ReadingLen;
                        }
                        None
                    }
                    Ok(None) => None,
                    Err(error) => Some(Err(error)),
                }
            }
            TcpPhase::ReadingLen => {
                match ready(|| {
                    use std::io::Read as _;
                    (&*stream).read(&mut self.tcp_len_buf[self.tcp_len_off..])
                }) {
                    Ok(Some(0)) => Some(Err(NetError("ECONNRESET", "DNS TCP connection closed"))),
                    Ok(Some(n)) => {
                        self.tcp_len_off += n;
                        if self.tcp_len_off >= 2 {
                            let len = usize::from(u16::from_be_bytes(self.tcp_len_buf));
                            if len < 12 {
                                return Some(Err(NetError(
                                    "EBADRESP",
                                    "Invalid DNS TCP response length",
                                )));
                            }
                            // u16 length inherently caps the wire response
                            // at 65 535 bytes (~131 KiB as hex JSON).
                            self.tcp_buf = vec![0u8; len];
                            self.tcp_off = 0;
                            self.tcp_phase = TcpPhase::ReadingBody;
                        }
                        None
                    }
                    Ok(None) => None,
                    Err(error) => Some(Err(error)),
                }
            }
            TcpPhase::ReadingBody => {
                match ready(|| {
                    use std::io::Read as _;
                    (&*stream).read(&mut self.tcp_buf[self.tcp_off..])
                }) {
                    Ok(Some(0)) => Some(Err(NetError("ECONNRESET", "DNS TCP connection closed"))),
                    Ok(Some(n)) => {
                        self.tcp_off += n;
                        if self.tcp_off >= self.tcp_buf.len() {
                            let buf = std::mem::take(&mut self.tcp_buf);
                            match parse_dns_response_checked(
                                &buf,
                                self.id,
                                &self.request.name,
                                self.request.rrtype.as_u16(),
                            ) {
                                Ok(response) => return Some(Ok(response)),
                                Err(_) => {
                                    return Some(Err(NetError(
                                        "EBADRESP",
                                        "Invalid DNS TCP response",
                                    )));
                                }
                            }
                        }
                        None
                    }
                    Ok(None) => None,
                    Err(error) => Some(Err(error)),
                }
            }
        }
    }

    pub(super) fn poll(&mut self) -> Option<NetResult<Json>> {
        let now = Instant::now();
        if now >= self.deadline {
            return Some(Err(DNS_TIMEOUT_ERR));
        }
        // NDNS-07: advance the in-driver nonblocking TCP fallback.
        if self.tcp.is_some() {
            match self.poll_tcp(now) {
                Some(Ok(response)) => {
                    self.tcp = None;
                    return Some(rows(response, self.request.rrtype));
                }
                Some(Err(error)) => {
                    self.tcp = None;
                    self.socket = None;
                    self.server = None;
                    self.last = error;
                    if self.request.servers.is_empty()
                        && !(self.rounds_left > 1 && !self.request.all_servers.is_empty())
                    {
                        return Some(Err(error));
                    }
                    return None;
                }
                None => return None,
            }
        }
        if self.socket.is_some() && now >= self.attempt {
            self.socket = None;
            self.server = None;
            self.last = DNS_TIMEOUT_ERR;
        }
        if self.socket.is_none() {
            // NDNS-05: refill the server list for the next retry round.
            if self.request.servers.is_empty()
                && self.rounds_left > 1
                && !self.request.all_servers.is_empty()
            {
                self.rounds_left -= 1;
                self.request.servers = self.request.all_servers.iter().copied().collect();
            }
            if let Err(error) = self.open(now) {
                self.last = error;
                if self.request.servers.is_empty() {
                    if self.rounds_left > 1 && !self.request.all_servers.is_empty() {
                        // The next round starts on the following poll.
                        return None;
                    }
                    return Some(Err(error));
                }
                return None;
            }
        }
        let sock = self.socket.as_ref()?;
        let mut want_tcp = false;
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
            // Accept TC here (0x78 mask keeps QR/opcode rejection);
            // truncated answers are retried over TCP below (NDNS-07)
            // instead of being discarded into a timeout (NDNS-08).
            if !(12..=MAX_PACKET).contains(&n) || packet[2] & 0x78 != 0 {
                return Ok(None);
            }
            let response = parse_dns_response_checked(
                &packet[..n],
                self.id,
                &self.request.name,
                self.request.rrtype.as_u16(),
            )
            .ok();
            match response {
                None => Ok(None),
                Some(resp) if resp.truncated => {
                    // Handled after the closure: start the nonblocking
                    // TCP fallback in the driver (no detached thread).
                    want_tcp = true;
                    Ok(None)
                }
                Some(resp) => Ok(Some(resp)),
            }
        })();
        match receive {
            Ok(Some(response)) => Some(rows(response, self.request.rrtype)),
            Ok(None) => {
                if want_tcp {
                    let addr = self.server?;
                    if let Err(error) = self.start_tcp(addr) {
                        self.socket = None;
                        self.server = None;
                        self.last = error;
                        if self.request.servers.is_empty()
                            && !(self.rounds_left > 1 && !self.request.all_servers.is_empty())
                        {
                            return Some(Err(error));
                        }
                    }
                }
                None
            }
            Err(error) => {
                self.socket = None;
                self.server = None;
                self.last = error;
                if self.request.servers.is_empty()
                    && !(self.rounds_left > 1 && !self.request.all_servers.is_empty())
                {
                    Some(Err(error))
                } else {
                    None
                }
            }
        }
    }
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
    // NDNS-02/NDNS-08: shared filtering (IN class, qtype) matches the
    // V8 backend and Node; unknown-owner records are returned, not
    // rejected, and non-IN records are dropped rather than discarding
    // the whole packet.
    match dns_answers_to_json(response, rrtype) {
        Ok(values) => Ok(Json::Array(values)),
        Err(code) => Err(NetError(code, "DNS query returned no records")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vaeljs_node_core::net::{DnsRecord, DnsRecordData};

    fn response(answers: Vec<DnsRecord>) -> DnsResponse {
        DnsResponse {
            id: 1,
            rcode: 0,
            authoritative: false,
            truncated: false,
            recursion_available: true,
            answers,
            authorities: vec![],
            additionals: vec![],
        }
    }

    fn record(name: &str, kind: DnsRecordType, class: u16, data: DnsRecordData) -> DnsRecord {
        DnsRecord {
            name: name.into(),
            rtype: kind.as_u16(),
            class,
            ttl: 1,
            data,
        }
    }

    // NDNS-02/NDNS-08: Lite shapes answers exactly like V8/Node.
    #[test]
    fn rows_filter_by_class_and_type_with_cname_semantics() {
        let cname = record(
            "www.example",
            DnsRecordType::Cname,
            1,
            DnsRecordData::Cname("target.example".into()),
        );
        let address = record(
            "target.example",
            DnsRecordType::A,
            1,
            DnsRecordData::A([192, 0, 2, 7].into()),
        );
        // CNAME + A for an A query returns only the A record.
        let out = rows(
            response(vec![cname.clone(), address.clone()]),
            DnsRecordType::A,
        )
        .unwrap();
        assert_eq!(out, json!([{ "address": "192.0.2.7", "ttl": 1 }]));
        // CNAME-only for an A query is an empty success, like Node.
        let out = rows(response(vec![cname.clone()]), DnsRecordType::A).unwrap();
        assert_eq!(out, json!([]));
        // A CHAOS-class A record is dropped: ENODATA for A, [] for ANY.
        let chaos = record(
            "www.example",
            DnsRecordType::A,
            3,
            DnsRecordData::A([192, 0, 2, 9].into()),
        );
        assert_eq!(
            rows(response(vec![chaos.clone()],), DnsRecordType::A)
                .unwrap_err()
                .0,
            "ENODATA"
        );
        let out = rows(response(vec![chaos]), DnsRecordType::Any).unwrap();
        assert_eq!(out, json!([]));
        // Unknown-owner IN records are returned, not rejected.
        let other = record(
            "other.example",
            DnsRecordType::A,
            1,
            DnsRecordData::A([192, 0, 2, 5].into()),
        );
        let out = rows(response(vec![other]), DnsRecordType::A).unwrap();
        assert_eq!(out, json!([{ "address": "192.0.2.5", "ttl": 1 }]));
    }
}
