// Audit Batch 6A-2: node:http / node:https (NHTTP-01..36) regression suite.
//
// Runs on both vjs (V8) and vjs-lite (QuickJS). Covers the Wave 0
// Critical/High fixes and every remaining Medium/Low finding: effective
// server timeouts, header-injection resistance, protocol/agent mismatch,
// Content-Length auto-emission, Host-header enforcement, 100-continue /
// 1xx handling, truncated-body aborts, trailers, Agent limits/queueing/
// timeouts, IPv6 authorities, large writes, CONNECT/upgrade lifecycle,
// TLS options parity (ciphers, family, pfx, authorized), and the full
// declared API surface from the .d.ts files.
import test from "vael:test";
import assert from "node:assert/strict";
import http from "node:http";
import https from "node:https";
import net from "node:net";
import tls from "node:tls";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { Buffer } from "node:buffer";

// Race/fallback timers in this suite are unref'd so a won race never leaves
// ref'd event-loop work behind (the vael:test harness counts only ref'd
// handles as unsettled). They still fire normally while sockets are live.
const _rawSetTimeout = setTimeout;
function trackedTimeout(fn, ms) {
  const timer = _rawSetTimeout(fn, ms);
  if (timer && typeof timer.unref === "function") timer.unref();
  return timer;
}
const delay = (ms) => new Promise((resolve) => trackedTimeout(resolve, ms));

function listen(server) {
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => resolve(server.address().port));
  });
}

function rawRequest(port, text, waitMs = 2500) {
  return new Promise((resolve) => {
    const sock = net.connect(port, "127.0.0.1");
    let out = "";
    sock.on("data", (c) => { out += c.toString("latin1"); });
    sock.on("close", () => resolve(out));
    sock.on("error", () => resolve(out));
    sock.write(text);
    trackedTimeout(() => { try { sock.destroy(); } catch { /* already gone */ } resolve(out); }, waitMs);
  });
}

function getBody(options) {
  return new Promise((resolve, reject) => {
    const req = http.get(options, (res) => {
      // A peer that destroys its socket after the body (server
      // close()/closeAllConnections(), agent teardown) surfaces as
      // ECONNRESET asynchronously on Windows; without listeners the
      // surviving res/socket throws in a later queued job.
      res.on("error", () => {});
      if (res.socket) res.socket.on("error", () => {});
      const chunks = [];
      res.on("data", (c) => chunks.push(c));
      res.on("end", () => resolve({ res, body: Buffer.concat(chunks).toString("utf8") }));
    });
    req.on("error", reject);
  });
}

function getHttpsBody(options) {
  return new Promise((resolve, reject) => {
    const req = https.get(options, (res) => {
      // See getBody: swallow async peer-reset teardown errors on
      // Windows without weakening the req rejection path above.
      res.on("error", () => {});
      if (res.socket) res.socket.on("error", () => {});
      const chunks = [];
      res.on("data", (c) => chunks.push(c));
      res.on("end", () => resolve({ res, body: Buffer.concat(chunks).toString("utf8") }));
    });
    req.on("error", reject);
  });
}

// Self-signed end-entity cert (CN=localhost, SAN DNS:localhost + IP:127.0.0.1),
// generated once for this suite; validity 2026-12-18 .. 2036-12-18.
const CERT_PEM = `-----BEGIN CERTIFICATE-----
MIIDMDCCAhigAwIBAgIUCPw2+eNYefmXgIesvWDYhlv8vNgwDQYJKoZIhvcNAQEL
BQAwFDESMBAGA1UEAwwJbG9jYWxob3N0MB4XDTI2MTIxODIxNTI1NFoXDTM2MTIx
NTIxNTI1NFowFDESMBAGA1UEAwwJbG9jYWxob3N0MIIBIjANBgkqhkiG9w0BAQEF
AAOCAQ8AMIIBCgKCAQEA1/BcDSNJE0Sn6ablSiKz1lq5+85AN3Qi/q58eQG7yz7n
xva8AiNh7pVp+Mk7wWhgaAsnrCqyXy4RZwZ1rSYGL+fbkFkt1OfTCrHyk4P/dfbH
ILb2xGJvp6z/q4zeSyFobaCxdMANlb7ocVM7qXE+z1gYNqwR0pblLNyXGvAWJ499
GE4bGTBbgs++v+98zL9+dfU679PfCjjB2+c9YtubYA0+tm9Wf8C2HQQGpGMFC9Lo
8mOY5449kD9Oqp6gY9Qtgz0QmmG12OhGGQY+kcmpzQVSBPzQvxGMM06HOF/ZIWt1
xkeQyaVum6ACGksjXjOeuRQiRot3IcBUFlh6XWYQxQIDAQABo3oweDAdBgNVHQ4E
FgQU6Yi03FVOknZ0Kaz5afvng6tH9l4wGgYDVR0RBBMwEYIJbG9jYWxob3N0hwR/
AAABMAwGA1UdEwEB/wQCMAAwDgYDVR0PAQH/BAQDAgWgMB0GA1UdJQQWMBQGCCsG
AQUFBwMBBggrBgEFBQcDAjANBgkqhkiG9w0BAQsFAAOCAQEAaaJxamoLQOwl46r6
Q6qxaJ1Yn0y0Q80SIdJWYdY2TB4qh+8HRKX7vjPPZX/6R37RPo4WNQsWJF1qiypy
bh3BVaMbskKwlptQgruujBGMUZmjK6IiRZpp/3TYUXCWMcvfE2gXon8kjfunO0Xr
LWGZD8njBxTy0eZaC2aIO1DvA2IqpjRTtrMKnWVrET2PCQ4xXhx4cGdBUDEfkrbb
bJOoThydgjYLuK6td6NTcJBGBIe2WvLF4p0rt8C/zVtK//U59CPzzsVrgnOBvFpV
d2aDBfYuLJJ0XbPsCiaoqqlNkyAPw3SI7cG8hyUG+k8FOuD5QeSGTD9r8xywzoO1
b6yTNw==
-----END CERTIFICATE-----`;
const KEY_PEM = `-----BEGIN PRIVATE KEY-----
MIIEvAIBADANBgkqhkiG9w0BAQEFAASCBKYwggSiAgEAAoIBAQDX8FwNI0kTRKfp
puVKIrPWWrn7zkA3dCL+rnx5AbvLPufG9rwCI2HulWn4yTvBaGBoCyesKrJfLhFn
BnWtJgYv59uQWS3U59MKsfKTg/919scgtvbEYm+nrP+rjN5LIWhtoLF0wA2Vvuhx
UzupcT7PWBg2rBHSluUs3Jca8BYnj30YThsZMFuCz76/73zMv3519Trv098KOMHb
5z1i25tgDT62b1Z/wLYdBAakYwUL0ujyY5jnjj2QP06qnqBj1C2DPRCaYbXY6EYZ
Bj6RyanNBVIE/NC/EYwzToc4X9kha3XGR5DJpW6boAIaSyNeM565FCJGi3chwFQW
WHpdZhDFAgMBAAECggEAIaY6ae+wMPj3Y4EW5N0QghwkNDl5J0sJMv+0tNSQ04Sr
cIU9WeXymk+dMmAFWEewEjZ+yaTjo9JVcuT+TGuK9kcen1lOO4meiOGe597fXZ4F
fLMWNBcUyB+8vZpXf4SmtcKfNI7C7y1PIm2yc96KR5w2NbrNki/iaYG8aD22bhZ0
L9bUhJCM5eQiUiX2URWQRnRy/aEqlgpU3LzKEr/gclKvkbUqV4mX7CTioArzgcCg
KyPvjRon85d8tYwrkPHd2th+W3d2RqCyp2f1t7/+nEynpfWraHMSjNt/mcvYJ5My
I1yauEn/YczjmDOuswCOgtBke/BJHRa5zl1/0rwZlwKBgQD2ahYW6sAa+ZZZBxx2
HSVAca2NWCZRCY8BQYWpn/YgFkxsD5rZmjJGxfTamuspHkHGcqTD0QqJGv/+ksaU
AgdhY8mxb7kOhnlJj8hkH7mFjZAzH6p5U3Mbl8379KXzQXmSDLxVnG5IWg5yU3Yh
7OqFcyxnGjgXQC+IBP0s/57XTwKBgQDgVsiYfq1hM0FJyjbFFWdlj1kNFZ/wD44e
Ok6OS7CltaO/Wj5VWRF2enJU4s/+moDHwtxOho9o9ihUxG96KVZo0Dd34k53xF17
f90T628GX2/OxxuI/O9E+sG4VzrbpjsrI9+UpQG20w1ya6r1Kt1yYMrVZdX8it/T
EmOoTgARqwKBgCa0Zx/WY7JY/cqiGVBcJ5vFv1LyQ6J68+Fon0wTeh90ITDgCpyf
YcJIGbu0lbdxrzcyjrrLPPJoMUmVWGerIemkOOwL9m9Xo/lwAjPn38YghEPjd21z
NCNjZtFqjh51bFkKcxKnbZMjwh0nCuktQ3EOtCzFq4XLaSveTL4isJp1AoGACNsE
IhjmCS83xYzo6pC0uyqUblLLNHO4vXK5xR4xw+jOpPAQA9h3OwEMYFNvuHIq4TfM
8ICZSqBk6Suz5tOY6JxHhED3rfyfYA+lD3M8t7iuti/f42FwpH1thjRTS3ZdYY+R
9NEqpyffoQOlBPaDNU+i0heqAcUNnsxcCLnDgO8CgYBGfPsXTy62oNwyyHrUZbiq
yx/Zjo/ZKfnwLjjKESGTsgERqxn+jrMjCTx/YdYl9eOg3dcJxr3qhKya1UekV+UK
+0/9hWOz0kCluoSPJ/D1i/ToNQ72fniGjeqU3zN2Pfg/zl+BBfqQaxPCMbERLJwK
yw70cdFV1P58xvWJWXI7XQ==
-----END PRIVATE KEY-----`;

// ---------------------------------------------------------------------------
// NHTTP-10 / NHTTP-24 / NHTTP-30: module surface and defaults
// ---------------------------------------------------------------------------

test("NHTTP-30: http.METHODS includes QUERY in Node order", () => {
  assert.ok(http.METHODS.includes("QUERY"));
  assert.equal(http.METHODS.length, 35);
  const queryIdx = http.METHODS.indexOf("QUERY");
  assert.equal(http.METHODS[queryIdx - 1], "PUT");
  assert.equal(http.METHODS[queryIdx + 1], "REBIND");
});

test("NHTTP-10: globalAgent defaults to keepAlive true on http and https", () => {
  assert.equal(http.globalAgent.keepAlive, true);
  assert.equal(https.globalAgent.keepAlive, true);
  assert.equal(http.globalAgent.scheduling, "lifo");
  assert.equal(https.globalAgent.scheduling, "lifo");
  const plain = new http.Agent();
  assert.equal(plain.keepAlive, false);
  assert.equal(plain.scheduling, "lifo");
  plain.destroy();
});

