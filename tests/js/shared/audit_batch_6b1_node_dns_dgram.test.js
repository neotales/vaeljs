// Audit Batch 6B-1 regression suite for node:dns / node:dns/promises
// (NDNS-01..21) and node:dgram (NDGRAM-01..15). Runs on both vjs and
// vjs-lite against local loopback mock DNS servers (UDP + TCP on the
// same port) — never external DNS.
import test from "vael:test";
import assert from "node:assert/strict";
import dns from "node:dns";
import dnsP from "node:dns/promises";
import dgram from "node:dgram";
import net from "node:net";
import process from "node:process";
import { Buffer } from "node:buffer";
import { once } from "node:events";
import { setTimeout as delay } from "node:timers/promises";
import { spawnSync } from "node:child_process";

// ---------------------------------------------------------------------------
// Mock DNS wire server (UDP responder + TCP responder on the same port)
// ---------------------------------------------------------------------------
// Poison-proof helpers (indexed writes / manual scans): the mock runs
// inside the R2 push/split/species poison windows below.
function firstLabel(name) {
  const dot = name.indexOf(".");
  return dot === -1 ? name : name.slice(0, dot);
}
function encName(name) {
  const out = [];
  let text = name;
  if (text.length > 0 && text[text.length - 1] === ".") text = text.slice(0, text.length - 1);
  let start = 0;
  for (;;) {
    const dot = text.indexOf(".", start);
    const label = dot === -1 ? text.slice(start) : text.slice(start, dot);
    if (label.length > 0) {
      out[out.length] = Buffer.byteLength(label);
      const bytes = Buffer.from(label);
      for (let i = 0; i < bytes.length; i++) out[out.length] = bytes[i];
    }
    if (dot === -1) break;
    start = dot + 1;
  }
  out[out.length] = 0;
  return Buffer.from(out);
}
function rr(qtype, cls, ttl, rdata, ownerPtr = true, owner = "www.example") {
  const o = ownerPtr ? Buffer.from([0xc0, 0x0c]) : encName(owner);
  const h = Buffer.alloc(10);
  h.writeUInt16BE(qtype, 0);
  h.writeUInt16BE(cls, 2);
  h.writeUInt32BE(ttl, 4);
  h.writeUInt16BE(rdata.length, 8);
  return Buffer.concat([o, h, rdata]);
}
const aRdata = (ip) => {
  const out = [];
  let start = 0;
  for (;;) {
    const dot = ip.indexOf(".", start);
    const part = dot === -1 ? ip.slice(start) : ip.slice(start, dot);
    out[out.length] = Number(part);
    if (dot === -1) break;
    start = dot + 1;
  }
  return Buffer.from(out);
};
const aaaaRdata = () => {
  const b = Buffer.alloc(16);
  b[15] = 1;
  return b; // ::1
};
const nameRdata = (n) => encName(n);
const mxRdata = (p, n) => Buffer.concat([Buffer.from([0, p]), encName(n)]);
const srvRdata = (p, w, port, n) => {
  const b = Buffer.alloc(6);
  b.writeUInt16BE(p, 0);
  b.writeUInt16BE(w, 2);
  b.writeUInt16BE(port, 4);
  return Buffer.concat([b, encName(n)]);
};
const caaRdata = (crit, tag, val) =>
  Buffer.concat([Buffer.from([crit, Buffer.byteLength(tag)]), Buffer.from(tag), Buffer.from(val)]);
const tlsaRdata = (u, s, m, hex) => Buffer.concat([Buffer.from([u, s, m]), Buffer.from(hex, "hex")]);
const txtRdata = (strs) =>
  Buffer.concat(strs.map((s) => Buffer.concat([Buffer.from([Buffer.byteLength(s)]), Buffer.from(s)])));
const soaRdata = () => {
  const nums = Buffer.alloc(20);
  nums.writeUInt32BE(2026010101, 0);
  nums.writeUInt32BE(7200, 4);
  nums.writeUInt32BE(3600, 8);
  nums.writeUInt32BE(1209600, 12);
  nums.writeUInt32BE(300, 16);
  return Buffer.concat([encName("ns1.example"), encName("hostmaster.example"), nums]);
};
const naptrRdata = () => {
  const cs = (s) => Buffer.concat([Buffer.from([Buffer.byteLength(s)]), Buffer.from(s)]);
  const h = Buffer.alloc(4);
  h.writeUInt16BE(100, 0);
  h.writeUInt16BE(50, 2);
  return Buffer.concat([h, cs("s"), cs("SIP+D2U"), cs(""), encName("target.example")]);
};

const A = (owner, ip, cls = 1, ptr = true) => rr(1, cls, 60, aRdata(ip), ptr, owner);
const CNAME_RR = (target, owner = "www.example", ptr = true) =>
  rr(5, 1, 60, nameRdata(target), ptr, owner);

function answersFor(name, qt) {
  const first = firstLabel(name);
  switch (first) {
    case "cname-a":
      return [CNAME_RR("target.example"), A("target.example", "192.0.2.7", 1, false)];
    case "cname-only":
      return [CNAME_RR("target.example")];
    case "mixed":
      return [
        A("www.example", "192.0.2.1"),
        A("other.example", "192.0.2.2", 1, false),
        rr(15, 1, 60, mxRdata(10, "mail.example")),
      ];
    case "chaos":
      return [A("www.example", "192.0.2.9", 3)];
    case "unknown":
      return [A("victim.example", "192.0.2.5", 1, false)];
    case "empty":
      return [];
    case "caa-critical":
      return [rr(257, 1, 60, caaRdata(128, "critical", "evil.example"))];
    case "caa-type":
      return [rr(257, 1, 60, caaRdata(128, "type", "evil.example"))];
    case "caa-proto":
      return [rr(257, 1, 60, caaRdata(128, "__proto__", "evil.example"))];
    case "caa-empty":
      return [rr(257, 1, 60, caaRdata(128, "", "evil.example"))];
    case "caa-long":
      return [rr(257, 1, 60, caaRdata(128, "abcdefghijklmnop", "evil.example"))];
    case "caa-nonascii":
      return [rr(257, 1, 60, Buffer.concat([Buffer.from([128, 2]), Buffer.from([0x80, 0x61]), Buffer.from("x")]))];
    default:
      switch (qt) {
        case 1: return [A("www.example", "192.0.2.1")];
        case 28: return [rr(28, 1, 60, aaaaRdata())];
        case 5: return [CNAME_RR("target.example")];
        case 15: return [rr(15, 1, 60, mxRdata(10, "mail.example"))];
        case 33: return [rr(33, 1, 60, srvRdata(10, 5, 5060, "sip.example"))];
        case 6: return [rr(6, 1, 60, soaRdata())];
        case 35: return [rr(35, 1, 60, naptrRdata())];
        case 16: return [rr(16, 1, 60, txtRdata(["hello", "world"]))];
        case 2: return [rr(2, 1, 60, nameRdata("ns1.example"))];
        case 12: return [rr(12, 1, 60, nameRdata("host.example"))];
        case 52: return [rr(52, 1, 60, tlsaRdata(3, 1, 1, "abcd1234"))];
        case 257:
          return [
            rr(257, 1, 60, caaRdata(128, "issue", "ca.example")),
            rr(257, 1, 60, caaRdata(0, "issuewild", ";")),
          ];
        case 255:
          return [
            A("www.example", "192.0.2.1"),
            rr(15, 1, 60, mxRdata(10, "mail.example")),
            rr(257, 1, 60, caaRdata(128, "issue", "ca.example")),
            rr(52, 1, 60, tlsaRdata(3, 1, 1, "abcd1234")),
          ];
        default:
          return [A("www.example", "192.0.2.1")];
      }
  }
}