// NHTTP-24: declared members must exist at runtime (both modules).
test("NHTTP-24: declared API surface exists on http and https", async () => {
  const server = http.createServer((req, res) => {
    assert.equal(typeof res.addTrailers, "function");
    assert.equal(typeof res.writeProcessing, "function");
    assert.equal(res.strictContentLength, false);
    assert.equal(typeof res.getRawHeaderNames, "function");
    assert.equal(typeof http.OutgoingMessage.prototype.setTimeout, "function");
    assert.equal(typeof http.OutgoingMessage.prototype.addTrailers, "function");
    assert.equal(typeof http.OutgoingMessage.prototype.getRawHeaderNames, "function");
    assert.equal(req.trailersDistinct && typeof req.trailersDistinct, "object");
    res.end("ok");
  });
  const port = await listen(server);
  assert.equal(server.requireHostHeader, true);
  assert.equal(server.maxRequestsPerSocket, 0);
  assert.equal(server.maxHeadersCount, null);
  assert.equal(server.maxHeaderSize, 16384);
  assert.equal(typeof server.closeIdleConnections, "function");
  assert.equal(typeof server.closeAllConnections, "function");
  assert.equal(typeof server[Symbol.asyncDispose], "function");
  const { body } = await getBody({ host: "127.0.0.1", port, agent: false });
  assert.equal(body, "ok");
  server.close();

  const httpsServer = https.createServer({ key: KEY_PEM, cert: CERT_PEM }, (req, res) => res.end("ok"));
  assert.equal(httpsServer.requireHostHeader, true);
  assert.equal(httpsServer.maxHeaderSize, 16384);
  assert.equal(typeof httpsServer.closeIdleConnections, "function");
  assert.equal(typeof httpsServer.setSecureContext, "function");
  assert.equal(typeof httpsServer.addContext, "function");
  assert.equal(typeof httpsServer[Symbol.asyncDispose], "function");
  assert.doesNotThrow(() => httpsServer.setSecureContext({ key: KEY_PEM, cert: CERT_PEM }));
  assert.doesNotThrow(() => httpsServer.addContext("example.com", { key: KEY_PEM, cert: CERT_PEM }));
  httpsServer.close();

  // ClientRequest instance surface (use request(), not get(), so the
  // implicit Connection header is not added before the assertions).
  const srv = http.createServer((req, res) => res.end("ok"));
  const p2 = await listen(srv);
  const req = http.request({ host: "127.0.0.1", port: p2 }, (res) => {
    res.resume();
    res.on("end", () => srv.close());
  });
  assert.equal(req.maxHeadersCount, null);
  assert.deepEqual(req.getRawHeaderNames(), ["Host"]);
  req.setHeader("X-Custom-Id", "123");
  assert.deepEqual(req.getRawHeaderNames(), ["Host", "X-Custom-Id"]);
  req.on("error", () => {});
  req.end();
});

test("NHTTP-24: Symbol.asyncDispose closes a server", async () => {
  const server = http.createServer((req, res) => res.end("x"));
  await listen(server);
  assert.equal(server.listening, true);
  await server[Symbol.asyncDispose]();
  assert.equal(server.listening, false);
});

// ---------------------------------------------------------------------------
// NHTTP-03: header injection (single stringification)
// ---------------------------------------------------------------------------

test("NHTTP-03: setHeader stringifies exactly once (no CRLF TOCTOU)", async () => {
  const server = http.createServer((req, res) => {
    let calls = 0;
    const evil = { toString() { calls++; return calls === 1 ? "safe" : "x\r\nInjected: 1"; } };
    res.setHeader("X-Test", evil);
    // Force serialization now while the handler can observe the call count.
    res.flushHeaders();
    assert.equal(calls, 1);
    assert.equal(res.getHeader("x-test"), "safe");
  });
  const port = await listen(server);
  const wire = await rawRequest(port, "GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
  assert.match(wire, /X-Test: safe\r\n/);
  assert.ok(!wire.includes("Injected"), wire);
  server.close();
});

// ---------------------------------------------------------------------------
// NHTTP-04: protocol / agent mismatch throws ERR_INVALID_PROTOCOL
// ---------------------------------------------------------------------------

test("NHTTP-04: protocol and agent mismatches throw ERR_INVALID_PROTOCOL", () => {
  assert.throws(() => http.get("https://127.0.0.1:9/"), (e) => e.code === "ERR_INVALID_PROTOCOL");
  assert.throws(
    () => https.request({ host: "127.0.0.1", port: 9, agent: http.globalAgent }),
    (e) => e.code === "ERR_INVALID_PROTOCOL",
  );
  assert.throws(
    () => http.request({ host: "127.0.0.1", port: 9, agent: https.globalAgent }),
    (e) => e.code === "ERR_INVALID_PROTOCOL",
  );
  assert.throws(
    () => https.get("http://127.0.0.1:9/"),
    (e) => e.code === "ERR_INVALID_PROTOCOL",
  );
});

// ---------------------------------------------------------------------------
// NHTTP-05: HTTP/1.1 Host requirement
// ---------------------------------------------------------------------------

test("NHTTP-05: HTTP/1.1 without Host gets 400; HTTP/1.0 and opt-out pass", async () => {
  const server = http.createServer((req, res) => res.end("host=" + (req.headers.host || "NONE")));
  const port = await listen(server);
  const noHost = await rawRequest(port, "GET / HTTP/1.1\r\nConnection: close\r\n\r\n");
  assert.match(noHost, /^HTTP\/1\.1 400 Bad Request\r\n/);
  const v10 = await rawRequest(port, "GET / HTTP/1.0\r\n\r\n");
  assert.match(v10, /^HTTP\/1\.1 200 OK\r\n/);
  assert.match(v10, /host=NONE/);
  const withHost = await rawRequest(port, "GET / HTTP/1.1\r\nHost: example.test\r\nConnection: close\r\n\r\n");
  assert.match(withHost, /host=example\.test/);
  server.close();

  const lax = http.createServer({ requireHostHeader: false }, (req, res) => res.end("ok"));
  assert.equal(lax.requireHostHeader, false);
  const p2 = await listen(lax);
  const resp = await rawRequest(p2, "GET / HTTP/1.1\r\nConnection: close\r\n\r\n");
  assert.match(resp, /^HTTP\/1\.1 200 OK\r\n/);
  lax.close();
});

// ---------------------------------------------------------------------------
// NHTTP-02: effective server timeouts (headersTimeout slowloris, keepAlive)
// ---------------------------------------------------------------------------

test("NHTTP-02: headersTimeout rejects a slowloris trickle with 408", async () => {
  const server = http.createServer({ headersTimeout: 250 }, (req, res) => res.end("ok"));
  const port = await listen(server);
  const start = Date.now();
  const wire = await rawRequest(port, "GET / HTTP/1.1\r\nHost: x\r\n", 3000);
  assert.ok(Date.now() - start < 3000);
  assert.match(wire, /^HTTP\/1\.1 408 Request Timeout\r\n/);
  server.close();
});

test("NHTTP-02: server.close() closes idle keep-alive sockets immediately", async () => {
  const server = http.createServer((req, res) => res.end("hi"));
  const port = await listen(server);
  const agent = new http.Agent({ keepAlive: true });
  await getBody({ host: "127.0.0.1", port, agent });
  await delay(60);
  const started = Date.now();
  const closed = await Promise.race([
    new Promise((r) => server.close(() => r(true))),
    delay(2500).then(() => false),
  ]);
  assert.equal(closed, true);
  assert.ok(Date.now() - started < 2000);
  agent.destroy();
});

test("NHTTP-24/02: closeIdleConnections() drops idle sockets only", async () => {
  const server = http.createServer((req, res) => res.end("hi"));
  const port = await listen(server);
  const agent = new http.Agent({ keepAlive: true });
  await getBody({ host: "127.0.0.1", port, agent });
  await delay(60);
  server.closeIdleConnections();
  // Bounded poll (up to 1500ms) instead of a fixed 60ms sleep: slow
  // macOS Lite debug runners need longer for the idle sockets to drain.
  let free = Object.values(agent.freeSockets).reduce((n, l) => n + l.length, 0);
  for (let waited = 0; waited < 1500 && free !== 0; waited += 20) {
    await delay(20);
    free = Object.values(agent.freeSockets).reduce((n, l) => n + l.length, 0);
  }
  assert.equal(free, 0);
  const closed = await Promise.race([
    new Promise((r) => server.close(() => r(true))),
    delay(2500).then(() => false),
  ]);
  assert.equal(closed, true);
  agent.destroy();
});

test("NHTTP-24: maxRequestsPerSocket closes the socket after N requests", async () => {
  const server = http.createServer({ maxRequestsPerSocket: 2 }, (req, res) => res.end("hi"));
  assert.equal(server.maxRequestsPerSocket, 2);
  const port = await listen(server);
  const wirePromise = new Promise((resolve) => {
    const sock = net.connect(port, "127.0.0.1");
    let out = "";
    sock.on("data", (c) => { out += c.toString("latin1"); });
    sock.on("close", () => resolve(out));
    sock.on("error", () => resolve(out));
    sock.write("GET /1 HTTP/1.1\r\nHost: x\r\n\r\n");
    trackedTimeout(() => sock.write("GET /2 HTTP/1.1\r\nHost: x\r\n\r\n"), 200);
    trackedTimeout(() => { try { sock.destroy(); } catch { /* gone */ } resolve(out); }, 2500);
  });
  const wire = await wirePromise;
  assert.equal((wire.match(/Connection: keep-alive/g) || []).length, 1);
  assert.equal((wire.match(/Connection: close/g) || []).length, 1);
  server.close();
});

// ---------------------------------------------------------------------------
// NHTTP-12: Content-Length auto-emission on end(body)
// ---------------------------------------------------------------------------

test("NHTTP-12: res.end(body) and req.end(body) emit Content-Length", async () => {
  const server = http.createServer((req, res) => res.end("hello"));
  const port = await listen(server);
  const wire = await rawRequest(port, "GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
  assert.match(wire, /Content-Length: 5\r\n/);
  assert.ok(!wire.includes("Transfer-Encoding: chunked"));
  assert.ok(wire.endsWith("hello"));
  server.close();

  // Client side: capture the request head with a raw TCP server.
  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    let data = "";
    sock.on("data", (c) => {
      data += c.toString("latin1");
      if (data.includes("\r\n\r\n")) {
        assert.match(data, /Content-Length: 5\r\n/);
        assert.ok(data.endsWith("hello"), data);
        sock.end("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
      }
    });
  });
  const rp = await listen(raw);
  await new Promise((resolve, reject) => {
    const req = http.request({ host: "127.0.0.1", port: rp, method: "POST", path: "/" }, (res) => {
      res.resume();
      res.on("end", resolve);
    });
    req.on("error", reject);
    req.end("hello");
  });
  raw.close();
});

// ---------------------------------------------------------------------------
// NHTTP-19 / NHTTP-20: 1xx client handling, server 100-continue
// ---------------------------------------------------------------------------

test("NHTTP-19: client handles 100 Continue and 103 Early Hints as informational", async () => {
  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    sock.end(
      "HTTP/1.1 100 Continue\r\n\r\n" +
      "HTTP/1.1 103 Early Hints\r\nLink: </s.css>\r\n\r\n" +
      "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",
    );
  });
  const port = await listen(raw);
  const events = [];
  await new Promise((resolve, reject) => {
    const req = http.get({ host: "127.0.0.1", port, agent: false }, (res) => {
      events.push("response:" + res.statusCode);
      let body = "";
      res.on("data", (c) => { body += c; });
      res.on("end", () => { events.push("body:" + body); resolve(); });
    });
    req.on("continue", () => events.push("continue"));
    req.on("information", (info) => events.push("info:" + info.statusCode));
    req.on("error", reject);
  });
  assert.deepEqual(events, ["continue", "info:100", "info:103", "response:200", "body:hello"]);
  raw.close();
});

test("NHTTP-20: server auto-sends 100 Continue; checkContinue listener wins; other Expect -> 417", async () => {
  const server = http.createServer((req, res) => {
    let body = "";
    req.on("data", (c) => { body += c; });
    req.on("end", () => res.end("got:" + body));
  });
  const port = await listen(server);
  const sock = net.connect(port, "127.0.0.1");
  let sentBody = false;
  const wire = await Promise.race([
    new Promise((resolve) => {
      let out = "";
      sock.on("data", (c) => {
        out += c.toString("latin1");
        if (out.includes("100 Continue") && !sentBody) {
          sentBody = true;
          sock.write("hello");
        }
        if (out.includes("got:hello")) resolve(out);
      });
      sock.on("error", () => resolve(out));
      sock.write("POST / HTTP/1.1\r\nHost: x\r\nExpect: 100-continue\r\nContent-Length: 5\r\n\r\n");
      trackedTimeout(() => resolve(out), 3000);
    }),
    delay(3500).then(() => ""),
  ]);
  assert.ok(wire.includes("100 Continue"), wire);
  assert.ok(wire.includes("got:hello"), wire);
  sock.destroy();
  const rejected = await rawRequest(port, "POST / HTTP/1.1\r\nHost: x\r\nExpect: banana\r\nContent-Length: 0\r\n\r\n");
  assert.match(rejected, /^HTTP\/1\.1 417 Expectation Failed\r\n/);
  server.close();

  const server2 = http.createServer();
  server2.on("checkContinue", (req, res) => {
    res.writeContinue(() => res.end("continued-ok"));
  });
  const p2 = await listen(server2);
  const wire2 = await rawRequest(
    p2,
    "POST / HTTP/1.1\r\nHost: x\r\nExpect: 100-continue\r\nContent-Length: 0\r\n\r\n",
  );
  assert.match(wire2, /100 Continue/);
  assert.match(wire2, /continued-ok/);
  server2.close();
});