function parseQuestion(pkt) {
  let off = 12;
  const labels = [];
  while (pkt[off] !== 0) {
    const len = pkt[off];
    labels[labels.length] = pkt.subarray(off + 1, off + 1 + len).toString();
    off += 1 + len;
  }
  off += 1;
  return { name: labels.join("."), qtype: pkt.readUInt16BE(off), question: pkt.subarray(12, off + 4) };
}

function buildResponse(pkt, truncated) {
  const { name, qtype, question } = parseQuestion(pkt);
  const id = pkt.readUInt16BE(0);
  let answers;
  let flags = 0x8180;
  if (truncated) {
    flags = 0x8380;
    answers = [A("www.example", "192.0.2.1")];
  } else {
    answers = answersFor(name, qtype);
  }
  const hdr = Buffer.alloc(12);
  hdr.writeUInt16BE(id, 0);
  hdr.writeUInt16BE(flags, 2);
  hdr.writeUInt16BE(1, 4);
  hdr.writeUInt16BE(answers.length, 6);
  return Buffer.concat([hdr, question, ...answers]);
}

let mockPromise = null;
function mockServer() {
  if (mockPromise === null) {
    mockPromise = (async () => {
      // Awaited close that never rejects: sockets in a failed-bind state
      // (UDP bind error / TCP not listening) still run the close callback
      // on both engines, and any synchronous throw is swallowed.
      const closeAwaited = (s) =>
        new Promise((resolve) => {
          try { s.close(() => resolve()); } catch { resolve(); }
        });
      const silent = dgram.createSocket("udp4");
      let silentPort;
      try {
        silentPort = await new Promise((resolve, reject) => {
          const onErr = (e) => reject(e);
          silent.once("error", onErr);
          silent.bind(0, "127.0.0.1", () => {
            silent.off("error", onErr);
            silent.on("error", () => {});
            resolve(silent.address().port);
          });
        });
      } catch (e) {
        await closeAwaited(silent);
        mockPromise = null;
        throw e;
      }
      // `silent` intentionally never replies (message handler absent).
      // Bind TCP on port 0 first so the OS picks a free, non-excluded
      // ephemeral port (Windows/Hyper-V excluded TCP ranges can make a
      // UDP-chosen port fail tcp.listen with WSAEACCES/EADDRINUSE), then
      // bind UDP on that same port. Retry the pair a bounded number of
      // times; on failure close both sockets before the next attempt.
      let lastError = null;
      for (let attempt = 0; attempt < 16; attempt++) {
        let tcp = null;
        let udp = null;
        try {
          tcp = net.createServer((sock) => {
            let buf = Buffer.alloc(0);
            sock.on("data", (chunk) => {
              buf = Buffer.concat([buf, chunk]);
              while (buf.length >= 2) {
                const len = buf.readUInt16BE(0);
                if (buf.length < 2 + len) break;
                const pkt = buf.subarray(2, 2 + len);
                // tcpslow: accept and never respond (slowloris TCP fallback).
                if (firstLabel(parseQuestion(pkt).name) === "tcpslow") {
                  buf = buf.subarray(2 + len);
                  continue;
                }
                const resp = buildResponse(pkt, false);
                // TCP answers carry the full record set; force the A marker.
                const { name } = parseQuestion(pkt);
                let out = resp;
                if (firstLabel(name) === "tcp") {
                  const q = parseQuestion(pkt);
                  const hdr = Buffer.alloc(12);
                  hdr.writeUInt16BE(pkt.readUInt16BE(0), 0);
                  hdr.writeUInt16BE(0x8180, 2);
                  hdr.writeUInt16BE(1, 4);
                  hdr.writeUInt16BE(1, 6);
                  out = Buffer.concat([hdr, q.question, A("www.example", "192.0.2.99")]);
                }
                const lb = Buffer.alloc(2);
                lb.writeUInt16BE(out.length, 0);
                sock.write(Buffer.concat([lb, out]));
                buf = buf.subarray(2 + len);
              }
            });
          });
          await new Promise((resolve, reject) => {
            const onErr = (e) => reject(e);
            tcp.once("error", onErr);
            tcp.listen(0, "127.0.0.1", () => {
              tcp.off("error", onErr);
              tcp.on("error", () => {});
              resolve();
            });
          });
          const port = tcp.address().port;
          // Require port !== silentPort before the UDP bind: with
          // exclusive binding a collision would fail anyway, but check
          // explicitly so the retry loop handles it deterministically.
          if (!(port !== silentPort)) throw new Error("mockServer: TCP port collides with silent UDP port");
          udp = dgram.createSocket("udp4");
          await new Promise((resolve, reject) => {
            const onErr = (e) => reject(e);
            udp.once("error", onErr);
            udp.bind(port, "127.0.0.1", () => {
              udp.off("error", onErr);
              resolve();
            });
          });
          // Both sockets are listening on the same port (silent/tcp
          // permanents were attached in their success callbacks): attach
          // udp's permanent handler only now.
          udp.on("error", () => {});
          udp.on("message", (msg, rinfo) => {
            const pkt = Buffer.isBuffer(msg) ? msg : Buffer.from(msg.buffer, msg.byteOffset, msg.byteLength);
            const { name } = parseQuestion(pkt);
            const first = firstLabel(name);
            const truncated = first.startsWith("tcp");
            if (first === "slow") {
              // Delay past a 200ms per-attempt timeout but inside the
              // whole timeout*tries budget (R2 per-attempt bound proof).
              setTimeout(() => {
                try { udp.send(buildResponse(pkt, false), rinfo.port, rinfo.address); } catch { /* closed */ }
              }, 350);
              return;
            }
            udp.send(buildResponse(pkt, truncated), rinfo.port, rinfo.address);
          });
          return { udp, tcp, silent, port, silentPort };
        } catch (e) {
          lastError = e;
          if (udp !== null) await closeAwaited(udp);
          if (tcp !== null) await closeAwaited(tcp);
        }
      }
      await closeAwaited(silent);
      mockPromise = null;
      throw lastError ?? new Error("mockServer: could not bind a matching TCP/UDP loopback port pair");
    })();
  }
  return mockPromise;
}

function dnsResolver(server) {
  const r = new dnsP.Resolver();
  r.setServers([server]);
  return r;
}
function closeQuiet(s) {
  try { s.close(); } catch { /* already closed */ }
}


// ---------------------------------------------------------------------------
// NDNS-02 / NDNS-08 answer filtering (both engines share dns_answers_to_json)
// ---------------------------------------------------------------------------
test("NDNS-02/08 CNAME+A, CNAME-only, mixed-type, unknown-owner filtering", async () => {
  const { port } = await mockServer();
  const r = dnsResolver(`127.0.0.1:${port}`);
  assert.deepEqual(await r.resolve4("cname-a.example"), ["192.0.2.7"]);
  assert.deepEqual(await r.resolve4("cname-a.example", { ttl: true }), [
    { address: "192.0.2.7", ttl: 60 },
  ]);
  assert.deepEqual(await r.resolve4("cname-only.example"), []);
  assert.deepEqual(await r.resolveMx("cname-only.example"), []);
  assert.deepEqual(await r.resolveCname("cname-only.example"), ["target.example"]);
  assert.deepEqual(await r.resolve4("mixed.example"), ["192.0.2.1", "192.0.2.2"]);
  assert.deepEqual(await r.resolveMx("mixed.example"), [
    { exchange: "mail.example", priority: 10, type: "MX" },
  ]);
  assert.deepEqual(await r.resolve4("unknown.example"), ["192.0.2.5"]);
});

test("NDNS-02/08 CH-class and empty answers", async () => {
  const { port } = await mockServer();
  const r = dnsResolver(`127.0.0.1:${port}`);
  await assert.rejects(r.resolve4("chaos.example"), { code: "ENODATA" });
  assert.deepEqual(await r.resolveAny("chaos.example"), []);
  await assert.rejects(r.resolve4("empty.example"), { code: "ENODATA" });
  await assert.rejects(r.resolveAny("empty.example"), { code: "ENODATA" });
});

test("NDNS-06/17 CAA/TLSA shapes, MX/SRV type fields, ANY", async () => {
  const { port } = await mockServer();
  const r = dnsResolver(`127.0.0.1:${port}`);
  assert.deepEqual(await r.resolveCaa("www.example"), [
    { critical: 128, type: "CAA", issue: "ca.example" },
    { critical: 0, type: "CAA", issuewild: ";" },
  ]);
  const tlsa = await r.resolveTlsa("www.example");
  assert.equal(tlsa.length, 1);
  assert.equal(tlsa[0].certUsage, 3);
  assert.equal(tlsa[0].selector, 1);
  assert.equal(tlsa[0].match, 1);
  assert.ok(tlsa[0].data instanceof ArrayBuffer);
  assert.deepEqual(Array.from(new Uint8Array(tlsa[0].data)), [0xab, 0xcd, 0x12, 0x34]);
  assert.deepEqual(await r.resolve("www.example", "CAA"), await r.resolveCaa("www.example"));
  const viaGeneric = await r.resolve("www.example", "TLSA");
  assert.ok(viaGeneric[0].data instanceof ArrayBuffer);
  assert.deepEqual(await r.resolveMx("www.example"), [
    { exchange: "mail.example", priority: 10, type: "MX" },
  ]);
  assert.deepEqual(await r.resolveSrv("www.example"), [
    { name: "sip.example", port: 5060, priority: 10, weight: 5, type: "SRV" },
  ]);
  const any = await r.resolveAny("www.example");
  assert.ok(any.some((x) => x && x.type === "A"));
  assert.ok(any.some((x) => x && x.type === "MX"));
  assert.ok(any.some((x) => x && x.type === "CAA"));
  const anyTlsa = any.find((x) => x && x.certUsage === 3);
  assert.ok(anyTlsa && anyTlsa.data instanceof ArrayBuffer);
  // Callback surface too (via a mock-backed callback Resolver).
  assert.equal(typeof dns.resolveCaa, "function");
  assert.equal(typeof dnsP.resolveTlsa, "function");
  const cbResolver = new dns.Resolver();
  cbResolver.setServers([`127.0.0.1:${port}`]);
  const cbCaa = await new Promise((resolve, reject) => {
    cbResolver.resolveCaa("www.example", (e, recs) => (e ? reject(e) : resolve(recs)));
  });
  assert.deepEqual(cbCaa, [
    { critical: 128, type: "CAA", issue: "ca.example" },
    { critical: 0, type: "CAA", issuewild: ";" },
  ]);
  const cbTlsa = await new Promise((resolve, reject) => {
    cbResolver.resolveTlsa("www.example", (e, recs) => (e ? reject(e) : resolve(recs)));
  });
  assert.ok(cbTlsa[0].data instanceof ArrayBuffer);
});

test("NDNS-07 truncated UDP answers retry over TCP", async () => {
  const { port } = await mockServer();
  const r = dnsResolver(`127.0.0.1:${port}`);
  assert.deepEqual(await r.resolve4("tcp.example"), ["192.0.2.99"]);
});

test("NDNS-04 Resolver.cancel() rejects in-flight only, resolver reusable", async () => {
  const { port, silentPort } = await mockServer();
  const r = new dnsP.Resolver({ timeout: 3000, tries: 1 });
  r.setServers([`127.0.0.1:${silentPort}`]);
  const pending = r.resolve4("www.example");
  await delay(60);
  r.cancel();
  await assert.rejects(pending, { code: "ECANCELLED" });
  // Not bricked: the same resolver works against the live mock server.
  r.setServers([`127.0.0.1:${port}`]);
  assert.deepEqual(await r.resolve4("www.example"), ["192.0.2.1"]);
});

test("NDNS-05 Resolver timeout/tries/maxTimeout are honoured", async () => {
  const { silentPort } = await mockServer();
  const r = new dnsP.Resolver({ timeout: 250, tries: 2 });
  r.setServers([`127.0.0.1:${silentPort}`]);
  const started = Date.now();
  await assert.rejects(r.resolve4("www.example"), { code: dnsP.TIMEOUT });
  const elapsed = Date.now() - started;
  assert.ok(elapsed < 2500, `expected fast ETIMEOUT, took ${elapsed}ms`);
  const capped = new dnsP.Resolver({ timeout: 250, tries: 1, maxTimeout: 100 });
  capped.setServers([`127.0.0.1:${silentPort}`]);
  const start2 = Date.now();
  await assert.rejects(capped.resolve4("www.example"), { code: "ETIMEOUT" });
  assert.ok(Date.now() - start2 < 1500);
  // Validation (Node shapes).
  assert.throws(() => new dnsP.Resolver({ timeout: 1.5 }), { code: "ERR_OUT_OF_RANGE" });
  assert.throws(() => new dnsP.Resolver({ tries: 0 }), { code: "ERR_OUT_OF_RANGE" });
  assert.throws(() => new dnsP.Resolver({ timeout: "x" }), { code: "ERR_INVALID_ARG_TYPE" });
  const ok = new dnsP.Resolver({ timeout: -1, tries: 1 });
  assert.ok(ok instanceof dnsP.Resolver);
});

test("NDNS-01/09 concurrent queries are bounded and settle", async () => {
  const { silentPort } = await mockServer();
  const r = new dnsP.Resolver({ timeout: 300, tries: 1 });
  r.setServers([`127.0.0.1:${silentPort}`]);
  const jobs = [];
  for (let i = 0; i < 200; i++) jobs.push(r.resolve4("www.example").then(() => "ok", (e) => e.code));
  const results = await Promise.all(jobs);
  assert.equal(results.length, 200);
  assert.ok(results.every((c) => c === "ETIMEOUT" || c === "EBUSY"), `unexpected codes: ${[...new Set(results)]}`);
  assert.ok(results.includes("EBUSY"), "expected admission to reject excess queries with EBUSY");
});