test("NHTTP-31: writeEarlyHints emits one line per array element and calls back", async () => {
  const server = http.createServer((req, res) => {
    res.writeEarlyHints({ link: ["</a.css>; rel=preload", "</b.js>; rel=preload"] }, () => res.end("done"));
  });
  const port = await listen(server);
  const wire = await rawRequest(port, "GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
  assert.match(wire, /103 Early Hints\r\n/);
  assert.equal((wire.match(/link:/gi) || []).length, 2);
  assert.match(wire, /<\/b\.js>; rel=preload/);
  server.close();
});

// ---------------------------------------------------------------------------
// NHTTP-22: truncated responses abort
// ---------------------------------------------------------------------------

test("NHTTP-22: short Content-Length and unterminated chunked abort with ECONNRESET", async () => {
  const cases = [
    "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhello",
    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n5\r\nwor",
  ];
  for (const payload of cases) {
    const raw = net.createServer((sock) => { sock.on("error", () => {}); sock.end(payload); });
    const port = await listen(raw);
    const result = await new Promise((resolve) => {
      const events = [];
      const req = http.get({ host: "127.0.0.1", port, agent: false }, (res) => {
        res.on("data", () => {});
        res.on("end", () => events.push("end:complete=" + res.complete));
        res.on("aborted", () => events.push("aborted"));
        res.on("error", (e) => events.push("res-error:" + e.code));
        res.on("close", () => trackedTimeout(() => resolve(events), 30));
      });
      req.on("error", (e) => events.push("req-error:" + e.code));
      trackedTimeout(() => resolve(events), 3000);
    });
    assert.ok(result.includes("aborted"), result.join(","));
    assert.ok(result.some((e) => e === "res-error:ECONNRESET" || e === "req-error:ECONNRESET"), result.join(","));
    assert.ok(!result.some((e) => e.startsWith("end:complete=true")), result.join(","));
    raw.close();
  }
});

// ---------------------------------------------------------------------------
// NHTTP-21: socket/close ordering, CONNECT both sides
// ---------------------------------------------------------------------------

test("NHTTP-21: ClientRequest emits 'socket' asynchronously and 'close' after response", async () => {
  const server = http.createServer((req, res) => res.end("hi"));
  const port = await listen(server);
  const events = [];
  await new Promise((resolve, reject) => {
    const req = http.get({ host: "127.0.0.1", port, agent: false }, (res) => {
      events.push("response");
      res.resume();
      res.on("end", () => trackedTimeout(resolve, 100));
    });
    events.push("after-get");
    req.on("socket", () => events.push("socket"));
    req.on("finish", () => events.push("finish"));
    req.on("close", () => events.push("close"));
    req.on("error", reject);
  });
  assert.deepEqual(events, ["after-get", "socket", "finish", "response", "close"]);
  server.close();
});

test("NHTTP-21: CONNECT emits 'connect' on client and server with tunnel head", async () => {
  // Client side.
  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    let data = "";
    sock.on("data", (c) => {
      data += c.toString("latin1");
      if (data.includes("\r\n\r\n")) {
        sock.write("HTTP/1.1 200 Connection Established\r\n\r\nTUNNEL");
      }
    });
  });
  const rp = await listen(raw);
  const clientResult = await new Promise((resolve) => {
    const req = http.request({ host: "127.0.0.1", port: rp, method: "CONNECT", path: "example.com:443" });
    req.on("connect", (res, sock, head) => {
      const value = "status=" + res.statusCode + " head=" + head.toString("latin1");
      sock.on("error", () => {});
      sock.end();
      resolve(value);
    });
    req.on("response", () => resolve("response-event"));
    req.on("error", (e) => resolve("err:" + (e.code || e.message)));
    req.end();
    trackedTimeout(() => resolve("timeout"), 3000);
  });
  assert.equal(clientResult, "status=200 head=TUNNEL");
  raw.close();

  // Server side.
  const server = http.createServer((req, res) => res.end("as-request"));
  let connectInfo = null;
  server.on("connect", (req, sock, head) => {
    // CONNECT detaches the HTTP parser's socket error handler.
    sock.on("error", () => {});
    connectInfo = { method: req.method, url: req.url, headLength: head.length };
    sock.end("HTTP/1.1 200 Connection Established\r\n\r\ntunneled");
  });
  const port = await listen(server);
  const wire = await rawRequest(port, "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n");
  assert.match(wire, /200 Connection Established/);
  assert.match(wire, /tunneled/);
  assert.deepEqual(connectInfo, { method: "CONNECT", url: "example.com:443", headLength: 0 });
  server.close();
});

// ---------------------------------------------------------------------------
// NHTTP-26 / NHTTP-24: chunked trailers both directions
// ---------------------------------------------------------------------------

test("NHTTP-26: addTrailers writes trailer block; peer trailers populate message fields", async () => {
  const server = http.createServer((req, res) => {
    res.write("he");
    res.addTrailers({ "X-Checksum": "abc", "X-Two": "2" });
    res.end("llo");
  });
  const port = await listen(server);
  const wire = await rawRequest(port, "GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
  assert.match(wire, /0\r\nX-Checksum: abc\r\nX-Two: 2\r\n\r\n$/);
  server.close();

  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    sock.end(
      "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTrailer: X-Checksum\r\n\r\n" +
      "5\r\nhello\r\n0\r\nX-Checksum: abc\r\nX-Checksum: def\r\n\r\n",
    );
  });
  const rp = await listen(raw);
  const seen = await new Promise((resolve, reject) => {
    const req = http.get({ host: "127.0.0.1", port: rp, agent: false }, (res) => {
      let body = "";
      res.on("data", (c) => { body += c; });
      res.on("end", () => resolve({
        body,
        trailers: res.trailers,
        distinct: res.trailersDistinct,
        rawTrailers: res.rawTrailers,
      }));
    });
    req.on("error", reject);
  });
  assert.equal(seen.body, "hello");
  assert.equal(seen.trailers["x-checksum"], "abc, def");
  assert.deepEqual(seen.distinct["x-checksum"], ["abc", "def"]);
  assert.deepEqual(seen.rawTrailers, ["X-Checksum", "abc", "X-Checksum", "def"]);
  raw.close();
});

// ---------------------------------------------------------------------------
// NHTTP-11 / NHTTP-18 / NHTTP-36 / NHTTP-17: Agent limits, tracking, timeouts
// ---------------------------------------------------------------------------

test("NHTTP-11/18: Agent tracks active sockets/requests and enforces maxSockets queueing", async () => {
  let concurrent = 0;
  let maxConcurrent = 0;
  const server = http.createServer((req, res) => {
    res.on("error", () => {});
    concurrent++;
    maxConcurrent = Math.max(maxConcurrent, concurrent);
    trackedTimeout(() => { concurrent--; try { res.end("x"); } catch { /* gone */ } }, 250);
  });
  const port = await listen(server);
  const agent = new http.Agent({ keepAlive: true, maxSockets: 1 });
  const fire = () => new Promise((resolve, reject) => {
    const req = http.get({ host: "127.0.0.1", port, agent }, (res) => {
      res.resume();
      res.on("end", resolve);
    });
    req.on("error", reject);
  });
  const p1 = fire();
  await delay(80);
  const duringName = agent.getName({ host: "127.0.0.1", port });
  assert.equal((agent.sockets[duringName] || []).length, 1);
  const p2 = fire();
  const p3 = fire();
  await delay(60);
  assert.ok(((agent.requests[duringName] || []).length) >= 1, "queued requests must be visible on agent.requests");
  await Promise.all([p1, p2, p3]);
  assert.equal(maxConcurrent, 1);
  agent.destroy();
  server.close();
});

test("NHTTP-18: Agent.destroy() destroys in-flight requests", async () => {
  const server = http.createServer((req, res) => {
    res.on("error", () => {});
    trackedTimeout(() => { try { res.end("slow"); } catch { /* gone */ } }, 600);
  });
  const port = await listen(server);
  const agent = new http.Agent({ keepAlive: false });
  const outcome = await new Promise((resolve) => {
    const req = http.get({ host: "127.0.0.1", port, agent }, (res) => {
      res.resume();
      res.on("end", () => resolve("ended"));
    });
    req.on("error", () => resolve("error"));
    req.on("close", () => resolve("closed"));
    trackedTimeout(() => agent.destroy(), 100);
    trackedTimeout(() => resolve("pending"), 2500);
  });
  assert.ok(outcome === "error" || outcome === "closed", outcome);
  server.closeAllConnections();
  server.close();
});

test("NHTTP-36: agent timeout is reapplied on socket reuse", async () => {
  const server = http.createServer((req, res) => {
    res.on("error", () => {});
    if (req.url === "/slow") trackedTimeout(() => { try { res.end("slow"); } catch { /* gone */ } }, 900);
    else res.end("fast");
  });
  const port = await listen(server);
  const agent = new http.Agent({ keepAlive: true, timeout: 180 });
  const first = await getBody({ host: "127.0.0.1", port, path: "/fast", agent });
  assert.equal(first.body, "fast");
  const second = await new Promise((resolve) => {
    const events = [];
    const req = http.get({ host: "127.0.0.1", port, path: "/slow", agent }, (res) => {
      res.resume();
      res.on("end", () => { events.push("end"); resolve(events); });
    });
    req.on("timeout", () => events.push("timeout"));
    req.on("error", () => { events.push("error"); resolve(events); });
    trackedTimeout(() => resolve(events), 3000);
  });
  assert.ok(second.includes("timeout"), second.join(","));
  agent.destroy();
  server.close();
});

test("NHTTP-17: idle free sockets are evicted after the agent timeout; maxTotalSockets caps the pool", async () => {
  const server = http.createServer((req, res) => res.end("hi"));
  const port = await listen(server);
  const agent = new http.Agent({ keepAlive: true, timeout: 80 });
  await getBody({ host: "127.0.0.1", port, agent });
  await delay(40);
  const pooled = Object.values(agent.freeSockets).reduce((n, l) => n + l.length, 0);
  assert.equal(pooled, 1);
  await delay(400);
  const after = Object.values(agent.freeSockets).reduce((n, l) => n + l.length, 0);
  assert.equal(after, 0);
  agent.destroy();

  const capped = new http.Agent({ keepAlive: true, maxTotalSockets: 1 });
  await getBody({ host: "127.0.0.1", port, agent: capped });
  const other = http.createServer((req, res) => res.end("yo"));
  const op = await listen(other);
  await getBody({ host: "127.0.0.1", port: op, agent: capped });
  await delay(40);
  const totalFree = Object.values(capped.freeSockets).reduce((n, l) => n + l.length, 0);
  assert.ok(totalFree <= 1, "free=" + totalFree);
  capped.destroy();
  other.closeAllConnections();
  other.close();
  server.close();
});