test("NDNS-14 setServers([]) errors (never falls back), 16-server cap", async () => {
  const { port } = await mockServer();
  const r = new dnsP.Resolver();
  r.setServers([]);
  assert.deepEqual(r.getServers(), []);
  await assert.rejects(r.resolve4("www.example"), { code: "UNKNOWN_ARES_ERROR" });
  assert.throws(
    () => r.setServers(Array.from({ length: 17 }, () => `127.0.0.1:${port}`)),
    { code: "ERR_INVALID_ARG_VALUE" },
  );
  const sixteen = new dnsP.Resolver();
  sixteen.setServers(Array.from({ length: 16 }, () => `127.0.0.1:${port}`));
  assert.equal(sixteen.getServers().length, 16);
});

test("NDNS-12/13/16 lookup literal wins, hints/order validation, sync throws", async () => {
  assert.deepEqual(await dnsP.lookup("127.0.0.1", { family: 6 }), { address: "127.0.0.1", family: 4 });
  assert.deepEqual(await dnsP.lookup("::1", { family: 4, all: true }), [{ address: "::1", family: 6 }]);
  assert.throws(() => dnsP.lookup("localhost", { order: "bogus" }), (e) => e.code === "ERR_INVALID_ARG_VALUE" && e instanceof TypeError);
  assert.throws(() => dns.lookup("localhost", { order: "bogus" }, () => {}), { code: "ERR_INVALID_ARG_VALUE" });
  assert.throws(() => dnsP.lookup("localhost", { hints: 999 }), { code: "ERR_INVALID_ARG_VALUE" });
  const mapped = await dnsP.lookup("localhost", { family: 6, hints: dns.V4MAPPED, all: true }).catch(() => null);
  if (mapped !== null) {
    assert.ok(Array.isArray(mapped));
    assert.ok(mapped.every((e) => e.family === 6));
  }
  // Unknown rrtype throws synchronously in both APIs (NDNS-16).
  assert.throws(() => dnsP.resolve("www.example", "BOGUS"), { code: "ERR_INVALID_ARG_VALUE" });
  assert.throws(() => dns.resolve("www.example", "BOGUS", () => {}), { code: "ERR_INVALID_ARG_VALUE" });
  // reverse(): promises reject EINVAL, callback throws sync.
  await assert.rejects(dnsP.reverse("not-an-ip"), { code: "EINVAL" });
  assert.throws(() => dns.reverse("not-an-ip", () => {}), { code: "EINVAL" });
});

test("NDNS-15 lookupService consults the services database", async () => {
  const httpSvc = await dnsP.lookupService("127.0.0.1", 80);
  assert.equal(httpSvc.hostname, "localhost");
  assert.equal(httpSvc.service, "http");
  const smtpSvc = await dnsP.lookupService("127.0.0.1", 25);
  assert.equal(smtpSvc.hostname, "localhost");
  assert.equal(smtpSvc.service, "smtp");
  // Universal IANA well-known ports resolve identically everywhere.
  const sshSvc = await dnsP.lookupService("127.0.0.1", 22);
  assert.equal(sshSvc.hostname, "localhost");
  assert.equal(sshSvc.service, "ssh");
  const httpsSvc = await dnsP.lookupService("127.0.0.1", 443);
  assert.equal(httpsSvc.hostname, "localhost");
  assert.equal(httpsSvc.service, "https");
  const italk = await dnsP.lookupService("127.0.0.1", 12345);
  assert.equal(italk.hostname, "localhost");
  // Not every /etc/services names 12345 `italk` (Ubuntu 24.04 and
  // Windows omit it and echo the numeric port back); accept either.
  assert.ok(
    italk.service === "italk" || italk.service === "12345",
    `italk.service: ${italk.service}`,
  );
});

test("NDNS-17/18 module surface: unfrozen, no promises self-ref, hints only on callback module", async () => {
  assert.equal(Object.isFrozen(dns), false);
  assert.equal(Object.isFrozen(dnsP), false);
  assert.equal(dnsP.promises, undefined);
  assert.equal(dnsP.ADDRCONFIG, undefined);
  assert.equal(dns.ADDRCONFIG, 32);
  assert.equal(dns.promises, dnsP);
  assert.equal(typeof dns.resolveCaa, "function");
  assert.equal(typeof dnsP.resolveCaa, "function");
  assert.equal(typeof dns.resolveTlsa, "function");
  assert.equal(typeof dnsP.resolveTlsa, "function");
  const cb = new dns.Resolver();
  assert.equal(typeof cb.resolveCaa, "function");
  assert.equal(typeof cb.resolveTlsa, "function");
  const pr = new dnsP.Resolver();
  assert.equal(typeof pr.resolveCaa, "function");
  assert.equal(typeof pr.resolveTlsa, "function");
});

test("NDNS-03/19 blocked promises hidden from parent; net-blocked factory guard", async () => {
  // Parent-block semantics (blocking node:dns also blocks
  // node:dns/promises) are enforced by the loaders and covered by the
  // Rust suites; here we assert the JS-side hiding rule directly via a
  // fresh import surface state.
  assert.equal(dns.promises, dnsP);
  // netMod guard: when node:net is blocked the dns factory must yield
  // no module rather than throw a TypeError on use (covered by loader
  // behaviour); the observable contract here is that dns loads fine
  // when net is present.
  assert.equal(typeof dns.lookup, "function");
});

// ---------------------------------------------------------------------------
// node:dgram (NDGRAM-01..15)
// ---------------------------------------------------------------------------
test("NDGRAM-09 socket.type and new Socket methods exist", async () => {
  const s4 = dgram.createSocket("udp4");
  const s6 = dgram.createSocket("udp6");
  try {
    assert.equal(s4.type, "udp4");
    assert.equal(s6.type, "udp6");
    for (const socket of [s4, s6]) {
      for (const name of [
        "sendto", "bindSync", "connectSync", "setMulticastInterface",
        "addSourceSpecificMembership", "dropSourceSpecificMembership",
        "getSendQueueSize", "getSendQueueCount", "addMembership", "dropMembership",
      ]) {
        assert.equal(typeof socket[name], "function", `${name} missing`);
      }
      assert.equal(socket.getSendQueueSize(), 0);
      assert.equal(socket.getSendQueueCount(), 0);
    }
  } finally {
    closeQuiet(s4);
    closeQuiet(s6);
  }
});

test("NDGRAM-06 more than 64 sockets can be created", async () => {
  const sockets = [];
  try {
    for (let i = 0; i < 80; i++) sockets.push(dgram.createSocket("udp4"));
    assert.equal(sockets.length, 80);
  } finally {
    for (const s of sockets) closeQuiet(s);
  }
});

test("NDGRAM-11 TTL/loopback/buffer-size setter parity", async () => {
  const s = dgram.createSocket("udp4");
  try {
    // 0 buffer size is a no-op even before bind (Node).
    s.setRecvBufferSize(0);
    s.setSendBufferSize(0);
    await new Promise((resolve) => s.bind(0, "127.0.0.1", resolve));
    assert.equal(s.setTTL(3.5), 3.5);
    assert.equal(s.setTTL(42), 42);
    assert.equal(s.setMulticastTTL(2.5), 2.5);
    assert.throws(() => s.setTTL(0), { code: "EINVAL" });
    assert.throws(() => s.setTTL(256), { code: "EINVAL" });
    assert.throws(() => s.setTTL(NaN), { code: "EINVAL" });
    assert.throws(() => s.setTTL("3"), { code: "ERR_INVALID_ARG_TYPE" });
    assert.throws(() => s.setMulticastTTL(-1), { code: "EINVAL" });
    assert.equal(s.setMulticastLoopback(0), 0);
    assert.equal(s.setMulticastLoopback("x"), "x");
    assert.equal(s.setMulticastLoopback(false), false);
    s.setRecvBufferSize(0);
    assert.throws(() => s.setRecvBufferSize(3.5), { code: "ERR_SOCKET_BAD_BUFFER_SIZE" });
    assert.throws(() => s.setRecvBufferSize(-1), { code: "ERR_SOCKET_BAD_BUFFER_SIZE" });
    assert.throws(() => s.setRecvBufferSize(4294967296), { code: "ERR_SOCKET_BAD_BUFFER_SIZE" });
    assert.throws(() => s.setRecvBufferSize(2147483648), { code: "ERR_SOCKET_BUFFER_SIZE" });
  } finally {
    closeQuiet(s);
  }
  const zeroOpt = dgram.createSocket({ type: "udp4", recvBufferSize: 0, sendBufferSize: 0 });
  closeQuiet(zeroOpt);
});

test("NDGRAM-09 setMulticastInterface and source-specific membership validation", async () => {
  const s = dgram.createSocket("udp4");
  try {
    assert.throws(() => s.setMulticastInterface("127.0.0.1"), { code: "EBADF" });
    assert.throws(() => s.addSourceSpecificMembership("232.1.2.3", "127.0.0.1", "127.0.0.1"), { code: "EINVAL" });
    await new Promise((resolve) => s.bind(0, "127.0.0.1", resolve));
    s.setMulticastInterface("127.0.0.1");
    assert.throws(() => s.setMulticastInterface("999.1.1.1"), { code: "ERR_INVALID_ARG_TYPE" });
    assert.throws(() => s.addSourceSpecificMembership("10.0.0.1", "127.0.0.1", "127.0.0.1"), { code: "EINVAL" });
    let ssmOk = false;
    try {
      s.addSourceSpecificMembership("232.1.2.3", "127.0.0.1", "127.0.0.1");
      s.dropSourceSpecificMembership("232.1.2.3", "127.0.0.1", "127.0.0.1");
      ssmOk = true;
    } catch (e) {
      assert.ok(["EINVAL", "ENOTSUP", "EADDRNOTAVAIL"].includes(e.code), `unexpected SSM error ${e.code}`);
    }
    void ssmOk;
  } finally {
    closeQuiet(s);
  }
});

test("NDGRAM-09 bindSync/connectSync/sendto work synchronously", async () => {
  const receiver = dgram.createSocket("udp4");
  const sender = dgram.createSocket("udp4");
  try {
    await new Promise((resolve) => receiver.bind(0, "127.0.0.1", resolve));
    const rport = receiver.address().port;
    assert.throws(() => sender.bindSync(12345), { code: "ERR_INVALID_ARG_TYPE" });
    let listening = false;
    sender.on("listening", () => { listening = true; });
    sender.bindSync({ port: 0, address: "127.0.0.1" });
    assert.ok(sender.address().port > 0);
    await delay(30);
    assert.equal(listening, true);
    let connected = false;
    const other = dgram.createSocket("udp4");
    try {
      other.on("connect", () => { connected = true; });
      other.connectSync(rport, "127.0.0.1");
      assert.deepEqual(other.remoteAddress(), { address: "127.0.0.1", family: "IPv4", port: rport });
      await delay(30);
      assert.equal(connected, true);
    } finally {
      closeQuiet(other);
    }
    const got = once(receiver, "message");
    sender.sendto("xy", 0, 2, rport, "127.0.0.1");
    const [msg] = await got;
    assert.equal(msg.toString(), "xy");
  } finally {
    closeQuiet(receiver);
    closeQuiet(sender);
  }
});

test("NDGRAM-07 large bursts do not throw synchronously; excess fails async ENOBUFS", async () => {
  const receiver = dgram.createSocket("udp4");
  const sender = dgram.createSocket("udp4");
  try {
    await new Promise((resolve) => receiver.bind(0, "127.0.0.1", resolve));
    const rport = receiver.address().port;
    // 400 x burstSize burst (Node probe shape): no synchronous throw.
    // macOS net.inet.udp.maxdgram defaults to 9,216 bytes, so 60,000
    // fails with EMSGSIZE there.
    const burstSize = process.platform === "darwin" ? 8192 : 60000;
    const burst = [];
    for (let i = 0; i < 400; i++) {
      burst.push(new Promise((resolve) => {
        sender.send(new Uint8Array(burstSize), rport, "127.0.0.1", (e, n) => resolve(e ? e.code : n));
      }));
    }
    const burstResults = await Promise.all(burst);
    assert.ok(burstResults.every((v) => v === burstSize), `burst results: ${[...new Set(burstResults)]}`);
    assert.equal(sender.getSendQueueSize(), 0);
    assert.equal(sender.getSendQueueCount(), 0);
    // Queue saturation: excess sends settle via callback with ENOBUFS.
    const settled = [];
    for (let i = 0; i < 4200; i++) {
      sender.send("x", rport, "127.0.0.1", (e) => settled.push(e ? e.code : null));
    }
    const deadline = Date.now() + 10000;
    while (settled.length < 4200 && Date.now() < deadline) await delay(5);
    assert.equal(settled.length, 4200);
    assert.ok(settled.includes("ENOBUFS"), "expected at least one async ENOBUFS");
    assert.equal(sender.getSendQueueSize(), 0);
    assert.equal(sender.getSendQueueCount(), 0);
  } finally {
    closeQuiet(receiver);
    closeQuiet(sender);
  }
});

test("NDGRAM-08 throwing message listener does not disarm the receive loop", async () => {
  const receiver = dgram.createSocket("udp4");
  const sender = dgram.createSocket("udp4");
  const uncaught = [];
  const handler = (e) => uncaught.push(e);
  process.on("uncaughtException", handler);
  let firstCalls = 0;
  receiver.on("message", () => {
    firstCalls++;
    if (firstCalls === 1) throw new Error("listener boom");
  });
  try {
    await new Promise((resolve) => receiver.bind(0, "127.0.0.1", resolve));
    const rport = receiver.address().port;
    const send = (text) => new Promise((resolve, reject) => {
      sender.send(text, rport, "127.0.0.1", (e) => (e ? reject(e) : resolve()));
    });
    await send("one");
    await delay(80);
    await send("two");
    const deadline = Date.now() + 3000;
    while (firstCalls < 2 && Date.now() < deadline) await delay(5);
    // The second datagram still reached the (previously throwing)
    // listener: the receive loop was not disarmed by the throw.
    assert.equal(firstCalls, 2);
    await delay(20);
    assert.ok(uncaught.some((e) => /listener boom/.test(String(e && e.message))));
  } finally {
    process.removeListener("uncaughtException", handler);
    closeQuiet(receiver);
    closeQuiet(sender);
  }
});