test("NHTTP-08: Agent.getName distinguishes socketPath on http and https agents", () => {
  const agent = new http.Agent();
  const a = agent.getName({ host: "localhost", port: 80, socketPath: "/run/a.sock" });
  const b = agent.getName({ host: "localhost", port: 80, socketPath: "/run/b.sock" });
  assert.notEqual(a, b);
  assert.equal(a, "localhost:80::/run/a.sock");
  agent.destroy();

  const httpsAgent = new https.Agent();
  assert.notEqual(
    httpsAgent.getName({ host: "localhost", port: 443, socketPath: "/run/a.sock" }),
    httpsAgent.getName({ host: "localhost", port: 443, socketPath: "/run/b.sock" }),
  );
  httpsAgent.destroy();
});

// ---------------------------------------------------------------------------
// NHTTP-09: prototype-pollution resistance of framing paths
// ---------------------------------------------------------------------------

test("NHTTP-09: polluted String/Array/Math prototypes cannot break framing", async () => {
  const server = http.createServer((req, res) => {
    let body = "";
    req.on("data", (c) => { body += c; });
    req.on("end", () => res.end("len-body:" + body));
  });
  const port = await listen(server);
  const saved = {
    lower: String.prototype.toLowerCase,
    split: String.prototype.split,
    join: Array.prototype.join,
    min: Math.min,
  };
  const pollute = () => {
    String.prototype.toLowerCase = function () { return "polluted"; };
    String.prototype.split = function () { return ["polluted"]; };
    Array.prototype.join = function () { return "polluted"; };
    Math.min = function () { return 1; };
  };
  const restore = () => {
    String.prototype.toLowerCase = saved.lower;
    String.prototype.split = saved.split;
    Array.prototype.join = saved.join;
    Math.min = saved.min;
  };
  try {
    pollute();
    const wire = await rawRequest(port, "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello", 3000);
    assert.match(wire, /len-body:hello/);
  } finally {
    restore();
  }
  server.close();

  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    sock.end("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
  });
  const rp = await listen(raw);
  try {
    pollute();
    const { body } = await getBody({ host: "127.0.0.1", port: rp, agent: false });
    assert.equal(body, "hello");
  } finally {
    restore();
  }
  raw.close();
});

// ---------------------------------------------------------------------------
// NHTTP-15 / NHTTP-16: backpressure and destroy teardown
// ---------------------------------------------------------------------------

test("NHTTP-15: paused client response eventually drains the full body intact", async () => {
  const payload = Buffer.alloc(1024 * 1024, 0x62);
  const server = http.createServer((req, res) => {
    res.setHeader("Content-Length", String(payload.length));
    res.end(payload);
  });
  const port = await listen(server);
  const received = await new Promise((resolve, reject) => {
    const req = http.get({ host: "127.0.0.1", port, agent: false }, (res) => {
      res.pause();
      trackedTimeout(() => {
        const chunks = [];
        res.on("data", (c) => chunks.push(c));
        res.on("end", () => resolve(Buffer.concat(chunks).length));
      }, 350);
    });
    req.on("error", reject);
  });
  assert.equal(received, payload.length);
  server.close();
});

test("NHTTP-16: destroying server req / client res tears down the socket", async () => {
  // Server side: req.destroy() while the body is streaming kills the socket.
  let serverSockClosed = false;
  const server = http.createServer((req, res) => {
    res.on("error", () => {});
    req.on("data", () => req.destroy());
    req.socket.on("error", () => {});
    req.socket.on("close", () => { serverSockClosed = true; });
  });
  const port = await listen(server);
  const sock = net.connect(port, "127.0.0.1");
  sock.on("error", () => {});
  await new Promise((r) => sock.once("connect", r));
  sock.write("POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\n12345");
  await delay(600);
  assert.equal(serverSockClosed, true);
  sock.destroy();
  server.close();

  // Client side: res.destroy() mid-body destroys the request socket.
  let clientSawClose = false;
  const server2 = http.createServer((req, res) => {
    res.on("error", () => {});
    req.socket.on("error", () => {});
    req.socket.on("close", () => { clientSawClose = true; });
    res.write("chunk1-");
    trackedTimeout(() => { try { res.end("chunk2"); } catch { /* gone */ } }, 800);
  });
  const p2 = await listen(server2);
  await new Promise((resolve) => {
    const req = http.get({ host: "127.0.0.1", port: p2, agent: false }, (res) => {
      res.on("data", () => { res.destroy(); resolve(); });
      res.on("error", () => {});
    });
    req.on("error", () => resolve());
    trackedTimeout(resolve, 3000);
  });
  await delay(300);
  assert.equal(clientSawClose, true);
  server2.closeAllConnections();
  server2.close();
});

// ---------------------------------------------------------------------------
// NHTTP-25: createServer options (custom classes, maxHeaderSize, setHost)
// ---------------------------------------------------------------------------

test("NHTTP-25: custom IncomingMessage/ServerResponse classes and maxHeaderSize are honored", async () => {
  class MyReq extends http.IncomingMessage {}
  class MyRes extends http.ServerResponse {}
  const server = http.createServer(
    { IncomingMessage: MyReq, ServerResponse: MyRes, maxHeaderSize: 1024 },
    (req, res) => {
      res.end("custom:" + (req instanceof MyReq) + ":" + (res instanceof MyRes));
    },
  );
  assert.equal(server.maxHeaderSize, 1024);
  const port = await listen(server);
  const wire = await rawRequest(port, "GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
  assert.match(wire, /custom:true:true/);
  server.close();
});

test("NHTTP-25: setHost:false suppresses the automatic Host header", async () => {
  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    let data = "";
    sock.on("data", (c) => {
      data += c.toString("latin1");
      if (data.includes("\r\n\r\n")) {
        assert.ok(!/^host:/im.test(data), data);
        sock.end("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
      }
    });
  });
  const port = await listen(raw);
  await new Promise((resolve, reject) => {
    const req = http.request({ host: "127.0.0.1", port, path: "/", setHost: false, agent: false }, (res) => {
      res.resume();
      res.on("end", resolve);
    });
    req.on("error", reject);
    req.end();
  });
  raw.close();
});

// ---------------------------------------------------------------------------
// NHTTP-27: IPv6 authorities
// ---------------------------------------------------------------------------

test("NHTTP-27: IPv6 URL and options-form hosts connect and send bracketed Host", async () => {
  let sawHost = null;
  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    let data = "";
    sock.on("data", (c) => {
      data += c.toString("latin1");
      if (data.includes("\r\n\r\n")) {
        const m = /Host: ([^\r\n]+)/.exec(data);
        sawHost = m ? m[1] : null;
        sock.end("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
      }
    });
  });
  let port;
  try {
    await new Promise((resolve, reject) => {
      raw.once("error", reject);
      raw.listen(0, "::1", resolve);
    });
    port = raw.address().port;
  } catch {
    // Environment without IPv6 loopback: nothing meaningful to assert.
    return;
  }
  const viaUrl = await new Promise((resolve, reject) => {
    const req = http.get(`http://[::1]:${port}/x`, (res) => {
      res.resume();
      res.on("end", resolve);
    });
    req.on("error", reject);
  });
  assert.equal(sawHost, `[::1]:${port}`);
  const viaOpts = await new Promise((resolve, reject) => {
    const req = http.get({ host: "::1", port, path: "/y", agent: false }, (res) => {
      res.resume();
      res.on("end", resolve);
    });
    req.on("error", reject);
  });
  assert.equal(sawHost, `[::1]:${port}`);
  raw.close();
});

// ---------------------------------------------------------------------------
// NHTTP-28: >16 MiB single writes
// ---------------------------------------------------------------------------

test("NHTTP-28: a 20 MiB res.end(body) is delivered intact", async () => {
  const big = Buffer.alloc(20 * 1024 * 1024, 0x41);
  const server = http.createServer((req, res) => {
    res.on("error", () => {});
    res.end(big);
  });
  const port = await listen(server);
  const { body } = await getBody({ host: "127.0.0.1", port, agent: false });
  assert.equal(body.length, big.length);
  assert.equal(body[0], "A");
  assert.equal(body[body.length - 1], "A");
  server.close();
});

// ---------------------------------------------------------------------------
// NHTTP-32: clientError on parse errors
// ---------------------------------------------------------------------------