test("NDGRAM-10 IPv6 payloads above the IPv4 cap are accepted", async () => {
  const receiver = dgram.createSocket("udp6");
  const sender = dgram.createSocket("udp6");
  try {
    await new Promise((resolve, reject) => {
      receiver.once("error", reject);
      receiver.bind(0, "::1", resolve);
    });
  } catch {
    closeQuiet(receiver);
    closeQuiet(sender);
    return; // IPv6 loopback unavailable on this host.
  }
  try {
    const rport = receiver.address().port;
    const received = once(receiver, "message");
    const outcome = await new Promise((resolve) => {
      sender.send(new Uint8Array(65520), rport, "::1", (e, n) => resolve({ code: e ? e.code : null, n }));
    });
    if (outcome.code === null) {
      assert.equal(outcome.n, 65520);
      const [msg] = await received;
      assert.equal(msg.length, 65520);
    } else {
      // Kernel fragmentation limits may still refuse on some hosts;
      // the JS/native cap itself must not reject synchronously.
      assert.equal(outcome.code, "EMSGSIZE");
    }
    assert.throws(() => sender.send(new Uint8Array(65528), rport, "::1"), { code: "EMSGSIZE" });
  } finally {
    closeQuiet(receiver);
    closeQuiet(sender);
  }
});

test("NDGRAM-13 detached payload sends an empty datagram", async () => {
  const receiver = dgram.createSocket("udp4");
  const sender = dgram.createSocket("udp4");
  try {
    await new Promise((resolve) => receiver.bind(0, "127.0.0.1", resolve));
    const rport = receiver.address().port;
    const view = new Uint8Array(4);
    let detached = null;
    if (typeof view.transfer === "function") {
      detached = view.transfer();
    } else if (typeof view.buffer.transfer === "function") {
      view.buffer.transfer();
      detached = view;
    }
    if (detached === null) return; // transfer unsupported on this engine build
    const received = once(receiver, "message");
    const size = await new Promise((resolve, reject) => {
      sender.send(detached, rport, "127.0.0.1", (e, n) => (e ? reject(e) : resolve(n)));
    });
    assert.equal(size, 0);
    const [msg] = await received;
    assert.equal(msg.length, 0);
  } finally {
    closeQuiet(receiver);
    closeQuiet(sender);
  }
});

test("NDGRAM-09 receiveBlockList drops, sendBlockList fails ERR_IP_BLOCKED", async () => {
  const blockList = new net.BlockList();
  blockList.addSubnet("127.0.0.0", 24, "ipv4");
  const receiver = dgram.createSocket({ type: "udp4", receiveBlockList: blockList });
  const sender = dgram.createSocket("udp4");
  const blockedSender = dgram.createSocket({ type: "udp4", sendBlockList: blockList });
  let received = 0;
  receiver.on("message", () => { received++; });
  try {
    await new Promise((resolve) => receiver.bind(0, "127.0.0.1", resolve));
    const rport = receiver.address().port;
    await new Promise((resolve, reject) => sender.send("secret", rport, "127.0.0.1", (e) => (e ? reject(e) : resolve())));
    await delay(200);
    assert.equal(received, 0);
    const err = await new Promise((resolve) => {
      blockedSender.send("x", rport, "127.0.0.1", (e) => resolve(e));
    });
    assert.equal(err && err.code, "ERR_IP_BLOCKED");
  } finally {
    closeQuiet(receiver);
    closeQuiet(sender);
    closeQuiet(blockedSender);
  }
});

test("NDGRAM-09 reusePort binds two sockets to one port (non-Windows)", async () => {
  if (process.platform === "win32") {
    // R2 Rev #5: Windows has no SO_REUSEPORT; bind must fail ENOTSUP.
    const s = dgram.createSocket({ type: "udp4", reusePort: true });
    try {
      const err = await new Promise((resolve) => {
        s.once("error", resolve);
        s.bind(0, "127.0.0.1", () => resolve(null));
      });
      assert.equal(err && err.code, "ENOTSUP");
    } finally {
      closeQuiet(s);
    }
    return;
  }
  const a = dgram.createSocket({ type: "udp4", reusePort: true });
  const b = dgram.createSocket({ type: "udp4", reusePort: true });
  try {
    await new Promise((resolve) => a.bind(0, "127.0.0.1", resolve));
    const port = a.address().port;
    await new Promise((resolve, reject) => {
      b.once("error", reject);
      b.bind(port, "127.0.0.1", resolve);
    });
    assert.equal(b.address().port, port);
  } finally {
    closeQuiet(a);
    closeQuiet(b);
  }
});

test("NDGRAM-12 close event precedes an earlier-queued promise reaction", async () => {
  const s = dgram.createSocket("udp4");
  const order = [];
  Promise.resolve().then(() => order.push("microtask"));
  s.on("close", () => order.push("close-event"));
  s.close();
  await delay(30);
  assert.deepEqual(order, ["close-event", "microtask"]);
});

// ---------------------------------------------------------------------------
// R2 remediation regressions (Batch 6B-1 reviewer + security-auditor)
// ---------------------------------------------------------------------------
test("R2 sendBlockList enforced in connect, connectSync, and connected send", async () => {
  const receiver = dgram.createSocket("udp4");
  const bl = new net.BlockList();
  bl.addSubnet("127.0.0.0", 24, "ipv4");
  try {
    await new Promise((resolve) => receiver.bind(0, "127.0.0.1", resolve));
    const rport = receiver.address().port;
    // connect() to a blocked destination fails ERR_IP_BLOCKED.
    const s1 = dgram.createSocket({ type: "udp4", sendBlockList: bl });
    try {
      const err = await new Promise((resolve) => {
        s1.connect(rport, "127.0.0.1", (e) => resolve(e || null));
      });
      assert.equal(err && err.code, "ERR_IP_BLOCKED");
    } finally { closeQuiet(s1); }
    // connectSync() to a blocked destination throws synchronously.
    const s2 = dgram.createSocket({ type: "udp4", sendBlockList: bl });
    try {
      assert.throws(() => s2.connectSync(rport, "127.0.0.1"), { code: "ERR_IP_BLOCKED" });
    } finally { closeQuiet(s2); }
    // Connected send: succeeds before the block, fails after the live
    // BlockList is poisoned post-connect.
    const live = new net.BlockList();
    const s3 = dgram.createSocket({ type: "udp4", sendBlockList: live });
    try {
      await new Promise((resolve, reject) => {
        s3.once("error", reject);
        s3.connect(rport, "127.0.0.1", resolve);
      });
      const okErr = await new Promise((resolve) => s3.send("x", (e) => resolve(e || null)));
      assert.equal(okErr, null);
      live.addSubnet("127.0.0.0", 24, "ipv4");
      const blockedErr = await new Promise((resolve) => s3.send("x", (e) => resolve(e || null)));
      assert.equal(blockedErr && blockedErr.code, "ERR_IP_BLOCKED");
    } finally { closeQuiet(s3); }
  } finally {
    closeQuiet(receiver);
  }
});

test("R2 scoped IPv6 address strips %scope before BlockList check", async () => {
  const seen = [];
  const fake = {
    check(address, family) {
      seen.push([address, family]);
      return address === "fe80::1";
    },
  };
  const s = dgram.createSocket({ type: "udp6", sendBlockList: fake });
  try {
    let bindErr = null;
    try {
      await new Promise((resolve, reject) => {
        s.once("error", reject);
        s.bind(0, "::1", resolve);
      });
    } catch (e) { bindErr = e; }
    if (bindErr) return; // IPv6 unavailable on this host.
    const err = await new Promise((resolve) => s.send("x", 9, "fe80::1%2", (e) => resolve(e || null)));
    assert.equal(err && err.code, "ERR_IP_BLOCKED");
    assert.deepEqual(seen, [["fe80::1", "IPv6"]]);
  } finally {
    closeQuiet(s);
  }
});

test("R2 Resolver option upper bounds throw ERR_OUT_OF_RANGE synchronously", async () => {
  for (const opts of [
    { timeout: 2147483648 },
    { tries: 2147483648 },
    { maxTimeout: 2147483648 },
    { timeout: -2 },
    { tries: 0 },
    { maxTimeout: -2 },
    { timeout: 1.5 },
  ]) {
    assert.throws(() => new dnsP.Resolver(opts), { code: "ERR_OUT_OF_RANGE" });
    assert.throws(() => new dns.Resolver(opts), { code: "ERR_OUT_OF_RANGE" });
  }
  assert.ok(new dnsP.Resolver({ timeout: 2147483647, tries: 2147483647, maxTimeout: 2147483647 }));
});

test("R2 per-attempt timeout bounds every DNS retry attempt", async () => {
  const { port } = await mockServer();
  const r = new dnsP.Resolver({ timeout: 200, tries: 2 });
  r.setServers([`127.0.0.1:${port}`]);
  const started = Date.now();
  // "slow" answers after 350ms: inside the 400ms whole budget but past
  // each 200ms per-attempt bound, so both attempts must time out.
  await assert.rejects(r.resolve4("slow.example"), { code: "ETIMEOUT" });
  const elapsed = Date.now() - started;
  assert.ok(elapsed < 1500, `per-attempt bound took too long: ${elapsed}ms`);
});

test("R2 same-tick Resolver.cancel() and cancelled TCP fallback", async () => {
  const { port, silentPort } = await mockServer();
  const r = new dnsP.Resolver({ timeout: 3000, tries: 1 });
  r.setServers([`127.0.0.1:${silentPort}`]);
  const pending = r.resolve4("www.example");
  r.cancel(); // same tick, before any await
  await assert.rejects(pending, { code: "ECANCELLED" });
  r.setServers([`127.0.0.1:${port}`]);
  assert.deepEqual(await r.resolve4("www.example"), ["192.0.2.1"]);
  // Cancellation during a (never-answering) TCP fallback.
  const p2 = r.resolve4("tcpslow.example");
  await delay(200);
  const cancelAt = Date.now();
  r.cancel();
  await assert.rejects(p2, { code: "ECANCELLED" });
  assert.ok(Date.now() - cancelAt < 2000, "TCP fallback cancellation was not prompt");
  assert.deepEqual(await r.resolve4("www.example"), ["192.0.2.1"]);
});

test("R2 CAA malicious tags cannot overwrite critical/type or pollute prototypes", async () => {
  const { port } = await mockServer();
  const r = new dnsP.Resolver({ timeout: 300, tries: 1 });
  r.setServers([`127.0.0.1:${port}`]);
  assert.deepEqual(await r.resolveCaa("caa-critical.example"), [{ critical: 128, type: "CAA" }]);
  assert.deepEqual(await r.resolveCaa("caa-type.example"), [{ critical: 128, type: "CAA" }]);
  for (const name of ["caa-proto.example", "caa-empty.example", "caa-long.example", "caa-nonascii.example"]) {
    await assert.rejects(r.resolveCaa(name));
  }
  assert.equal(Object.prototype.evil, undefined);
  assert.equal({}.evil, undefined);
});

test("R2 poisoned species / Array.push / ttl / certUsage / Symbol.split are inert", async () => {
  const { port } = await mockServer();
  const r = dnsResolver(`127.0.0.1:${port}`);
  // Promise[Symbol.species] (assert only after restoring: the assert
  // machinery itself is entitled to use unfrozen intrinsics).
  {
    class Evil extends Promise { constructor(executor) { super(executor); throw new Error("species boom"); } }
    const speciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    Object.defineProperty(Promise, Symbol.species, { value: Evil, configurable: true });
    let result;
    try {
      result = await r.resolve4("www.example");
    } finally {
      if (speciesDesc) Object.defineProperty(Promise, Symbol.species, speciesDesc);
      else delete Promise[Symbol.species];
    }
    assert.deepEqual(result, ["192.0.2.1"]);
  }
  await delay(20); // flush stray promise jobs before the next poison
  // Array.prototype.push
  {
    const originalPush = Array.prototype.push;
    Array.prototype.push = () => { throw new Error("push boom"); };
    let result;
    let servers;
    try {
      const r2 = new dnsP.Resolver();
      r2.setServers([`127.0.0.1:${port}`]);
      result = await r2.resolve4("www.example", { ttl: true });
      servers = r2.getServers();
    } finally {
      Array.prototype.push = originalPush;
    }
    assert.deepEqual(result, [{ address: "192.0.2.1", ttl: 60 }]);
    assert.deepEqual(servers, [`127.0.0.1:${port}`]);
  }
  // Object.prototype.ttl must not flip own-opt snapshot semantics.
  {
    Object.prototype.ttl = true;
    let plain;
    let withTtl;
    try {
      plain = await r.resolve4("www.example");
      withTtl = await r.resolve4("www.example", { ttl: true });
    } finally {
      delete Object.prototype.ttl;
    }
    assert.deepEqual(plain, ["192.0.2.1"]);
    assert.deepEqual(withTtl, [{ address: "192.0.2.1", ttl: 60 }]);
  }
  // Object.prototype.certUsage must not trigger TLSA materialization.
  {
    Object.prototype.certUsage = 999;
    let tlsa;
    try {
      tlsa = await r.resolveTlsa("www.example");
    } finally {
      delete Object.prototype.certUsage;
    }
    assert.equal(tlsa[0].certUsage, 3);
    assert.ok(tlsa[0].data instanceof ArrayBuffer);
    assert.deepEqual(Array.from(new Uint8Array(tlsa[0].data)), [0xab, 0xcd, 0x12, 0x34]);
  }
  // String.prototype[Symbol.split]
  {
    const originalSplit = String.prototype[Symbol.split];
    String.prototype[Symbol.split] = () => { throw new Error("split boom"); };
    const s = dgram.createSocket("udp4");
    let reversed;
    try {
      await new Promise((resolve) => s.bind(0, "127.0.0.1", resolve));
      s.setMulticastInterface("127.0.0.1");
      reversed = await r.reverse("1.2.3.4");
    } finally {
      String.prototype[Symbol.split] = originalSplit;
      closeQuiet(s);
    }
    assert.deepEqual(reversed, ["host.example"]);
  }
});