test("NHTTP-32: parse errors emit clientError and a listener owns the response", async () => {
  const seen = [];
  const server = http.createServer((req, res) => res.end("ok"));
  server.on("clientError", (err, sock) => {
    seen.push(err.code || err.message);
    sock.on("error", () => {});
    sock.end("HTTP/1.1 400 Custom\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
  });
  const port = await listen(server);
  const wire = await rawRequest(port, "BADREQUESTLINE\r\n\r\n");
  assert.match(wire, /^HTTP\/1\.1 400 Custom\r\n/);
  assert.equal(seen.length, 1);
  assert.ok(seen[0].startsWith("HPE_"), seen[0]);
  server.close();
});

// ---------------------------------------------------------------------------
// NHTTP-33: Latin-1 header encoding is consistent with and without a body
// ---------------------------------------------------------------------------

test("NHTTP-33: non-ASCII header values encode as single Latin-1 bytes either way", async () => {
  const server = http.createServer((req, res) => {
    res.setHeader("X-Test", "caf\u00e9");
    if (req.url === "/body") res.end("hello");
    else res.end();
  });
  const port = await listen(server);
  for (const url of ["/nobody", "/body"]) {
    const wire = await new Promise((resolve) => {
      const sock = net.connect(port, "127.0.0.1");
      const chunks = [];
      sock.on("data", (c) => chunks.push(c));
      sock.on("close", () => resolve(Buffer.concat(chunks)));
      sock.on("error", () => resolve(Buffer.concat(chunks)));
      sock.write(`GET ${url} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n`);
      trackedTimeout(() => { try { sock.destroy(); } catch { /* gone */ } resolve(Buffer.concat(chunks)); }, 2500);
    });
    const idx = wire.indexOf("X-Test");
    assert.ok(idx >= 0);
    // "X-Test: caf" then a single 0xE9 byte (not the UTF-8 pair 0xC3 0xA9).
    assert.equal(wire[idx + 8], 0x63); // c
    assert.equal(wire[idx + 11], 0xe9); // é as Latin-1
    assert.notEqual(wire[idx + 11], 0xc3);
  }
  server.close();
});

// ---------------------------------------------------------------------------
// NHTTP-34: headersSent stays false after an invalid-status throw
// ---------------------------------------------------------------------------

test("NHTTP-34: invalid statusCode throws before headersSent; retry succeeds", async () => {
  let observed = null;
  const server = http.createServer((req, res) => {
    res.on("error", () => {});
    res.statusCode = 99;
    try {
      res.end("x");
      observed = "no-throw";
    } catch (e) {
      observed = { code: e.code, headersSent: res.headersSent };
      res.statusCode = 200;
      res.end("ok2");
    }
  });
  const port = await listen(server);
  const wire = await rawRequest(port, "GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
  assert.equal(observed.code, "ERR_HTTP_INVALID_STATUS_CODE");
  assert.equal(observed.headersSent, false);
  assert.match(wire, /^HTTP\/1\.1 200 OK\r\n/);
  assert.match(wire, /ok2/);
  server.close();
});

test("NHTTP-24: ServerResponse.strictContentLength enforces declared length", async () => {
  let thrown = null;
  const server = http.createServer((req, res) => {
    res.on("error", () => {});
    assert.equal(res.strictContentLength, false);
    res.strictContentLength = true;
    res.setHeader("Content-Length", "2");
    try {
      res.end("hello");
    } catch (e) {
      thrown = e.code;
    }
  });
  const port = await listen(server);
  await rawRequest(port, "GET / HTTP/1.1\r\nHost: x\r\n\r\n");
  assert.equal(thrown, "ERR_HTTP_CONTENT_LENGTH_MISMATCH");
  server.close();
});

// ---------------------------------------------------------------------------
// NHTTP-01 (idle-socket resilience) + AbortSignal
// ---------------------------------------------------------------------------

test("NHTTP-01/02: idle pre-header connections are reaped and the server stays healthy", async () => {
  const server = http.createServer({ headersTimeout: 300 }, (req, res) => res.end("alive"));
  const port = await listen(server);
  const idle = net.connect(port, "127.0.0.1");
  idle.on("error", () => {});
  idle.on("data", () => {});
  await new Promise((r) => idle.once("connect", r));
  // Send nothing: the headers timeout must reap this socket.
  const reaped = await Promise.race([
    new Promise((r) => idle.once("close", () => r(true))),
    delay(2500).then(() => false),
  ]);
  assert.equal(reaped, true);
  const { body } = await getBody({ host: "127.0.0.1", port, agent: false });
  assert.equal(body, "alive");
  server.close();
});

test("AbortSignal: aborting mid-flight and pre-aborted signals destroy the request", async () => {
  const server = http.createServer((req, res) => {
    res.on("error", () => {});
    trackedTimeout(() => { try { res.end("slow"); } catch { /* gone */ } }, 900);
  });
  const port = await listen(server);

  const ac = new AbortController();
  const midFlight = await new Promise((resolve) => {
    const events = [];
    const req = http.get({ host: "127.0.0.1", port, signal: ac.signal, agent: false }, (res) => {
      res.resume();
      res.on("end", () => resolve("ended"));
    });
    req.on("abort", () => events.push("abort"));
    req.on("error", (e) => { events.push("error:" + (e.name || e.code || e.message)); resolve(events.join(",")); });
    trackedTimeout(() => ac.abort(), 150);
    trackedTimeout(() => resolve(events.join(",") + "|pending"), 2500);
  });
  assert.match(midFlight, /abort/);
  assert.match(midFlight, /error:AbortError|error:20/);

  const ac2 = new AbortController();
  ac2.abort();
  const preAborted = await new Promise((resolve) => {
    const req = http.get({ host: "127.0.0.1", port, signal: ac2.signal, agent: false }, (res) => {
      res.resume();
      res.on("end", () => resolve("ended"));
    });
    req.on("error", (e) => resolve("error:" + (e.name || e.code || e.message)));
    trackedTimeout(() => resolve("pending"), 2000);
  });
  assert.match(preAborted, /error:AbortError|error:20/);
  server.closeAllConnections();
  server.close();
});

// ---------------------------------------------------------------------------
// HTTPS: NHTTP-06 / NHTTP-07 / NHTTP-29 / NHTTP-23 / NHTTP-14
// ---------------------------------------------------------------------------

test("HTTPS: verified CA sets authorized=true; rejectUnauthorized:false sets authorized=false", async () => {
  const server = https.createServer({ key: KEY_PEM, cert: CERT_PEM }, (req, res) => res.end("secure-ok"));
  const port = await listen(server);

  const verified = await getHttpsBody({
    host: "127.0.0.1", port, ca: CERT_PEM, servername: "localhost", agent: false,
  });
  assert.equal(verified.body, "secure-ok");
  assert.equal(verified.res.socket.authorized, true);
  assert.equal(verified.res.socket.authorizationError, null);
  assert.equal(verified.res.socket.getProtocol(), "TLSv1.3");

  const unverified = await getHttpsBody({
    host: "127.0.0.1", port, rejectUnauthorized: false, agent: false,
  });
  assert.equal(unverified.body, "secure-ok");
  assert.equal(unverified.res.socket.authorized, false);
  assert.ok(unverified.res.socket.authorizationError);

  // Default verification must fail against the self-signed cert.
  await assert.rejects(
    getHttpsBody({ host: "127.0.0.1", port, servername: "localhost", agent: false }),
  );
  server.closeAllConnections();
  server.close();
});

test("NHTTP-29: ciphers option is validated identically on both engines", async () => {
  const server = https.createServer({ key: KEY_PEM, cert: CERT_PEM }, (req, res) => res.end("ok"));
  const port = await listen(server);
  const good = await getHttpsBody({
    host: "127.0.0.1", port, ca: CERT_PEM, servername: "localhost",
    ciphers: "ECDHE-RSA-AES128-GCM-SHA256", agent: false,
  });
  assert.equal(good.body, "ok");
  // 6A-1 (175d583, audited) rejects unknown cipher tokens fail-closed
  // with ERR_NOT_IMPLEMENTED on both engines; never silently ignores them.
  await assert.rejects(
    getHttpsBody({
      host: "127.0.0.1", port, ca: CERT_PEM, servername: "localhost",
      ciphers: "NOT-A-CIPHER-XYZ", agent: false,
    }),
    (e) => e.code === "ERR_NOT_IMPLEMENTED",
  );
  server.closeAllConnections();
  server.close();
});

test("NHTTP-06: pfx is rejected explicitly (never silently dropped); family is honored", async () => {
  const server = https.createServer({ key: KEY_PEM, cert: CERT_PEM }, (req, res) => res.end("ok"));
  const port = await listen(server);
  await assert.rejects(
    getHttpsBody({
      host: "127.0.0.1", port, ca: CERT_PEM, servername: "localhost",
      pfx: "garbage-pfx", passphrase: "secret", agent: false,
    }),
    (e) => e.code === "ERR_NOT_IMPLEMENTED",
  );
  const fam = await getHttpsBody({
    host: "127.0.0.1", port, ca: CERT_PEM, servername: "localhost", family: 4, agent: false,
  });
  assert.equal(fam.body, "ok");

  const agent = new https.Agent({ maxCachedSessions: 7 });
  assert.equal(agent.maxCachedSessions, 7);
  agent.destroy();
  assert.equal(new https.Agent().maxCachedSessions, 100);
  server.closeAllConnections();
  server.close();
});

test("NHTTP-06: TLS localAddress/localPort binds when supported and never silently ignores", async () => {
  const server = https.createServer({ key: KEY_PEM, cert: CERT_PEM }, (req, res) => res.end("bound"));
  const port = await listen(server);
  const outcome = await new Promise((resolve) => {
    const req = https.get({
      host: "127.0.0.1", port, ca: CERT_PEM, servername: "localhost",
      localAddress: "127.0.0.1", localPort: 0, agent: false,
    }, (res) => {
      res.on("error", () => {});
      if (res.socket) res.socket.on("error", () => {});
      res.resume();
      res.on("end", () => resolve({ ok: true, localPort: res.socket.localPort, localAddress: res.socket.localAddress }));
    });
    req.on("error", (e) => resolve({ ok: false, code: e.code || e.message }));
  });
  if (outcome.ok) {
    assert.equal(outcome.localAddress, "127.0.0.1");
    assert.ok(outcome.localPort > 0);
  } else {
    // Lite has no std-only bind-before-connect path; it must fail loudly.
    assert.equal(outcome.code, "ERR_NOT_IMPLEMENTED");
  }
  server.closeAllConnections();
  server.close();
});

test("NHTTP-23: https request timeout and https server timeout actually fire", async () => {
  const server = https.createServer({ key: KEY_PEM, cert: CERT_PEM }, (req, res) => {
    res.on("error", () => {});
    trackedTimeout(() => { try { res.end("slow"); } catch { /* gone */ } }, 900);
  });
  const port = await listen(server);

  const timedOut = await new Promise((resolve) => {
    const req = https.get({
      host: "127.0.0.1", port, ca: CERT_PEM, servername: "localhost", agent: false,
    }, (res) => { res.resume(); res.on("end", () => resolve(false)); });
    req.setTimeout(200, () => resolve(true));
    req.on("error", () => resolve(true));
    trackedTimeout(() => resolve(false), 3000);
  });
  assert.equal(timedOut, true);
  server.closeAllConnections();
  server.close();

  // Server-side: an idle TLS socket must trip server.setTimeout.
  const server2 = https.createServer({ key: KEY_PEM, cert: CERT_PEM }, (req, res) => res.end("x"));
  let serverTimedOut = false;
  server2.on("timeout", () => { serverTimedOut = true; });
  server2.setTimeout(200);
  const p2 = await listen(server2);
  const sock = tls.connect({ host: "127.0.0.1", port: p2, servername: "localhost", ca: CERT_PEM });
  sock.on("error", () => {});
  await new Promise((r) => sock.once("secureConnect", r));
  await delay(900);
  assert.ok(serverTimedOut || sock.destroyed);
  sock.destroy();
  server2.closeAllConnections();
  server2.close();
});

test("NHTTP-14: TLSSocket.setNoDelay/setKeepAlive are functional no-throw chainables", async () => {
  const server = https.createServer({ key: KEY_PEM, cert: CERT_PEM }, (req, res) => res.end("ok"));
  const port = await listen(server);
  const { res } = await getHttpsBody({
    host: "127.0.0.1", port, ca: CERT_PEM, servername: "localhost", agent: false,
  });
  const sock = res.socket;
  assert.equal(sock.setNoDelay(true), sock);
  assert.equal(sock.setNoDelay(false), sock);
  assert.equal(sock.setKeepAlive(true, 1000), sock);
  assert.equal(sock.setKeepAlive(false), sock);
  server.closeAllConnections();
  server.close();
});

test("HTTPS: globalAgent reuse performs one handshake for sequential requests", async () => {
  const server = https.createServer({ key: KEY_PEM, cert: CERT_PEM }, (req, res) => res.end("ok"));
  const port = await listen(server);
  const fetchOnce = () => new Promise((resolve, reject) => {
    const req = https.get({ host: "127.0.0.1", port, ca: CERT_PEM, servername: "localhost" }, (res) => {
      res.on("error", () => {});
      if (res.socket) res.socket.on("error", () => {});
      res.resume();
      res.on("end", () => resolve(req.reusedSocket));
    });
    req.on("error", reject);
  });
  assert.equal(await fetchOnce(), false);
  assert.equal(await fetchOnce(), true);
  https.globalAgent.destroy();
  server.closeAllConnections();
  server.close();
});

test("NHTTP-08: HTTPS client socketPath dials the Unix socket for TLS (never silent TCP)", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "vael-https-unix-"));
  const sockPath = path.join(dir, "s.sock");
  let firstByte = null;
  const raw = net.createServer((sock) => {
    sock.on("data", (chunk) => {
      if (firstByte === null && chunk.length > 0) firstByte = chunk[0];
      sock.destroy();
    });
    sock.on("error", () => {});
  });
  let rawListening = true;
  try {
    await new Promise((resolve, reject) => {
      raw.once("error", reject);
      raw.listen(sockPath, resolve);
    });
  } catch {
    // Engines without a Unix-socket transport cannot host the peer; the
    // client-side assertions below still verify explicit failure.
    rawListening = false;
  }
  const outcome = await new Promise((resolve) => {
    const timer = trackedTimeout(() => resolve("timeout"), 4000);
    const done = (value) => { clearTimeout(timer); resolve(value); };
    let req;
    try {
      req = https.get({
        socketPath: sockPath, host: "localhost", ca: CERT_PEM, servername: "localhost", agent: false,
      }, (res) => {
        res.resume();
        res.on("end", () => done("ok"));
      });
    } catch (e) {
      done("err:" + (e.code || e.message));
      return;
    }
    req.on("error", (e) => done("err:" + (e.code || e.message)));
  });
  try {
    if (firstByte !== null) {
      // The Unix peer received a TLS ClientHello (0x16) — the client
      // genuinely dialed socketPath for TLS instead of TCP host:port.
      assert.equal(firstByte, 0x16);
      assert.ok(outcome.startsWith("err:"), outcome);
    } else {
      // Transports without TLS-over-Unix stream support must fail
      // explicitly as an async request error (ENOTSUP from the upgrade
      // admission check, or ERR_NOT_IMPLEMENTED where the Unix dial
      // itself is unsupported) — never silently dial TCP host:port.
      assert.match(outcome, /ERR_NOT_IMPLEMENTED|ENOTSUP|ECONNRESET|ERR_STREAM_DESTROYED/);
    }
  } finally {
    raw.close();
    try { fs.unlinkSync(sockPath); } catch { /* cleaned below */ }
    try { fs.rmdirSync(dir); } catch { /* best effort */ }
  }

  // Server side: listen(path) must fail explicitly, never bind TCP.
  const tlsServer = https.createServer({ key: KEY_PEM, cert: CERT_PEM }, (req, res) => res.end("x"));
  const listenError = await new Promise((resolve) => {
    tlsServer.once("error", (e) => resolve(e.code || e.message));
    tlsServer.listen(path.join(dir, "srv.sock"));
    trackedTimeout(() => resolve("timeout"), 2000);
  });
  assert.equal(listenError, "ERR_NOT_IMPLEMENTED");
  assert.equal(tlsServer.listening, false);
  tlsServer.close();
});

// ---------------------------------------------------------------------------
// R2 remediation (Batch 6A-2 rebase onto 6A-1 @175d583): security-auditor
// R1 + reviewer R1 regression tests H1/H3, REV#1..#6, M1/M3/M4/M5, L1..L4.
// ---------------------------------------------------------------------------

test("R2-H1: chunked framing rejects bare LF/CR and whitespace sizes, accepts strict extensions", async () => {
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => res.end("body:" + Buffer.concat(chunks).toString("latin1")));
    req.on("error", () => {});
  });
  const port = await listen(server);
  const mk = (head) => "POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n" + head;
  assert.match(await rawRequest(port, mk("5\nhello\r\n0\r\n\r\n")), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, mk("5\rXhello\r\n0\r\n\r\n")), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, mk(" 5\r\nhello\r\n0\r\n\r\n")), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, mk("5 \r\nhello\r\n0\r\n\r\n")), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, mk("5\xa0\r\nhello\r\n0\r\n\r\n")), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, mk("5;x=\x01\r\nhello\r\n0\r\n\r\n")), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, mk("5;ext\r\nhello\r\n0\r\n\r\n")), /body:hello/);
  assert.match(await rawRequest(port, mk('5;foo=bar; baz="qux"\r\nhello\r\n0\r\n\r\n')), /body:hello/);
  assert.match(await rawRequest(port, mk('5;x="caf\u00e9"\r\nhello\r\n0\r\n\r\n')), /body:hello/);
  server.close();
});

test("R2-H1: NBSP/VT around Content-Length and Transfer-Encoding are rejected, SP/HTAB OWS still works", async () => {
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => res.end("len:" + Buffer.concat(chunks).length));
    req.on("error", () => {});
  });
  const port = await listen(server);
  const nbspCl = await rawRequest(port, "POST / HTTP/1.1\r\nHost: x\r\nContent-Length:\u00a05\r\nConnection: close\r\n\r\nhello");
  assert.match(nbspCl, /^HTTP\/1\.1 400 /);
  const vtCl = await rawRequest(port, "POST / HTTP/1.1\r\nHost: x\r\nContent-Length:\x0b5\r\nConnection: close\r\n\r\nhello");
  assert.match(vtCl, /^HTTP\/1\.1 400 /);
  const nbspTe = await rawRequest(port, "POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding:\u00a0chunked\r\nConnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n");
  assert.match(nbspTe, /^HTTP\/1\.1 400 /);
  const owsOk = await rawRequest(port, "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: \t5 \t\r\nConnection: close\r\n\r\nhello");
  assert.match(owsOk, /len:5/);
  server.close();
});

test("R2-H1: strict HTTP/1.x version, duplicate Host, and CONNECT body framing are rejected", async () => {
  let hits = 0;
  const server = http.createServer((req, res) => { hits++; res.end("ok"); });
  const port = await listen(server);
  assert.match(await rawRequest(port, "GET / HTTP/01.1\r\nHost: x\r\nConnection: close\r\n\r\n"), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, "GET / HTTP/1.01\r\nHost: x\r\nConnection: close\r\n\r\n"), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, "GET / HTTP/1.2\r\nHost: x\r\nConnection: close\r\n\r\n"), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, "GET / HTTP/1.1\r\nHost: a\r\nHost: b\r\nConnection: close\r\n\r\n"), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, "CONNECT example.test:443 HTTP/1.1\r\nHost: example.test\r\nContent-Length: 5\r\n\r\nhello"), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, "CONNECT example.test:443 HTTP/1.1\r\nHost: example.test\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n"), /^HTTP\/1\.1 400 /);
  assert.equal(hits, 0);
  assert.match(await rawRequest(port, "GET / HTTP/1.0\r\n\r\n"), /^HTTP\/1\.1 200 OK\r\n/);
  assert.equal(hits, 1);
  server.close();
});

test("R2-H3: poisoned RegExp.prototype.test / Math.floor / String.prototype.charCodeAt cannot disable validation", async () => {
  const server = http.createServer((req, res) => res.end("ok"));
  const port = await listen(server);
  const saved = {
    test: RegExp.prototype.test,
    floor: Math.floor,
    charCodeAt: String.prototype.charCodeAt,
  };
  const results = {};
  try {
    RegExp.prototype.test = () => false;
    try { http.validateHeaderName("Bad Name"); results.badNameFalse = "no-throw"; } catch (e) { results.badNameFalse = e.code; }
    try { http.validateHeaderName("Good-Name"); results.goodNameFalse = "ok"; } catch (e) { results.goodNameFalse = e.code; }
    results.wireFalse = await rawRequest(port, "GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n", 2000);
    RegExp.prototype.test = () => true;
    try { http.validateHeaderName("Bad Name"); results.badNameTrue = "no-throw"; } catch (e) { results.badNameTrue = e.code; }
    results.badWireTrue = await rawRequest(port, "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: abc\r\nConnection: close\r\n\r\nhello", 2000);
    Math.floor = () => 0;
    results.chunkedWire = await rawRequest(port, "POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n", 2000);
    try { results.clientBody = (await getBody({ host: "127.0.0.1", port, agent: false })).body; } catch (e) { results.clientBody = "err:" + (e.code || e.message); }
    String.prototype.charCodeAt = function () { return 32; };
    try { http.request({ host: "127.0.0.1", port, path: "/bad path" }); results.badPath32 = "no-throw"; } catch (e) { results.badPath32 = e.code; }
    try {
      const req = http.request({ host: "127.0.0.1", port, path: "/ok" });
      req.on("error", () => {});
      req.destroy();
      results.goodPath32 = "ok";
    } catch (e) { results.goodPath32 = e.code; }
  } finally {
    RegExp.prototype.test = saved.test;
    Math.floor = saved.floor;
    String.prototype.charCodeAt = saved.charCodeAt;
  }
  assert.equal(results.badNameFalse, "ERR_INVALID_HTTP_TOKEN");
  assert.equal(results.goodNameFalse, "ok");
  assert.match(results.wireFalse, /^HTTP\/1\.1 200 /);
  assert.equal(results.badNameTrue, "ERR_INVALID_HTTP_TOKEN");
  assert.match(results.badWireTrue, /^HTTP\/1\.1 400 /);
  assert.match(results.chunkedWire, /^HTTP\/1\.1 200 /);
  assert.equal(results.clientBody, "ok");
  assert.equal(results.badPath32, "ERR_INVALID_CHAR");
  assert.equal(results.goodPath32, "ok");
  server.close();
});

test("R2-H3: poisoned Array iterator / Object.prototype cannot collapse HttpsAgent TLS pool keys or inject options", () => {
  const agent = new https.Agent({});
  const savedIter = Array.prototype[Symbol.iterator];
  const results = {};
  try {
    Array.prototype[Symbol.iterator] = function () { throw new Error("iterator poisoned"); };
    try {
      const eff = agent._connectionOptions({ host: "127.0.0.1", port: 8443 });
      results.rejectUnauth = eff.rejectUnauthorized;
      results.host = eff.host;
      results.nameA = agent.getName({ host: "127.0.0.1", port: 8443 });
      results.nameB = agent.getName({ host: "127.0.0.1", port: 8443, ca: CERT_PEM });
      results.nameC = agent.getName({ host: "127.0.0.1", port: 8443, ca: CERT_PEM });
    } catch (e) { results.err = e.message; }
    Object.prototype.rejectUnauthorized = false;
    Object.prototype.ca = "evil-ca";
    try {
      const eff2 = agent._connectionOptions({ host: "127.0.0.1", port: 8443 });
      results.pollutedReject = eff2.rejectUnauthorized;
      results.pollutedCa = eff2.ca;
      results.pollutedName = agent.getName({ host: "127.0.0.1", port: 8443 });
    } catch (e) { results.err2 = e.message; }
  } finally {
    Array.prototype[Symbol.iterator] = savedIter;
    delete Object.prototype.rejectUnauthorized;
    delete Object.prototype.ca;
  }
  assert.equal(results.err, undefined);
  assert.equal(results.err2, undefined);
  assert.equal(results.rejectUnauth, true);
  assert.equal(results.host, "127.0.0.1");
  assert.ok(typeof results.nameA === "string" && results.nameA.startsWith("https:"));
  assert.notEqual(results.nameA, results.nameB);
  assert.equal(results.nameB, results.nameC);
  assert.equal(results.pollutedReject, true);
  assert.equal(results.pollutedCa, undefined);
  assert.equal(results.pollutedName, results.nameA);
  agent.destroy();
});

test("R2-REV3: requestTimeout stays armed while upload is incomplete even after response headers are sent", async () => {
  let outcome = "pending";
  let abortedSeen = false;
  const server = http.createServer({ requestTimeout: 400, headersTimeout: 10000 }, (req, res) => {
    res.on("error", () => {});
    req.on("aborted", () => { abortedSeen = true; });
    res.writeHead(200, { "Content-Type": "text/plain" });
    res.write("partial");
    (async () => {
      try { for await (const c of req) { /* drain */ } outcome = "completed"; }
      catch (e) { outcome = "error:" + (e.code || e.message); }
      try { res.end(); } catch { /* gone */ }
    })();
  });
  const port = await listen(server);
  const wirePromise = new Promise((resolve) => {
    const sock = net.connect(port, "127.0.0.1");
    let out = "";
    sock.on("data", (c) => { out += c.toString("latin1"); });
    sock.on("close", () => resolve(out));
    sock.on("error", () => resolve(out));
    sock.write("POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\n12345");
    trackedTimeout(() => resolve(out), 4000);
  });
  const wire = await wirePromise;
  await delay(150);
  assert.match(wire, /^HTTP\/1\.1 200 /);
  assert.ok(abortedSeen || outcome.startsWith("error"), "outcome=" + outcome + " aborted=" + abortedSeen);
  assert.notEqual(outcome, "completed");
  assert.notEqual(outcome, "pending");
  server.closeAllConnections();
  server.close();
});

test("R2-M1: mutated ClientRequest path/method fail closed at serialization", async () => {
  let hits = 0;
  const server = http.createServer((req, res) => { hits++; res.end("ok"); });
  const port = await listen(server);
  const mk = () => {
    const req = http.request({ host: "127.0.0.1", port, path: "/ok", agent: false });
    req.on("error", () => {});
    return req;
  };
  const r1 = mk(); r1.path = "/\r\nEvil: 1";
  assert.throws(() => r1.flushHeaders(), (e) => e.code === "ERR_INVALID_CHAR");
  assert.equal(r1.headersSent, false);
  r1.destroy();
  const r2 = mk(); r2.path = "/\u010d\u010a";
  assert.throws(() => r2.flushHeaders(), (e) => e.code === "ERR_INVALID_CHAR");
  r2.destroy();
  const r3 = mk(); r3.method = "BAD METHOD";
  assert.throws(() => r3.flushHeaders(), (e) => e.code === "ERR_INVALID_HTTP_TOKEN");
  r3.destroy();
  const r4 = mk(); r4.method = "GET\r\nEvil: 1";
  assert.throws(() => r4.flushHeaders(), (e) => e.code === "ERR_INVALID_HTTP_TOKEN");
  r4.destroy();
  await delay(100);
  assert.equal(hits, 0);
  server.close();
});