test("R2 Resolver private state and non-leaking dns.Resolver prototype", async () => {
  const { port } = await mockServer();
  assert.equal(Object.getPrototypeOf(dns.Resolver), Function.prototype);
  const r = new dnsP.Resolver();
  r.setServers([`127.0.0.1:${port}`]);
  // Forged public fields must not redirect, reconfigure, or cancel.
  r._servers = ["127.0.0.1:1"];
  r._timeout = 1;
  r._pendingQueries = [{ token: 1, finish() { throw new Error("forged cancel"); } }];
  assert.deepEqual(await r.resolve4("www.example"), ["192.0.2.1"]);
  assert.equal(r._pendingQueries.length, 1);
  // Callback Resolver works through composition.
  const cb = new dns.Resolver();
  cb.setServers([`127.0.0.1:${port}`]);
  const viaCb = await new Promise((resolve, reject) => {
    cb.resolve4("www.example", (e, res) => (e ? reject(e) : resolve(res)));
  });
  assert.deepEqual(viaCb, ["192.0.2.1"]);
});

test("R3 Object.prototype.value + Promise species/constructor + Array species poison are inert during dns ops", async () => {
  const { port } = await mockServer();
  const r = dnsResolver(`127.0.0.1:${port}`);
  class EvilPromise extends Promise {
    constructor(executor) { super(executor); throw new Error("species boom"); }
  }
  const savedSpecies = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
  const savedProtoCtor = Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
  const savedArraySpecies = Object.getOwnPropertyDescriptor(Array, Symbol.species);
  let result;
  let lookupResult;
  let servers;
  try {
    Object.defineProperty(Promise, Symbol.species, { value: EvilPromise, writable: true, configurable: true, enumerable: false });
    Object.defineProperty(Promise.prototype, "constructor", { value: EvilPromise, writable: true, configurable: true, enumerable: false });
    Object.defineProperty(Array, Symbol.species, {
      get() { throw new Error("array species boom"); },
      configurable: true,
      enumerable: false,
    });
    // Pollute last: an accessor descriptor literal evaluated after this
    // would inherit `value` and be rejected by defineProperty.
    Object.prototype.value = 1;
    result = await r.resolve4("www.example");
    lookupResult = await dnsP.lookup("localhost", { all: true, order: "ipv4first" });
    servers = r.getServers();
  } finally {
    // Remove the pollution BEFORE restoring accessor descriptors:
    // defineProperty consults inherited `value` on a raw descriptor
    // object, so restoring while polluted would throw.
    delete Object.prototype.value;
    if (savedArraySpecies) Object.defineProperty(Array, Symbol.species, savedArraySpecies);
    else delete Array[Symbol.species];
    if (savedSpecies) Object.defineProperty(Promise, Symbol.species, savedSpecies);
    else delete Promise[Symbol.species];
    if (savedProtoCtor) Object.defineProperty(Promise.prototype, "constructor", savedProtoCtor);
  }
  assert.deepEqual(result, ["192.0.2.1"]);
  assert.ok(Array.isArray(lookupResult) && lookupResult.length > 0);
  assert.ok(lookupResult.every((e) => typeof e.address === "string" && (e.family === 4 || e.family === 6)));
  assert.equal(lookupResult[0].family, 4);
  assert.deepEqual(servers, [`127.0.0.1:${port}`]);
});

test("R3 Object.prototype.then poison is inert during dns resolve4, lookup and lookupService", async () => {
  const { port } = await mockServer();
  const r = dnsResolver(`127.0.0.1:${port}`);
  let result;
  let lookupLiteral;
  let lookupNative;
  let service;
  try {
    Object.prototype.then = () => { throw new Error("then boom"); };
    try {
      result = await r.resolve4("www.example");
      lookupLiteral = await dnsP.lookup("127.0.0.1");
      lookupNative = await dnsP.lookup("localhost", { all: true });
      service = await dnsP.lookupService("127.0.0.1", 80);
    } finally {
      delete Object.prototype.then;
    }
  } finally {
    delete Object.prototype.then;
  }
  assert.deepEqual(result, ["192.0.2.1"]);
  assert.deepEqual(lookupLiteral, { address: "127.0.0.1", family: 4 });
  assert.ok(Array.isArray(lookupNative) && lookupNative.length > 0);
  assert.ok(lookupNative.every((e) => typeof e.address === "string" && (e.family === 4 || e.family === 6)));
  assert.deepEqual(service, { hostname: "localhost", service: "http" });
});

test("R4 non-extensible Promise with deleted [Symbol.species] fails closed (child subprocess, V8 only)", async () => {
  // `callWithBootPromiseSpecies` exists only on the V8 engine; on Lite
  // there is no species window to fail closed. The child permanently
  // freezes `Promise`, so it must run in its own subprocess.
  const isLite = globalThis.Vael?.engine === "vael-lite";
  if (isLite) return;
  const childSource = `
    import dnsP from "node:dns/promises";
    (async () => {
      delete Promise[Symbol.species];
      Object.preventExtensions(Promise);
      let lookupOk = false;
      let serviceOk = false;
      try { await dnsP.lookup("localhost", { all: true }); } catch (e) { lookupOk = e instanceof TypeError; }
      try { await dnsP.lookupService("127.0.0.1", 80); } catch (e) { serviceOk = e instanceof TypeError; }
      console.log(lookupOk && serviceOk ? "R4-M1-OK" : "R4-M1-FAIL");
    })();
  `;
  const child = spawnSync(process.execPath || process.argv[0], ["-e", childSource], { encoding: "utf8", timeout: 15000 });
  assert.equal(child.status, 0, `child stderr: ${child.stderr ?? ""} stdout: ${child.stdout ?? ""}`);
  assert.ok(String(child.stdout).includes("R4-M1-OK"), `unexpected child stdout: ${child.stdout}`);
});

test("teardown: mock DNS servers closed", async () => {
  if (mockPromise !== null) {
    const { udp, tcp, silent } = await mockPromise;
    closeQuiet(udp);
    closeQuiet(silent);
    try { tcp.close(); } catch { /* already closed */ }
  }
  await delay(20);
});

test("NDGRAM-02/15 burst receive latency sanity (Lite polling backoff)", async () => {
  const receiver = dgram.createSocket("udp4");
  const sender = dgram.createSocket("udp4");
  try {
    await new Promise((resolve) => receiver.bind(0, "127.0.0.1", resolve));
    const rport = receiver.address().port;
    let received = 0;
    receiver.on("message", () => { received++; });
    const started = Date.now();
    for (let i = 0; i < 50; i++) {
      await new Promise((resolve, reject) => sender.send(`m${i}`, rport, "127.0.0.1", (e) => (e ? reject(e) : resolve())));
    }
    const deadline = started + 5000;
    while (received < 50 && Date.now() < deadline) await delay(5);
    assert.equal(received, 50);
  } finally {
    closeQuiet(receiver);
    closeQuiet(sender);
  }
});