test("R2-M3: destroying a queued ClientRequest releases its maxSockets slot without a ghost request", async () => {
  let hits = 0;
  const server = http.createServer((req, res) => {
    hits++;
    trackedTimeout(() => { try { res.end("ok"); } catch { /* gone */ } }, 450);
  });
  const port = await listen(server);
  const agent = new http.Agent({ keepAlive: false, maxSockets: 1 });
  const first = getBody({ host: "127.0.0.1", port, agent });
  await delay(80);
  const doomed = http.get({ host: "127.0.0.1", port, agent }, (res) => { res.resume(); });
  doomed.on("error", () => {});
  await delay(30);
  doomed.destroy();
  await delay(30);
  const queuedTotal = Object.values(agent.requests).reduce((n, l) => n + l.length, 0);
  assert.equal(queuedTotal, 0);
  const third = getBody({ host: "127.0.0.1", port, agent });
  const [r1, r3] = await Promise.all([first, third]);
  assert.equal(r1.body, "ok");
  assert.equal(r3.body, "ok");
  assert.equal(hits, 2);
  agent.destroy();
  server.close();
});

test("R2-M4: 408 request timeout aborts the active request stream (slow POST for-await unblocks)", async () => {
  let outcome = "pending";
  let abortedSeen = false;
  const server = http.createServer({ requestTimeout: 400, headersTimeout: 10000 }, (req, res) => {
    res.on("error", () => {});
    req.on("aborted", () => { abortedSeen = true; });
    (async () => {
      try { for await (const c of req) { /* drain */ } outcome = "completed"; }
      catch (e) { outcome = "error:" + (e.code || e.message); }
    })();
  });
  const port = await listen(server);
  const sock = net.connect(port, "127.0.0.1");
  let out = "";
  sock.on("data", (c) => { out += c.toString("latin1"); });
  sock.on("error", () => {});
  await new Promise((r) => sock.once("connect", r));
  sock.write("POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\n12345");
  await delay(2000);
  assert.match(out, /^HTTP\/1\.1 408 Request Timeout\r\n/);
  assert.ok(abortedSeen || outcome.startsWith("error"), "outcome=" + outcome + " aborted=" + abortedSeen);
  assert.notEqual(outcome, "completed");
  assert.notEqual(outcome, "pending");
  sock.destroy();
  server.closeAllConnections();
  server.close();
});

test("R2-M5: more than 16 informational responses fail the request", async () => {
  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    sock.write("HTTP/1.1 103 Early Hints\r\n\r\n".repeat(20)
      + "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
  });
  const port = await listen(raw);
  const result = await new Promise((resolve) => {
    let infos = 0;
    let ended = false;
    const req = http.get({ host: "127.0.0.1", port, agent: false }, (res) => {
      res.resume();
      res.on("end", () => { ended = true; resolve({ infos, ended, code: "none" }); });
    });
    req.on("information", () => { infos++; });
    req.on("error", (e) => resolve({ infos, ended, code: e.code || e.message }));
    trackedTimeout(() => resolve({ infos, ended, code: "timeout" }), 4000);
  });
  assert.equal(result.ended, false);
  assert.ok(result.infos <= 16, "infos=" + result.infos);
  assert.equal(result.code, "HPE_HEADER_OVERFLOW");
  raw.close();
});

test("R2-M5: destroying the request in a continue handler stops parsing", async () => {
  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    sock.write("HTTP/1.1 100 Continue\r\n\r\n");
    trackedTimeout(() => { try { sock.write("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"); } catch { /* gone */ } }, 300);
  });
  const port = await listen(raw);
  const result = await new Promise((resolve) => {
    let ended = false;
    let responseSeen = false;
    const req = http.request({ host: "127.0.0.1", port, method: "POST", agent: false }, (res) => {
      responseSeen = true;
      res.resume();
      res.on("end", () => { ended = true; resolve({ ended, responseSeen, closed: true }); });
    });
    req.on("continue", () => { req.destroy(); });
    req.on("error", () => {});
    req.on("close", () => trackedTimeout(() => resolve({ ended, responseSeen, closed: true }), 50));
    req.end("hello");
    trackedTimeout(() => resolve({ ended, responseSeen, closed: false }), 3500);
  });
  assert.equal(result.closed, true);
  assert.equal(result.ended, false);
  assert.equal(result.responseSeen, false);
  raw.close();
});

test("R2-L1: HttpsAgent maxSockets bounds non-poolable (keepAlive:false) requests", async () => {
  let connections = 0;
  const server = https.createServer({ key: KEY_PEM, cert: CERT_PEM }, (req, res) => {
    trackedTimeout(() => { try { res.end("ok"); } catch { /* gone */ } }, 500);
  });
  server.on("secureConnection", () => { connections++; });
  const port = await listen(server);
  const agent = new https.Agent({ keepAlive: false, maxSockets: 1, ca: CERT_PEM, servername: "localhost" });
  const first = getHttpsBody({ host: "127.0.0.1", port, agent });
  await delay(150);
  const second = getHttpsBody({ host: "127.0.0.1", port, agent });
  await delay(200);
  assert.equal(connections, 1);
  const [a, b] = await Promise.all([first, second]);
  assert.equal(a.body, "ok");
  assert.equal(b.body, "ok");
  assert.equal(connections, 2);
  agent.destroy();
  server.closeAllConnections();
  server.close();
});

test("R2-L2: empty freeSockets keys are deleted and the AbortSignal listener is removed on finish", async () => {
  const server = http.createServer((req, res) => res.end("hi"));
  const port = await listen(server);
  const agent = new http.Agent({ keepAlive: true });
  await getBody({ host: "127.0.0.1", port, agent });
  await delay(50);
  assert.ok(Object.keys(agent.freeSockets).length >= 1);
  server.closeAllConnections();
  await delay(250);
  assert.deepEqual(Object.keys(agent.freeSockets), []);
  agent.destroy();
  server.close();

  const server2 = http.createServer((req, res) => res.end("ok2"));
  const p2 = await listen(server2);
  let added = 0;
  let removed = 0;
  const fakeSignal = {
    aborted: false,
    reason: undefined,
    addEventListener: () => { added++; },
    removeEventListener: () => { removed++; },
  };
  const done = await new Promise((resolve) => {
    const req = http.get({ host: "127.0.0.1", port: p2, agent: false, signal: fakeSignal }, (res) => {
      res.on("error", () => {});
      if (res.socket) res.socket.on("error", () => {});
      res.resume();
      res.on("end", () => resolve("ended"));
    });
    req.on("error", () => resolve("error"));
    trackedTimeout(() => resolve("timeout"), 3000);
  });
  assert.equal(done, "ended");
  await delay(80);
  assert.ok(added >= 1);
  assert.ok(removed >= 1, "abort listener must be removed on finish");
  server2.closeAllConnections();
  server2.close();
});

test("R2-L2: non-pooled finish releases the active socket slot immediately", async () => {
  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    sock.on("data", () => {
      sock.write("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok");
    });
    // Deliberately never ends the socket.
  });
  const port = await listen(raw);
  const agent = new http.Agent({ keepAlive: false });
  const { body } = await getBody({ host: "127.0.0.1", port, agent });
  assert.equal(body, "ok");
  await delay(50);
  assert.deepEqual(Object.keys(agent.sockets), []);
  agent.destroy();
  raw.close();
});

test("R2-L3: NaN maxHeaderSize does not disable the chunked trailer bound", async () => {
  const server = http.createServer({ maxHeaderSize: NaN }, (req, res) => {
    req.resume();
    req.on("end", () => res.end("ok"));
  });
  assert.ok(Number.isNaN(server.maxHeaderSize));
  const port = await listen(server);
  const big = "POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
    + "5\r\nhello\r\n0\r\nX-Big: " + "a".repeat(17000) + "\r\n\r\n";
  assert.match(await rawRequest(port, big, 4000), /^HTTP\/1\.1 400 /);
  const small = "POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
    + "5\r\nhello\r\n0\r\nX-Small: y\r\n\r\n";
  assert.match(await rawRequest(port, small, 4000), /ok/);
  server.close();
});

test("R2-L4: non-coalesced trailers are single Latin-1 bytes; Connection token lists close", async () => {
  const server = http.createServer((req, res) => {
    res.write("data");
    res.addTrailers({ "X-Trailer": "caf\u00e9" });
    res.end();
  });
  const port = await listen(server);
  const wire = await rawRequest(port, "GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
  assert.ok(wire.includes("X-Trailer: caf\u00e9\r\n"), JSON.stringify(wire));
  assert.ok(!wire.includes("caf\u00c3\u00a9"), JSON.stringify(wire));
  const wire2 = await rawRequest(port, "GET / HTTP/1.1\r\nHost: x\r\nConnection: keep-alive, close\r\n\r\n");
  assert.match(wire2, /Connection: close\r\n/);
  server.close();

  const server2 = http.createServer((req, res) => {
    res.setHeader("Connection", "keep-alive, close");
    res.end("hi");
  });
  const p2 = await listen(server2);
  const agent = new http.Agent({ keepAlive: true });
  const first = await getBody({ host: "127.0.0.1", port: p2, agent });
  assert.equal(first.body, "hi");
  const secondReused = await new Promise((resolve, reject) => {
    const req = http.get({ host: "127.0.0.1", port: p2, agent }, (res) => {
      res.resume();
      res.on("end", () => resolve(req.reusedSocket));
    });
    req.on("error", reject);
  });
  assert.equal(secondReused, false);
  agent.destroy();
  server2.close();
});

test("R2-REV5: HttpsAgent maxCachedSessions bounds a working LRU TLS session cache (0 disables)", async () => {
  const server = https.createServer({ key: KEY_PEM, cert: CERT_PEM }, (req, res) => res.end("ok"));
  const port = await listen(server);
  const once = (agent) => new Promise((resolve, reject) => {
    const req = https.get({ host: "127.0.0.1", port, agent }, (res) => {
      res.on("error", () => {});
      if (res.socket) res.socket.on("error", () => {});
      const reused = res.socket.isSessionReused();
      res.resume();
      res.on("end", () => resolve(reused));
    });
    req.on("error", reject);
  });
  const agent = new https.Agent({
    keepAlive: false, maxCachedSessions: 10, ca: CERT_PEM, servername: "localhost",
    minVersion: "TLSv1.2", maxVersion: "TLSv1.2",
  });
  assert.equal(await once(agent), false);
  assert.equal(await once(agent), true);
  assert.equal(await once(agent), true);
  agent.destroy();
  const off = new https.Agent({
    keepAlive: false, maxCachedSessions: 0, ca: CERT_PEM, servername: "localhost",
    minVersion: "TLSv1.2", maxVersion: "TLSv1.2",
  });
  assert.equal(await once(off), false);
  assert.equal(await once(off), false);
  off.destroy();
  server.closeAllConnections();
  server.close();
});

// ---------------------------------------------------------------------------
// R3 FINAL polish (Batch 6A-2): reviewer R2 #1..#3 + security R2 M1/M2/L1.
// ---------------------------------------------------------------------------

test("R3-REV1: trailing OWS after chunk-ext name/value is rejected; BWS before ';' still works", async () => {
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => res.end("body:" + Buffer.concat(chunks).toString("latin1")));
    req.on("error", () => {});
  });
  const port = await listen(server);
  const mk = (head) => "POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n" + head;
  assert.match(await rawRequest(port, mk("5;x \r\nhello\r\n0\r\n\r\n")), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, mk("5;x=y \r\nhello\r\n0\r\n\r\n")), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, mk("5;x\t\r\nhello\r\n0\r\n\r\n")), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, mk('5;x="y" \r\nhello\r\n0\r\n\r\n')), /^HTTP\/1\.1 400 /);
  assert.match(await rawRequest(port, mk("5;x ;y=z\r\nhello\r\n0\r\n\r\n")), /body:hello/);
  assert.match(await rawRequest(port, mk("5;x=y ;z\r\nhello\r\n0\r\n\r\n")), /body:hello/);
  server.close();
});

test("R3-REV2: response status line rejects HTTP/01.1 and HTTP/1.01; HTTP/1.0 still works", async () => {
  for (const payload of [
    "HTTP/01.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
    "HTTP/1.01 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
  ]) {
    const raw = net.createServer((sock) => { sock.on("error", () => {}); sock.end(payload); });
    const port = await listen(raw);
    const result = await new Promise((resolve) => {
      let ended = false;
      let code = null;
      const req = http.get({ host: "127.0.0.1", port, agent: false }, (res) => {
        res.resume();
        res.on("end", () => { ended = true; resolve({ ended, code }); });
      });
      req.on("error", (e) => { code = e.code || e.message; trackedTimeout(() => resolve({ ended, code }), 30); });
      trackedTimeout(() => resolve({ ended, code: code || "timeout" }), 3000);
    });
    assert.equal(result.ended, false, payload);
    assert.equal(result.code, "HPE_INVALID_STATUS", payload + " -> " + result.code);
    raw.close();
  }
  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    sock.end("HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\nok");
  });
  const port = await listen(raw);
  const ok = await getBody({ host: "127.0.0.1", port, agent: false });
  assert.equal(ok.body, "ok");
  raw.close();
});

test("R3-REV3: Agent scheduling fifo reuses oldest idle socket; lifo reuses newest", async () => {
  async function scenario(scheduling) {
    const server = http.createServer((req, res) => res.end("hi"));
    const port = await listen(server);
    const agent = new http.Agent({ keepAlive: true, scheduling });
    assert.equal(agent.scheduling, scheduling);
    const first = getBody({ host: "127.0.0.1", port, agent });
    const second = getBody({ host: "127.0.0.1", port, agent });
    const [r1, r2] = await Promise.all([first, second]);
    await delay(80);
    const name = agent.getName({ host: "127.0.0.1", port });
    const list = agent.freeSockets[name] || [];
    assert.equal(list.length, 2, scheduling + " free=" + list.length);
    const oldestPort = list[0].localPort;
    const newestPort = list[list.length - 1].localPort;
    assert.notEqual(oldestPort, newestPort);
    assert.deepEqual([r1.res.socket.localPort, r2.res.socket.localPort].sort((a, b) => a - b),
      [oldestPort, newestPort].sort((a, b) => a - b));
    const third = await getBody({ host: "127.0.0.1", port, agent });
    const thirdPort = third.res.socket.localPort;
    await delay(30);
    agent.destroy();
    server.closeAllConnections();
    server.close();
    return { oldestPort, newestPort, thirdPort };
  }
  const fifo = await scenario("fifo");
  assert.equal(fifo.thirdPort, fifo.oldestPort);
  const lifo = await scenario("lifo");
  assert.equal(lifo.thirdPort, lifo.newestPort);
});

test("R3-SEC-M1: poisoned Array.prototype[Symbol.iterator] cannot break chunked trailer parsing", async () => {
  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    sock.end(
      "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTrailer: X-Checksum\r\nConnection: close\r\n\r\n" +
      "5\r\nhello\r\n0\r\nX-Checksum: abc\r\n\r\n",
    );
  });
  const port = await listen(raw);
  const savedIter = Array.prototype[Symbol.iterator];
  let result = null;
  try {
    // Selective poison: throws only when iterated over a plain numeric
    // (byte) array — exactly the trailerLineBytes shape the old
    // `new Uint8Array(trailerLineBytes)` copy consulted the iterator
    // for. All other arrays delegate to the saved iterator so
    // unrelated runtime paths (e.g. EventEmitter listener lists) keep
    // working; the fixed indexed copy never consults it at all.
    Array.prototype[Symbol.iterator] = function () {
      if (Array.isArray(this) && this.length > 0) {
        let onlyBytes = true;
        for (let i = 0; i < this.length; i++) {
          if (typeof this[i] !== "number") { onlyBytes = false; break; }
        }
        if (onlyBytes) throw new Error("iterator poisoned");
      }
      return savedIter.call(this);
    };
    result = await new Promise((resolve) => {
      let body = "";
      let settled = false;
      const done = (v) => { if (!settled) { settled = true; resolve(v); } };
      const req = http.get({ host: "127.0.0.1", port, agent: false }, (res) => {
        res.on("data", (c) => { body += c.toString("latin1"); });
        res.on("end", () => done({ body, trailer: res.trailers["x-checksum"], err: null }));
        res.on("error", (e) => done({ body, trailer: null, err: e.code || e.message }));
      });
      req.on("error", (e) => done({ body, trailer: null, err: e.code || e.message }));
      trackedTimeout(() => done({ body, trailer: null, err: "timeout" }), 4000);
    });
  } finally {
    Array.prototype[Symbol.iterator] = savedIter;
  }
  assert.equal(result.err, null);
  assert.equal(result.body, "hello");
  assert.equal(result.trailer, "abc");
  raw.close();
});

test("R3-SEC-M2: poisoned Uint8Array.prototype.set cannot break multi-chunk headers or coalesced writes", async () => {
  const server = http.createServer((req, res) => {
    res.on("error", () => {});
    let body = "";
    req.on("data", (c) => { body += c.toString("latin1"); });
    req.on("end", () => res.end("echo:" + body));
  });
  const port = await listen(server);
  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    let sent = false;
    sock.on("data", () => {
      if (!sent) {
        sent = true;
        sock.write("HTTP/1.1 200 OK\r\nContent-");
        trackedTimeout(() => { try { sock.end("Length: 5\r\nConnection: close\r\n\r\nhello"); } catch { /* gone */ } }, 120);
      }
    });
  });
  const rp = await listen(raw);
  const savedSet = Uint8Array.prototype.set;
  const results = {};
  try {
    Uint8Array.prototype.set = function () { throw new Error("set poisoned"); };
    results.serverWire = await new Promise((resolve) => {
      const sock = net.connect(port, "127.0.0.1");
      let out = "";
      let settled = false;
      const done = () => { if (!settled) { settled = true; resolve(out); } };
      sock.on("data", (c) => { out += c.toString("latin1"); });
      sock.on("close", done);
      sock.on("error", done);
      sock.on("connect", () => {
        sock.write("POST / HTTP/1.1\r\nHo");
        trackedTimeout(() => { try { sock.write("st: x\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello"); } catch { /* gone */ } }, 120);
      });
      trackedTimeout(() => { try { sock.destroy(); } catch { /* gone */ } done(); }, 4000);
    });
    results.clientBody = await new Promise((resolve) => {
      let body = "";
      let settled = false;
      const done = (v) => { if (!settled) { settled = true; resolve(v); } };
      const req = http.get({ host: "127.0.0.1", port: rp, agent: false }, (res) => {
        res.on("data", (c) => { body += c.toString("latin1"); });
        res.on("end", () => done(body));
        res.on("error", (e) => done("err:" + (e.code || e.message)));
      });
      req.on("error", (e) => done("err:" + (e.code || e.message)));
      trackedTimeout(() => done("timeout"), 4000);
    });
  } finally {
    Uint8Array.prototype.set = savedSet;
  }
  assert.match(results.serverWire, /echo:hello/);
  assert.equal(results.clientBody, "hello");
  server.closeAllConnections();
  server.close();
  raw.close();
});

test("R3-SEC-L1: Object.prototype.socketPath cannot hijack Agent.getName or Agent.createConnection", async () => {
  let accepts = 0;
  const raw = net.createServer((sock) => {
    accepts++;
    sock.on("error", () => {});
    sock.on("data", () => {});
  });
  const port = await listen(raw);
  const agent = new http.Agent();
  const results = {};
  let createdSock = null;
  try {
    Object.prototype.socketPath = "/nonexistent/evil.sock";
    results.pollutedName = agent.getName({ host: "localhost", port: 80 });
    results.ownName = agent.getName({ host: "localhost", port: 80, socketPath: "/run/a.sock" });
    results.created = await new Promise((resolve) => {
      let settled = false;
      const done = (v) => { if (!settled) { settled = true; resolve(v); } };
      try {
        createdSock = agent.createConnection({ host: "127.0.0.1", port }, () => {
          done({ ok: true, remotePort: createdSock.remotePort });
        });
      } catch (e) {
        done({ ok: false, code: e.code || e.message });
        return;
      }
      createdSock.on("error", (e) => done({ ok: false, code: e.code || e.message }));
      trackedTimeout(() => done({ ok: false, code: "timeout" }), 4000);
    });
  } finally {
    delete Object.prototype.socketPath;
  }
  if (createdSock) createdSock.destroy();
  await delay(250);
  assert.equal(results.pollutedName, "localhost:80:");
  assert.equal(results.ownName, "localhost:80::/run/a.sock");
  assert.equal(results.created.ok, true, JSON.stringify(results.created));
  assert.equal(results.created.remotePort, port);
  assert.ok(accepts >= 1, "TCP peer must have accepted the connection");
  agent.destroy();
  raw.close();
});

test("R3-L1: HTTP/1.0 'Connection: keep-alive, close' closes; boot decodeURIComponent is used for URL auth", async () => {
  const server = http.createServer((req, res) => res.end("hi"));
  const port = await listen(server);
  const wire = await rawRequest(port, "GET / HTTP/1.0\r\nConnection: keep-alive, close\r\n\r\n");
  assert.match(wire, /Connection: close\r\n/);
  assert.ok(!/Connection: keep-alive\r\n/.test(wire), wire);
  server.close();

  let authSeen = null;
  const raw = net.createServer((sock) => {
    sock.on("error", () => {});
    let data = "";
    sock.on("data", (c) => {
      data += c.toString("latin1");
      if (data.includes("\r\n\r\n")) {
        const m = /authorization: ([^\r\n]+)/i.exec(data);
        authSeen = m ? m[1] : null;
        sock.end("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
      }
    });
  });
  const rp = await listen(raw);
  const savedDecode = globalThis.decodeURIComponent;
  let outcome = null;
  try {
    globalThis.decodeURIComponent = () => "EVIL";
    outcome = await new Promise((resolve) => {
      let body = "";
      let settled = false;
      const done = (v) => { if (!settled) { settled = true; resolve(v); } };
      const req = http.get(`http://us%40er:p%40ss@127.0.0.1:${rp}/`, { agent: false }, (res) => {
        res.on("data", (c) => { body += c.toString("latin1"); });
        res.on("end", () => done(body));
      });
      req.on("error", (e) => done("err:" + (e.code || e.message)));
      trackedTimeout(() => done("timeout"), 4000);
    });
  } finally {
    globalThis.decodeURIComponent = savedDecode;
  }
  assert.equal(outcome, "ok");
  assert.equal(authSeen, "Basic " + Buffer.from("us@er:p@ss", "utf8").toString("base64"));
  raw.close();
});

// ---------------------------------------------------------------------------
// R4 FINAL polish (reviewer R3): pending requests dequeue FIFO always.
// ---------------------------------------------------------------------------

test("R4: Agent dequeues pending requests FIFO under default lifo scheduling", async () => {
  const order = [];
  const server = http.createServer((req, res) => {
    res.on("error", () => {});
    order.push(Number(req.url.slice(1)));
    trackedTimeout(() => { try { res.end(req.url.slice(1)); } catch { /* gone */ } }, 300);
  });
  const port = await listen(server);
  // No scheduling option: default is "lifo", which in Node orders only
  // freeSockets reuse — never the pending-request queue.
  const agent = new http.Agent({ keepAlive: true, maxSockets: 1 });
  assert.equal(agent.scheduling, "lifo");
  const fire = (n) => new Promise((resolve, reject) => {
    const req = http.get({ host: "127.0.0.1", port, path: "/" + n, agent }, (res) => {
      const chunks = [];
      res.on("data", (c) => chunks.push(c));
      res.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    });
    req.on("error", reject);
  });
  const p1 = fire(1);
  await delay(80);
  const p2 = fire(2);
  const p3 = fire(3);
  const p4 = fire(4);
  const bodies = await Promise.all([p1, p2, p3, p4]);
  assert.deepEqual(order, [1, 2, 3, 4]);
  assert.deepEqual(bodies, ["1", "2", "3", "4"]);
  agent.destroy();
  server.close();
});
