// Audit Batch 6A-1 regression suite for node:net (NNET-01..22) and
// node:tls (NTLS-01..38). Runs on both vjs and vjs-lite; platform-specific
// cases (Unix sockets, /proc fd counts, IPv6 loopback) skip gracefully.
import test from "vael:test";
import assert from "vael:assert";
import net from "node:net";
import tls from "node:tls";
import process from "node:process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { once } from "node:events";
import { Buffer } from "node:buffer";
import http2 from "node:http2";
import https from "node:https";
import { Writable } from "node:stream";
import { setTimeout as delay } from "node:timers/promises";

const CERT = `-----BEGIN CERTIFICATE-----
MIIDWzCCAkOgAwIBAgIUW14NASbzpyEVbUPspjVUrg2ssNcwDQYJKoZIhvcNAQEL
BQAwFDESMBAGA1UEAwwJbG9jYWxob3N0MB4XDTI2MTIxODE5NTYzNloXDTM2MTIx
NTE5NTYzNlowFDESMBAGA1UEAwwJbG9jYWxob3N0MIIBIjANBgkqhkiG9w0BAQEF
AAOCAQ8AMIIBCgKCAQEA4uJHXPlIFTyJOmqnaSgY18C2bI6RkdVZI/9acDhOKgD+
6zHU0SAvpNyfimh/42CwFVX9NjashjARNz2ieN//NDB9q7eT2/xSKyy3tkZAhvRc
8QvWxR2s94wV5fx+wgnoUDJNJovvX7GNRiGqECLXjIGrKbAKRVzaHVoKSPvnAsFc
jENWFGGw8yUHf5csuVK58t6bCYJiJ3QEms9P0bV0CD3v82IlVSgy1jg399ClmY0r
TF6ZeadAocYH6fSo1GQx8QcdGOc18h/pJAaIkTZq9reAbZaCFSmjRzXRDTyLiqgX
gKlwEyI+tm4Wqyonj+eOdbsBBjxYNbol2zs/shtq8QIDAQABo4GkMIGhMB0GA1Ud
DgQWBBSruPD820LsUVpT9mGn+MYkOLgdUTAMBgNVHRMBAf8EAjAAMA4GA1UdDwEB
/wQEAwIFoDAdBgNVHSUEFjAUBggrBgEFBQcDAQYIKwYBBQUHAwIwQwYDVR0RBDww
OoIJbG9jYWxob3N0hwR/AAABgRBjb3B5QGV4YW1wbGUuY29thhVodHRwczovL2V4
YW1wbGUuY29tL3gwDQYJKoZIhvcNAQELBQADggEBAMSDY+56Q7fbNXCvBbYhQ4S0
yxW2DZpAqcfBBbgMDPN9yCd9AUEt0X0bWB7GeUESmaqGdPv6nXhFuhBDJteDOoan
ooNs+Xe9/wq7/RXIoJsmDfFgvBMFUABi2CqwQkQ9qeNuZbSm+0Pj1xs7xht2OdCF
3tjIhe1OJdSGsnFRAAvBQ3Bb9ii68lf/YKZgSHJEcIwu2UIM0Y67kr9JpfafwJti
B5RYi8mQSZNlYo0kwB2+bUP8QG2tl2/1Whaq6/ayMJ+SHYN43r+w6zOHE9ss3gar
b/MuwSYS1DgyI6O931V31/tBfc+u1KIHNQFuMWIzupvyqd4uzh/DBcWHCMPV1XA=
-----END CERTIFICATE-----`;
const KEY = `-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQDi4kdc+UgVPIk6
aqdpKBjXwLZsjpGR1Vkj/1pwOE4qAP7rMdTRIC+k3J+KaH/jYLAVVf02NqyGMBE3
PaJ43/80MH2rt5Pb/FIrLLe2RkCG9FzxC9bFHaz3jBXl/H7CCehQMk0mi+9fsY1G
IaoQIteMgaspsApFXNodWgpI++cCwVyMQ1YUYbDzJQd/lyy5Urny3psJgmIndASa
z0/RtXQIPe/zYiVVKDLWODf30KWZjStMXpl5p0Chxgfp9KjUZDHxBx0Y5zXyH+kk
BoiRNmr2t4BtloIVKaNHNdENPIuKqBeAqXATIj62bharKieP5451uwEGPFg1uiXb
Oz+yG2rxAgMBAAECggEABj6+IgCU18xNdvGc+3GUivpJjzAGsN/hcvKmPrLnEGQM
AEV0LyAynYgq3k6BcCze9exispeDTNOFgsqwFmGMitdHm0abo91Ude6mfSZ+g9R1
uzcVJaJ7Kop1Jxop002eYtg6nEwzZeP7UHYQYj6yRhJi56wqQTXkxVRvVmpUJdTH
Tlh9FfNFAALcmmUcHKxKX0tDw7Z3spia1KGJjJ6MV1omnZqvP/Ejy7e0TRNGnK/O
eDvy+bn+2MH2PxeVcysTKrBo0t8/i/Sgxev9M3arHDVOtKdpeCHasMK14FIlDcNS
gh7DrZzoIEasg28jf//wfL2lYlFhi4nXnroMVm2OoQKBgQD9qQcUpKszKQ8APstg
X0IeDevVdVivlwc9e9Qxp9fCfy69S5PgIBUJGHHS/cMyqEuPrDP0Qj9hfEE6jXo0
xOLxKlSvzmni0L2CRm/xldv0TDZ47LzCXH0H2tFKKD14+TPrRh9kNuGse026FRho
e8GWcZ94tufv35gjgUV4owNqkQKBgQDk+gYL0fQ/brtyHuAk1EPHi/xVax4QiUTH
KJQnKV1E2FhHNJM6qUon1jys3l5rJsTBrcitwmmXQAMxGY43rUNQcAyMRsfgG8xl
LF2D0lUxhzTO6+W/5Hqk05XiSkYpWWhI3hbgx+uRTyfOcjuVkU4tEMNcZK9v0yoM
jyu9QLBqYQKBgQDrRYWNvhYUg7aoMZYNMw1uNtdQy2CQrHJIsrvjupvCiJhfduQX
c2pPX17jpf8Q00wSXFRr7649yzPtDSAWJa+go/Scg8VuXNIJLS/TUX4Ln0y+6EVD
uOk3Cdwo/h3WQL3JMOcY2laC1nMHb12OO4sY8RZKrst9j1PbSqGW/QvEIQKBgFyi
0mNh06D+GZO37hK4VZubhMDCD229OzgfsKCPWY6KwFw+Zvoqlze6st11MVnEW4HH
3xJ9Pt7UJPZuUl0wGbWnP0xZLm/6jxy3cDXumEzrWHAGe/LAauXYPCFKz0vXQhuI
zlSuTR2CmqYpDPYbzTbqOz9b9KYXFkHygk2UqErBAoGAajRSh7b5p/LUzoPGaKAP
RXfZgeB3llrElsL72muKt2+ApFM1nXYirfz0iFhjp1ng3+7SmlKuM95w+iYIjHWz
vBpdJlLn8fXRgjG/McrisQ0QEt8FtNxGAGt7PzJDPLfIsQpejj5QqnI+qrcjS4IL
hTiPXoj8wXc+E5Z+mdEOsqI=
-----END PRIVATE KEY-----`;
const ENC_KEY = `-----BEGIN ENCRYPTED PRIVATE KEY-----
MIIFNTBfBgkqhkiG9w0BBQ0wUjAxBgkqhkiG9w0BBQwwJAQQocAYIsWdxk+uEhzl
FCAmggICCAAwDAYIKoZIhvcNAgkFADAdBglghkgBZQMEASoEEGjWK58CLn39M2gM
3pLBCRsEggTQvzRBAcgcF6FqO7pJjtm1WESOfrICP9CJNo7JL636SwYkkiwRi4aJ
G+Ld+ZFtz4EnZHdsf/VJ6BszqeMelPfz2DI0gSmnmEn+dakmGstMKi1KPI/lAygk
cUxOSXmjvUgY+YtUu9MHNmjus8SMqt+0Mx+LjhgGDQPLdvwv3ecdnVf4/+75y5dM
XxlrhBXVwylGPwOfXn19B/BT9CXgP1JjYUgP7bZPmrI312QYO33GuFvZDPS1H4CK
UPwG9qn9obtcjRekOAt4Dj1fsPIeWBiVCK/P/Zmd97ifWtAfGSEETJWZ4nZtk4+t
YzS3aF03w/BcYofxsmBvDqNLgpu9+gPb1W3FmPFTAuYDQqVv028Q7ctfz9Tnttt4
iN0vSwxZWJ+BkUaXme8RbjDJweMdyJhqMXgAPujTg5KaKH+pyMS1S2ddh5i+1hWm
307BIs9BxscwHONSyo58F+YOgPXE9msG0R01/TnS3q1mxTS6UL4IrLYGPsgYgM62
FPfGarsmAEUCKaYFnHulh5Hxw9xwdgdPnr6qG1BnTUOs1G2vPUHIJUEgXSvZ0/8m
YyNTZtTqi6eRUmwaMJFCY4Lw69lcm/uAUa2/ne2LoLFBWQ9TEqbuYepNgSDcbh/j
FjDzSe1vtcVn8zCo0Lqgklekos0M4JPMHL0QczR4juYEkuaji7ZB4iVZ8zBPEs/c
qiklfH0knMXMqJOXV5AC5tMmci25/fCH+OKAr+pb9pQPg52qVLY40i/3JoHrALUJ
oZsm1UOgXUjkCVuC9AShczn8v0vQaMOgl6nVv3I6U1dT4ByL7ENjVRw7dadWS6BK
N+ChdFGD/8aDX1/Y80Hf2qtUi6GgV/UV36uKhH5nvIbmkOXzMlV/gAWF3zXW2KBR
r0KBlRX0yg5p7dGlr1Plybn/qWr9qTQbkED54h/RpYCR/6UNjn16eUea7ezc7jh/
hvaSNRO88iidBowu6N2CNQR4NCSCmzuiw2OJ5+b6QVTIwtw/yAle7wDuyQ2EYj56
QAZb2SF1sp4SESiYsuBg4+vjlUyfS96YIl1HUeIPrp2x9YLWdRfTAyDfRLnyj/lR
PoAQWJZOX8kTfMIAhBjImVkv/AAzzMOf6b30sJi/gJdB0zWKBJt5c7IcDJfjN4u6
J5KQW6IaRZdrfsOM/svxIQkSd0xvg9A06OFh3YBeKNrPyEOYZd8APCBlTDIs3isZ
M0aPwDq/cEejuusJAo9Qa/2kDkEsHLcMGiCctAwUaQSu0+3f8DYWksaglHbxBELY
9nbPnEp0zvQJLePQvRTwgys6nqwte5Y+yDxLhklncySDEmNQOUE/4O9gkp50TVvR
2gpOspS74vBYFc+swtNMTt7hZ3Bs1TGQZEkzfz55Br1eskarGvlVkMk4oAyU2lRZ
Sb6z40xh6o9SLVqeSXHoyKLgKoBU8hz8Slk9q54seD0P3Z+WRchcbCU9ZV+YYEsz
lvGjwaNJYzHMPiYoiV6soaZ+HmTHP+OZFRRzFXalZROMcdMuE5SYZcRvAZ4ruBfW
MhNnBemNWctz98yrftQnoYWC3++KLWqgVZMZreCoXvicuPuRzGfCSCLCpH20G/rk
2YRIqePfG9EiKT7m98h1SB4h6mmotVMdpbzfLJbATSuVy/GHDTbANN4=
-----END ENCRYPTED PRIVATE KEY-----`;
const LEGACY_ENC_KEY = `-----BEGIN RSA PRIVATE KEY-----
Proc-Type: 4,ENCRYPTED
DEK-Info: AES-256-CBC,0D489D21DA6075C5196ECEA4CC95951B

U97XmLTYfPO8lU3yzQcFbYccv0VtnBaepflRI0hcQAR5ff26JqqGUCQYQFJiXd9O
DfEhStgjjGE7Xq86NOQW/SrtcErzTLT57Sf93N+Xs6jx8bfXQ18CJJReNmdWrFow
9ZPmpw8dVSgwmCsmyCv9H/tZnyo76Dbv5+HCknA29kLqXnWgKoPa7YQ/if6N0BjP
32PaSNHmwM57TqQZJvyggFXfrKn/F6gIT0VgL0kyk5Fb1J8OBbu9wbetycat/Spd
MKONQ6L33S7V1UdSW1+cSnG0zds70DrRhf9CcXj0C4oumAmYkfdaZVk4ooVtmvlE
6/cBZ69p69YO340a3XbRrPn4MUT+UvHPB5oEijnynLbUVF0/uzG4Hdr8iPuQ4A8d
dDr94oIgjkMneJh3ZuKW9KpFbbgWVvnx+OF4ZuVnIwO5Vz3Lis5HBbB+NkuEbQCG
DESpOa0IegkQi25LLGrQuaE8a4nNQsCHlIZM3oH7atQPceadxvYpSyKJr+xyhFoj
LNMYVzWEO0hpD5yUYQt8TAmN6ZxMqHW5firdxvQNF1yDj+uyNMq9eiMgUEaKkfSL
lIT/0ZdyVC1bheF+sp0jTw/4Nbj5HxlyCNj4Gt4waoFhkKqVB3+buXhTlmFnYnnx
kd7ZNtRDGWPmZ4C7+BVume8eqPvE4BC3vaMsViWQxXjgToNh50dLU/KAWQ1Dj5HX
HlZOg9B2QSQkbjNxubZwnV2cMLPt/77JvwIpQqq8LI05X4FXv53b5PjG+5/1/fMB
YpJluvPaTzx3plixMcQILE99JtyezU+A6W7s5BRyC+L6xCxY6Nlo+fCQ8GhwS4QO
HbIcptsA05K7VCCsxCdQ+9SGNLe8rBwkjXTXxEdPikw117VkHVFcHBWQz7A0wLcy
gYeC+F+6lN89+SFgXAQ9iCOT0tvzkLOgvwtm3NsMpsolye3h9MlvWNzkO9vlbAlU
ZrGRsa9UbAQgnANkaasRiKaCAunc2P6uNlfesq2RkV5m06vUfihLP5OsT2GnvsKL
VurYptoty+B+WqjyNXxtBeBmxeLIxA+qZffw4yWn7/rtKvfxr6W4g4UZ7bvQ67XU
rWvjRRs5V5IrF4Z01ToqpNRRJ3gHdNb2yQBL6KyiCeJELLtQGKtDD0LzEzIpk8wG
C0t6HRueX1kwrjVss2vmBeGtCdynBDYGpJn94A4zf9YRly/8ysgRiT8O9kvpjiYx
CBf0/ZVhzMyip8BzUXC9dRfZUy0PTLQOVcSrRYbujyzwVBSmu62yJm8CVcfdqUht
WZckX72JfDOp/pdvqKLXIoqKjIepBsxFG92NRVwbauAKZoIOAih0JrjYG5kV+tL/
yeSz24kvLdjZw1wIprszVggFgDmaHr+/XvoW3rM5LFZ2qm+Nj6lXqOJVGZM0vlRs
xq7wXyQI7w6vgs8GfKSaJRQMndQSTQ6B2IF13snlmKciLkNp1t1CrU6UJgO6eEh/
3R1Lp05HPqiVHjVHdTF8CkU7en2mMe/MI5erGnZ43oL3PUt9un4E8z/iGPxQUdmf
hGiVodqBMgtyzXkkzFZlEfgS5NjgMLbsEJgovS1QexsMIumT9enWAylCMYYh9fmJ
-----END RSA PRIVATE KEY-----`;
const PASSPHRASE = "testpass";
const IS_WINDOWS = process.platform === "win32";

const EXPECTED_TEARDOWN_CODES = new Set([
    "ECONNRESET", "EPIPE", "ERR_STREAM_DESTROYED", "ECONNABORTED", "ECANCELED", "EOF",
]);
function ignoreTeardownError(sock) {
    sock.on("error", (err) => {
        const code = err && typeof err === "object" ? err.code : undefined;
        if (!EXPECTED_TEARDOWN_CODES.has(code)) {
            throw err;
        }
    });
}

function listen(server, ...args) {
    return new Promise((resolve, reject) => {
        server.once("error", reject);
        server.listen(...args, () => {
            server.removeListener("error", reject);
            resolve(server);
        });
    });
}

function throwsCode(fn, code) {
    try {
        fn();
    } catch (err) {
        assert.strictEquals(err && err.code, code, `expected ${code}, got ${err && err.code}: ${err && err.message}`);
        return err;
    }
    assert.fail(`expected function to throw ${code}`);
}

function closeServer(server) {
    return new Promise((resolve) => {
        try {
            server.close(() => resolve());
        } catch {
            resolve();
        }
    });
}

async function withTlsPair(clientOpts, serverOpts, fn) {
    let serverSocket = null;
    const server = tls.createServer({ cert: CERT, key: KEY, ...serverOpts }, (socket) => {
        socket.on("error", () => {});
        serverSocket = socket;
    });
    await listen(server, 0, "127.0.0.1");
    const client = tls.connect({
        host: "127.0.0.1",
        port: server.address().port,
        ca: CERT,
        servername: "localhost",
        ...clientOpts,
    });
    client.on("error", () => {});
    try {
        await once(client, "secureConnect");
        for (let i = 0; i < 40 && !serverSocket; i++) await delay(25);
        return await fn(client, serverSocket, server);
    } finally {
        client.destroy();
        if (serverSocket) serverSocket.destroy();
        await closeServer(server);
    }
}

test("NNET-02 socket/server asyncDispose, destroySoon, resetAndDestroy exist and work", async () => {
    assert.strictEquals(typeof net.Socket.prototype.resetAndDestroy, "function");
    assert.strictEquals(typeof net.Socket.prototype.destroySoon, "function");
    assert.strictEquals(typeof net.Server.prototype[Symbol.asyncDispose], "function");
    assert.strictEquals(typeof net.Socket.prototype[Symbol.asyncDispose], "function");
    assert.strictEquals(typeof new net.Socket().bufferSize, "number");
    assert.strictEquals(new net.Server().connections, undefined);

    const server = net.createServer((sock) => { sock.on("error", () => {}); sock.on("data", (d) => sock.write(d)); });
    await listen(server, 0, "127.0.0.1");
    const client = net.connect(server.address().port, "127.0.0.1");
    await once(client, "connect");
    const echo = once(client, "data");
    client.write("ping");
    assert.strictEquals((await echo)[0].toString(), "ping");
    client.destroySoon();
    await once(client, "close");
    assert.strictEquals(client.destroyed, true);

    const client2 = net.connect(server.address().port, "127.0.0.1");
    await once(client2, "connect");
    const closed2 = once(client2, "close");
    client2.resetAndDestroy();
    await closed2;
    assert.strictEquals(client2.destroyed, true);

    await server[Symbol.asyncDispose]();
    assert.strictEquals(server.listening, false);
    assert.strictEquals(server.address(), null);
});

test("NNET-04/NTLS-03 native handles cannot be forged from options", async () => {
    const server = net.createServer((sock) => { sock.on("error", () => {}); sock.on("data", (d) => sock.write(d)); });
    await listen(server, 0, "127.0.0.1");
    const victim = net.connect(server.address().port, "127.0.0.1");
    await once(victim, "connect");
    const forged = new net.Socket({ _socketId: 1 });
    assert.strictEquals(forged.localAddress, undefined);
    forged.destroy();
    assert.strictEquals(victim.destroyed, false);
    assert.strictEquals(JSON.stringify(victim).includes("_socketId"), false);
    const echo = once(victim, "data");
    victim.write("still-alive");
    assert.strictEquals((await echo)[0].toString(), "still-alive");
    victim.destroy();
    await closeServer(server);

    await withTlsPair({}, {}, async (client) => {
        const forgedTls = new tls.TLSSocket({ _tlsId: 1 });
        assert.strictEquals(Object.keys(forgedTls.getPeerCertificate()).length, 0);
        forgedTls.destroy();
        assert.strictEquals(client.destroyed, false);
        assert.strictEquals(JSON.stringify(client).includes("_tlsId"), false);
    });
});

test("NNET-06/21 + NTLS-33 listen/connect guards and never-listened close", async () => {
    const server = net.createServer();
    await listen(server, 0, "127.0.0.1");
    throwsCode(() => server.listen(0, "127.0.0.1"), "ERR_SERVER_ALREADY_LISTEN");
    await closeServer(server);

    const never = net.createServer();
    let neverClosed = false;
    never.on("close", () => { neverClosed = true; });
    const neverErr = await new Promise((resolve) => never.close((err) => resolve(err)));
    assert.strictEquals(neverErr && neverErr.code, "ERR_SERVER_NOT_RUNNING");
    assert.strictEquals(neverClosed, true);

    const tlsNever = tls.createServer({ cert: CERT, key: KEY });
    const tlsErr = await new Promise((resolve) => tlsNever.close((err) => resolve(err)));
    assert.strictEquals(tlsErr && tlsErr.code, "ERR_SERVER_NOT_RUNNING");

    const pending = new net.Socket();
    pending.connect({ port: 9, host: "10.255.255.1" });
    throwsCode(
        () => pending.connect({ port: 9, host: "10.255.255.1" }),
        "ERR_SOCKET_ALREADY_CONNECTED",
    );
    pending.on("error", () => {});
    pending.destroy();
});

test("NNET-01 pending dials are capped and destroy() cancels them", async () => {
    const countFds = () => {
        try {
            return fs.readdirSync("/proc/self/fd").length;
        } catch {
            return -1;
        }
    };
    const before = countFds();
    const sockets = [];
    for (let i = 0; i < 700; i++) {
        const sock = net.connect({ port: 9, host: "10.255.255.1" });
        sock.on("error", () => {});
        sockets.push(sock);
    }
    await delay(150);
    for (const sock of sockets) sock.destroy();
    await delay(100);
    for (const sock of sockets) sock.destroy();
    const after = countFds();
    if (before >= 0 && after >= 0) {
        assert.ok(after <= before + 96, `fd count grew from ${before} to ${after} after destroy`);
    }
    const server = net.createServer((sock) => { ignoreTeardownError(sock); sock.end("ok"); });
    await listen(server, 0, "127.0.0.1");
    const probe = net.connect(server.address().port, "127.0.0.1");
    await once(probe, "connect");
    probe.destroy();
    await closeServer(server);
});

test("NNET-05 destroy() settles writes blocked on a non-draining peer", async () => {
    let peerSocket = null;
    const server = net.createServer({ pauseOnConnect: true }, (sock) => {
        // macOS/Windows send a TCP RST when the client is destroyed
        // with unread kernel buffers; without an "error" listener the
        // peer socket's ECONNRESET crashes the whole test runner.
        sock.on("error", () => {});
        peerSocket = sock;
    });
    await listen(server, 0, "127.0.0.1");
    const client = net.connect(server.address().port, "127.0.0.1");
    client.on("error", () => {});
    await once(client, "connect");
    const callbacks = [];
    // Fill the OS buffers until a write is genuinely pending: Windows
    // loopback send buffers are large enough (and Linux autotunes to
    // several MiB) to absorb a fixed pair of 4MiB writes, which would
    // leave nothing pending for destroy() to settle. A chunk that has
    // not completed shortly after being written proves the buffers are
    // full and the write is blocked on the non-draining peer.
    let issued = 0;
    let pendingSeen = false;
    for (let i = 0; i < 256; i++) {
        client.write(Buffer.alloc(1024 * 1024, 0x61), (err) => callbacks.push(err ?? null));
        issued++;
        await delay(20);
        if (callbacks.length < issued) {
            pendingSeen = true;
            break;
        }
    }
    assert.ok(pendingSeen, `writes never blocked after ${issued}MiB (peer not draining)`);
    client.destroy();
    for (let i = 0; i < 40 && callbacks.length < issued; i++) await delay(50);
    assert.strictEquals(callbacks.length, issued, "blocked write callbacks must settle after destroy");
    assert.ok(callbacks.some((err) => err !== null), "blocked writes settle with an error");
    if (peerSocket) peerSocket.destroy();
    await closeServer(server);
});

test("NNET-17 writes queued while connecting settle on destroy", async () => {
    const server = net.createServer((sock) => { ignoreTeardownError(sock); sock.end("ok"); });
    await listen(server, 0, "127.0.0.1");
    const sock = net.connect(server.address().port, "127.0.0.1");
    let callbackErr = "not-called";
    sock.write("hello", (err) => { callbackErr = err ?? null; });
    sock.destroy();
    await delay(30);
    assert.ok(callbackErr && callbackErr.code === "ERR_STREAM_DESTROYED", `got ${callbackErr}`);
    await closeServer(server);
});

test("NNET-09/22 Happy Eyeballs attempt tracking and custom lookup", async () => {
    const server = net.createServer((sock) => { ignoreTeardownError(sock); sock.end("ok"); });
    await listen(server, 0, "127.0.0.1");
    const client = net.connect({ port: server.address().port, host: "localhost" });
    await once(client, "connect");
    const attempted = client.autoSelectFamilyAttemptedAddresses;
    assert.ok(Array.isArray(attempted) && attempted.length > 0, "attempted addresses recorded");
    assert.ok(
        attempted.some((entry) => entry.endsWith(`:${client.remotePort}`)),
        `attempted ${JSON.stringify(attempted)} should include the winner port`,
    );
    client.destroy();

    const viaLookup = net.connect({
        port: server.address().port,
        host: "whatever.invalid",
        lookup: (_host, opts, cb) => {
            assert.strictEquals(typeof opts.all, "boolean");
            cb(null, "127.0.0.1", 4);
        },
    });
    await once(viaLookup, "connect");
    viaLookup.destroy();
    await closeServer(server);
});

test("NNET-10 localAddress binding fails closed when unbindable", async () => {
    const server = net.createServer((sock) => { ignoreTeardownError(sock); sock.end("ok"); });
    await listen(server, 0, "127.0.0.1");
    const port = server.address().port;
    const bad = net.connect({ port, host: "127.0.0.1", localAddress: "192.0.2.77" });
    const badErr = await once(bad, "error").then(([err]) => err, (err) => err);
    assert.strictEquals(badErr && badErr.code, "EADDRNOTAVAIL");
    const good = net.connect({ port, host: "127.0.0.1", localAddress: "127.0.0.1" });
    await once(good, "connect");
    assert.strictEquals(good.localAddress, "127.0.0.1");
    good.destroy();
    await closeServer(server);
});

test("NNET-11 default listen bind", async () => {
    const server = net.createServer((sock) => { ignoreTeardownError(sock); sock.end("ok"); });
    await listen(server, 0);
    const addr = server.address();
    assert.ok(addr && (addr.address === "::" || addr.address === "0.0.0.0"), `unexpected default bind ${JSON.stringify(addr)}`);
    const v4 = net.connect(addr.port, "127.0.0.1");
    await once(v4, "connect");
    v4.destroy();
    await closeServer(server);
});

// R3-REV3: vael:test has no runtime `t.skip` (the test context carries
// only name/signal/diagnostic), so IPv6 availability is probed at module
// load and the ipv6Only case registers via the framework's explicit
// registration-time skip (`test.skip(name, fn, { skip })`) instead of
// silently returning inside the test body.
let ipv6BindErrorCode = null;
try {
    const probe = net.createServer((sock) => { ignoreTeardownError(sock); sock.end("ok"); });
    await listen(probe, { port: 0, host: "::", ipv6Only: true });
    await closeServer(probe);
} catch (err) {
    if (["EADDRNOTAVAIL", "EAFNOSUPPORT", "ENOTSUP"].includes(err && err.code)) {
        ipv6BindErrorCode = err.code;
    } else {
        throw err;
    }
}
const registerIpv6Test = ipv6BindErrorCode === null ? test : test.skip;
registerIpv6Test("NNET-11 ipv6Only excludes IPv4", async () => {
    // REV-8: bind the IPv6 wildcard with ipv6Only so an IPv4 connect
    // to 127.0.0.1 is genuinely refused (binding ::1 would also refuse
    // v4 but would not prove the dual-stack socket excludes v4).
    const v6Server = net.createServer((sock) => { ignoreTeardownError(sock); sock.end("ok"); });
    await listen(v6Server, { port: 0, host: "::", ipv6Only: true });
    assert.strictEquals(v6Server.address().family, "IPv6");
    const v4Again = net.connect(v6Server.address().port, "127.0.0.1");
    // Windows takes ~1-2s to surface ECONNREFUSED on loopback (unlike the
    // instant RST on Linux), so the failure wait needs real headroom.
    const v4Outcome = await Promise.race([
        once(v4Again, "connect").then(() => "connected", () => "failed"),
        delay(process.platform === "win32" ? 5000 : 700).then(() => "timeout"),
    ]);
    assert.strictEquals(v4Outcome, "failed");
    v4Again.destroy();
    const v6 = net.connect(v6Server.address().port, "::1");
    await once(v6, "connect");
    v6.destroy();
    await closeServer(v6Server);
}, ipv6BindErrorCode === null ? undefined : { skip: `IPv6 unavailable (${ipv6BindErrorCode})` });

test("NNET-12/15 Unix sockets work, unlink on close, and re-listen (both engines)", async () => {
    if (IS_WINDOWS) return;
    // Short /tmp prefix: macOS os.tmpdir() paths exceed the 104-byte
    // sun_path limit once the socket name is appended (EIO there).
    const dir = fs.mkdtempSync("/tmp/v6a1-");
    try {
        const sockPath = path.join(dir, "echo.sock");
        const server = net.createServer((sock) => { sock.on("error", () => {}); sock.on("data", (d) => sock.write(d)); });
        await listen(server, sockPath);
        assert.strictEquals(server.address(), sockPath);
        const client = net.connect(sockPath);
        await once(client, "connect");
        const echo = once(client, "data");
        client.write("ipc");
        assert.strictEquals((await echo)[0].toString(), "ipc");
        client.destroy();
        await closeServer(server);
        assert.strictEquals(fs.existsSync(sockPath), false, "stale unix socket file must be unlinked");
        const server2 = net.createServer((sock) => { ignoreTeardownError(sock); sock.end("again"); });
        await listen(server2, sockPath);
        await closeServer(server2);
        assert.strictEquals(fs.existsSync(sockPath), false);
    } finally {
        try { fs.rmSync(dir, { recursive: true, force: true }); } catch { /* best effort */ }
    }
});

test("NNET-13 DNS failures report ENOTFOUND", async () => {
    const sock = net.connect({ port: 80, host: "does-not-exist.invalid" });
    const err = await once(sock, "error").then(([e]) => e, (e) => e);
    assert.strictEquals(err && err.code, "ENOTFOUND");
});

test("NNET-14/20 BlockList validation and family-strict matching", async () => {
    const list = new net.BlockList();
    throwsCode(() => list.addRange("10.0.0.2", "10.0.0.1"), "ERR_INVALID_ARG_VALUE");
    list.addSubnet("10.0.0.0", 8, "ipv4");
    assert.strictEquals(list.check("10.1.2.3"), true);
    assert.strictEquals(list.check("::ffff:10.1.2.3"), false);
    list.addSubnet("2001:db8::", 32, "ipv6");
    assert.strictEquals(list.check("2001:db8::1"), true);
    assert.strictEquals(list.check("2001:db9::1"), false);
});

test("NNET-19 writes larger than the 16 MiB host cap are chunked", async () => {
    let received = 0;
    const server = net.createServer((sock) => { sock.on("error", () => {}); sock.on("data", (d) => { received += d.length; }); });
    await listen(server, 0, "127.0.0.1");
    const client = net.connect(server.address().port, "127.0.0.1");
    await once(client, "connect");
    const big = Buffer.alloc(17 * 1024 * 1024, 0x61);
    await new Promise((resolve, reject) => client.write(big, (err) => (err ? reject(err) : resolve())));
    client.end();
    for (let i = 0; i < 60 && received < big.length; i++) await delay(50);
    assert.strictEquals(received, big.length);
    client.destroy();
    await closeServer(server);
});

test("NNET-03/22 keepalive, fd rejection, listen signal, highWaterMark", async () => {
    throwsCode(() => new net.Socket({ fd: 1 }), "ERR_NOT_IMPLEMENTED");
    const server = net.createServer({ highWaterMark: 1024 }, (sock) => {
        ignoreTeardownError(sock);
        assert.strictEquals(sock.readableHighWaterMark ?? sock.writableHighWaterMark, 1024);
        sock.setKeepAlive(true, 1000).setNoDelay(true);
        sock.end("ok");
    });
    await listen(server, 0, "127.0.0.1");
    const client = net.connect(server.address().port, "127.0.0.1");
    client.setKeepAlive(true, 1000).setNoDelay(false);
    await once(client, "data");
    client.destroy();
    await closeServer(server);

    const ac = new AbortController();
    const signaled = net.createServer();
    await listen(signaled, { port: 0, host: "127.0.0.1", signal: ac.signal });
    assert.strictEquals(signaled.listening, true);
    const closed = once(signaled, "close");
    ac.abort();
    await closed;
    assert.strictEquals(signaled.listening, false);
});

test("NNET-22 listen() with readableAll/writableAll Unix permissions", async () => {
    if (IS_WINDOWS) return;
    // Short /tmp prefix: macOS os.tmpdir() paths exceed the 104-byte
    // sun_path limit once the socket name is appended (EIO there).
    const dir = fs.mkdtempSync("/tmp/v6a1-");
    try {
        const sockPath = path.join(dir, "perm.sock");
        const server = net.createServer((sock) => { ignoreTeardownError(sock); sock.end("ok"); });
        await listen(server, { path: sockPath, readableAll: true, writableAll: true });
        const mode = fs.statSync(sockPath).mode;
        assert.ok((mode & 0o444) === 0o444, `expected world-readable socket, mode=${mode.toString(8)}`);
        assert.ok((mode & 0o222) === 0o222, `expected world-writable socket, mode=${mode.toString(8)}`);
        await closeServer(server);
    } finally {
        try { fs.rmSync(dir, { recursive: true, force: true }); } catch { /* best effort */ }
    }
});

test("NTLS-01/32 authorized reflects real verification (client)", async () => {
    await withTlsPair({ rejectUnauthorized: false, ca: undefined }, {}, async (client) => {
        assert.strictEquals(client.authorized, false);
        assert.strictEquals(typeof client.authorizationError, "string");
        assert.ok(client.authorizationError.length > 0);
    });
    await withTlsPair({}, {}, async (client) => {
        assert.strictEquals(client.authorized, true);
        assert.strictEquals(client.authorizationError, null);
    });
});

test("NTLS-02 mTLS without ca accepts private client certs as unauthorized", async () => {
    let serverSocket = null;
    const server = tls.createServer(
        { cert: CERT, key: KEY, requestCert: true, rejectUnauthorized: false },
        (socket) => { socket.on("error", () => {}); serverSocket = socket; },
    );
    await listen(server, 0, "127.0.0.1");
    const client = tls.connect({
        host: "127.0.0.1",
        port: server.address().port,
        ca: CERT,
        servername: "localhost",
        cert: CERT,
        key: KEY,
    });
    await once(client, "secureConnect");
    for (let i = 0; i < 40 && !serverSocket; i++) await delay(50);
    assert.ok(serverSocket, "server must observe the privately-signed client");
    assert.strictEquals(serverSocket.authorized, false);
    assert.strictEquals(typeof serverSocket.authorizationError, "string");
    assert.strictEquals(serverSocket.getPeerCertificate().subject.CN, "localhost");
    client.destroy();
    serverSocket.destroy();
    await closeServer(server);
});

test("NTLS-05 ciphers option is honored on both sides and fails closed", async () => {
    await withTlsPair({ ciphers: tls.DEFAULT_CIPHERS }, { ciphers: tls.DEFAULT_CIPHERS }, async (client) => {
        assert.ok(client.getCipher().name);
    });
    const server = tls.createServer({ cert: CERT, key: KEY });
    await listen(server, 0, "127.0.0.1");
    const bad = tls.connect({
        host: "127.0.0.1",
        port: server.address().port,
        ca: CERT,
        servername: "localhost",
        ciphers: "BOGUS-CIPHER-X",
    });
    const err = await once(bad, "secureConnect").then(() => null, (e) => e);
    assert.strictEquals(err && err.code, "ERR_NOT_IMPLEMENTED");
    bad.destroy();
    await closeServer(server);
    const bogusServer = tls.createServer({ cert: CERT, key: KEY, ciphers: "BOGUS-CIPHER-X" });
    const bogusErr = await new Promise((resolve) => {
        bogusServer.once("error", resolve);
        bogusServer.listen(0, "127.0.0.1");
    });
    assert.strictEquals(bogusErr && bogusErr.code, "ERR_NOT_IMPLEMENTED");
});

test("NTLS-14 rootCertificates are real CA certificates", async () => {
    const roots = tls.rootCertificates;
    assert.ok(Array.isArray(roots) && roots.length > 50, `expected >50 roots, got ${roots && roots.length}`);
    for (const pem of roots.slice(0, 5)) {
        assert.ok(pem.startsWith("-----BEGIN CERTIFICATE-----"));
        assert.ok(pem.trimEnd().endsWith("-----END CERTIFICATE-----"));
    }
    const X509 = globalThis.crypto?.X509Certificate;
    if (typeof X509 === "function") {
        const parsed = new X509(roots[0]);
        assert.ok(parsed.subject.length > 0);
        assert.ok(/^[0-9A-F]+$/.test(parsed.serialNumber));
    }
});

test("NTLS-15/08 declared TLSSocket methods and session resumption", async () => {
    for (const name of ["getCipher", "getSession", "isSessionReused", "renegotiate", "setMaxSendFragment", "getCertificate", "setServername"]) {
        assert.strictEquals(typeof tls.TLSSocket.prototype[name], "function", `TLSSocket.${name}`);
    }
    for (const name of ["addContext", "setSecureContext", "getTicketKeys", "setTicketKeys", "getConnections", "closeAllConnections"]) {
        assert.strictEquals(typeof tls.Server.prototype[name], "function", `tls.Server.${name}`);
    }
    // TLS 1.2 session-id resumption against one server/config is
    // deterministic within one isolate.
    const server = tls.createServer({ cert: CERT, key: KEY, minVersion: "TLSv1.2", maxVersion: "TLSv1.2" });
    server.on("secureConnection", (sock) => { sock.on("error", () => {}); sock.end("ok"); });
    await listen(server, 0, "127.0.0.1");
    const port = server.address().port;
    const first = tls.connect({
        host: "127.0.0.1", port, ca: CERT, servername: "localhost",
        minVersion: "TLSv1.2", maxVersion: "TLSv1.2",
    });
    first.on("error", () => {});
    const firstBody = once(first, "data");
    await once(first, "secureConnect");
    const cipher = first.getCipher();
    assert.ok(typeof cipher.name === "string" && cipher.name.length > 0);
    assert.strictEquals(cipher.version, "TLSv1.2");
    assert.strictEquals(first.isSessionReused(), false);
    const firstSession = first.getSession();
    assert.ok(firstSession && firstSession.length > 0);
    assert.strictEquals(first.setMaxSendFragment(100), false);
    assert.strictEquals(first.setMaxSendFragment(1024), true);
    await firstBody;
    first.destroy();
    const second = tls.connect({
        host: "127.0.0.1", port, ca: CERT, servername: "localhost",
        minVersion: "TLSv1.2", maxVersion: "TLSv1.2", session: firstSession,
    });
    second.on("error", () => {});
    second.on("data", () => {});
    await once(second, "secureConnect");
    assert.strictEquals(second.isSessionReused(), true);
    second.destroy();
    await closeServer(server);
});

test("NTLS-15 renegotiate semantics and setServername guard", async () => {
    await withTlsPair({}, {}, async (client) => {
        assert.strictEquals(client.getProtocol(), "TLSv1.3");
        const err = await new Promise((resolve) => client.renegotiate({ rejectUnauthorized: true }, (e) => resolve(e)));
        assert.strictEquals(err && err.code, "ERR_SSL_WRONG_SSL_VERSION");
        throwsCode(() => client.renegotiate(), "ERR_INVALID_ARG_TYPE");
        throwsCode(() => client.setServername("other.example"), "ERR_INVALID_STATE");
    });
});

test("NTLS-16/17 custom checkServerIdentity replaces name check; error codes", async () => {
    const server = tls.createServer({ cert: CERT, key: KEY });
    server.on("secureConnection", (sock) => sock.on("error", () => {}));
    await listen(server, 0, "127.0.0.1");
    const port = server.address().port;
    const accepted = tls.connect({
        host: "127.0.0.1",
        port,
        ca: CERT,
        servername: "wrong.example",
        checkServerIdentity: () => undefined,
    });
    await once(accepted, "secureConnect");
    assert.strictEquals(accepted.authorized, true);
    assert.strictEquals(accepted.servername, "wrong.example");
    accepted.destroy();
    const rejectedClient = tls.connect({
        host: "127.0.0.1",
        port,
        ca: CERT,
        servername: "wrong.example",
    });
    const nameErr = await once(rejectedClient, "secureConnect").then(() => null, (e) => e);
    assert.strictEquals(nameErr && nameErr.code, "ERR_TLS_CERT_ALTNAME_INVALID");
    rejectedClient.destroy();
    const wrongCa = tls.connect({
        host: "127.0.0.1",
        port,
        ca: tls.rootCertificates[0],
        servername: "localhost",
    });
    const issuerErr = await once(wrongCa, "secureConnect").then(() => null, (e) => e);
    assert.strictEquals(issuerErr && issuerErr.code, "UNABLE_TO_VERIFY_LEAF_SIGNATURE");
    wrongCa.destroy();
    await closeServer(server);
});

test("NTLS-19 TLS path option is rejected explicitly, not silently TCP", async () => {
    const client = tls.connect({ path: "/tmp/vael-nonexistent.sock" });
    const err = await once(client, "error").then(([e]) => e, (e) => e);
    assert.strictEquals(err && err.code, "ERR_NOT_IMPLEMENTED");
    client.destroy();
    const server = tls.createServer({ cert: CERT, key: KEY });
    const listenErr = await new Promise((resolve) => {
        server.once("error", resolve);
        server.listen({ path: "/tmp/vael-nonexistent.sock" });
        setTimeout(() => resolve(null), 500).unref?.();
    });
    assert.strictEquals(listenErr && listenErr.code, "ERR_NOT_IMPLEMENTED");
});

test("NTLS-20/21 secureContext threading, validation, SNICallback, encrypted keys", async () => {
    let junkThrew = false;
    try { tls.createSecureContext({ cert: "junk", key: "junk" }); } catch { junkThrew = true; }
    assert.strictEquals(junkThrew, true);
    throwsCode(
        () => tls.createServer({ cert: CERT, key: KEY, SNICallback: () => {} }),
        "ERR_NOT_IMPLEMENTED",
    );
    const ctx = tls.createSecureContext({ ca: CERT });
    assert.strictEquals(JSON.stringify(ctx).includes("PRIVATE KEY"), false);
    await withTlsPair({ secureContext: ctx, ca: undefined }, {}, async (client) => {
        assert.strictEquals(client.authorized, true);
    });
    const server = tls.createServer({ ca: CERT }, (sock) => { ignoreTeardownError(sock); });
    server.setSecureContext({ cert: CERT, key: KEY });
    await listen(server, 0, "127.0.0.1");
    const client = tls.connect({
        host: "127.0.0.1",
        port: server.address().port,
        ca: CERT,
        servername: "localhost",
    });
    await once(client, "secureConnect");
    client.destroy();
    await closeServer(server);

    const encServer = tls.createServer({ cert: CERT, key: ENC_KEY, passphrase: PASSPHRASE }, (sock) => { ignoreTeardownError(sock); });
    await listen(encServer, 0, "127.0.0.1");
    const encClient = tls.connect({
        host: "127.0.0.1",
        port: encServer.address().port,
        ca: CERT,
        servername: "localhost",
    });
    await once(encClient, "secureConnect");
    encClient.destroy();
    await closeServer(encServer);

    const legacyCtx = tls.createSecureContext({ cert: CERT, key: LEGACY_ENC_KEY, passphrase: PASSPHRASE });
    assert.ok(legacyCtx);
    const wrongErr = await new Promise((resolve) => {
        let srv;
        try {
            srv = tls.createServer({ cert: CERT, key: ENC_KEY, passphrase: "wrong" });
        } catch (err) {
            resolve(err);
            return;
        }
        srv.once("error", resolve);
        srv.listen(0, "127.0.0.1");
        setTimeout(() => resolve(null), 800).unref?.();
    });
    assert.ok(wrongErr && String(wrongErr.code).startsWith("ERR_"), `expected decrypt error, got ${wrongErr}`);
});

test("NTLS-20 addContext registration and post-listen rejection", async () => {
    const server = tls.createServer({ cert: CERT, key: KEY }, (sock) => { ignoreTeardownError(sock); });
    server.addContext("localhost", { cert: CERT, key: KEY });
    await listen(server, 0, "127.0.0.1");
    throwsCode(
        () => server.addContext("example.com", { cert: CERT, key: KEY }),
        "ERR_NOT_IMPLEMENTED",
    );
    const client = tls.connect({
        host: "127.0.0.1",
        port: server.address().port,
        ca: CERT,
        servername: "localhost",
    });
    await once(client, "secureConnect");
    client.destroy();
    await closeServer(server);
});

test("NTLS-22/34/35 peer certificate metadata, detailed chain, identity checks", async () => {
    await withTlsPair({}, {}, async (client, serverSocket) => {
        const cert = client.getPeerCertificate();
        assert.strictEquals(cert.subject.CN, "localhost");
        assert.strictEquals(cert.issuer.CN, "localhost");
        assert.ok(/^[0-9A-F]+$/.test(cert.serialNumber), cert.serialNumber);
        assert.ok(cert.valid_from.endsWith("GMT") && cert.valid_to.endsWith("GMT"));
        assert.strictEquals(cert.fingerprint.split(":").length, 20);
        assert.strictEquals(cert.fingerprint256.split(":").length, 32);
        assert.strictEquals(cert.fingerprint512.split(":").length, 64);
        assert.ok(cert.raw instanceof Uint8Array && cert.raw.length > 100);
        assert.ok(cert.subjectaltname.includes("DNS:localhost"));
        assert.ok(cert.subjectaltname.includes("IP Address:127.0.0.1"));
        assert.ok(cert.subjectaltname.includes("email:copy@example.com"));
        assert.ok(cert.subjectaltname.includes("URI:https://example.com/x"));
        const detailed = client.getPeerCertificate(true);
        assert.strictEquals(detailed.issuerCertificate.subject.CN, "localhost");
        assert.strictEquals(tls.checkServerIdentity("localhost", cert), undefined);
        const mismatch = tls.checkServerIdentity("wrong.example", cert);
        assert.ok(mismatch instanceof Error && mismatch.code === "ERR_TLS_CERT_ALTNAME_INVALID");
        const v6Cert = { ...cert, subjectaltname: "IP Address:::1" };
        assert.strictEquals(tls.checkServerIdentity("::1", v6Cert), undefined);
        assert.strictEquals(tls.checkServerIdentity("0:0:0:0:0:0:0:1", v6Cert), undefined);
        assert.strictEquals(client.servername, "localhost");
        assert.ok(serverSocket && serverSocket.servername === "localhost", `server-side SNI ${serverSocket && serverSocket.servername}`);
        const own = client.getCertificate();
        assert.ok(own && Object.keys(own).length === 0);
        const serverOwn = serverSocket.getCertificate();
        assert.strictEquals(serverOwn.subject.CN, "localhost");
    });
});

test("NTLS-23 STARTTLS upgrade after plain connect event", async () => {
    let peer = null;
    const server = tls.createServer({ cert: CERT, key: KEY }, (s) => { s.on("error", () => {}); peer = s; s.end("upgraded"); });
    await listen(server, 0, "127.0.0.1");
    const base = net.connect(server.address().port, "127.0.0.1");
    await once(base, "connect");
    const upgraded = tls.connect({ socket: base, ca: CERT, servername: "localhost" });
    const body = once(upgraded, "data");
    await once(upgraded, "secureConnect");
    assert.strictEquals((await body)[0].toString(), "upgraded");
    assert.ok(upgraded instanceof net.Socket);
    upgraded.destroy();
    if (peer) peer.destroy();
    await closeServer(server);
});

test("NTLS-24 throwing secureConnection listener does not wedge the accept loop", async () => {
    let seen = 0;
    const server = tls.createServer({ cert: CERT, key: KEY }, (sock) => {
        sock.on("error", () => {});
        seen++;
        sock.end("ok");
        if (seen === 1) throw new Error("listener boom");
    });
    try {
        process.on("unhandledRejection", () => {});
    } catch {}
    await listen(server, 0, "127.0.0.1");
    for (let i = 0; i < 2; i++) {
        const client = tls.connect({
            host: "127.0.0.1",
            port: server.address().port,
            ca: CERT,
            servername: "localhost",
        });
        client.on("data", () => {});
        await once(client, "secureConnect");
        await once(client, "end").catch(() => {});
        client.destroy();
    }
    assert.strictEquals(seen, 2);
    await closeServer(server);
});

test("NTLS-25 TLSSocket setTimeout and connect timeout option fire", async () => {
    await withTlsPair({}, {}, async (client) => {
        const timedOut = once(client, "timeout");
        client.setTimeout(80);
        await timedOut;
    });
    const plain = net.createServer((sock) => { ignoreTeardownError(sock); sock.resume(); });
    await listen(plain, 0, "127.0.0.1");
    const client = tls.connect({
        host: "127.0.0.1",
        port: plain.address().port,
        ca: CERT,
        timeout: 80,
    });
    client.on("error", () => {});
    const timedOut = once(client, "timeout");
    await timedOut;
    client.destroy();
    plain.closeAllConnections();
    await closeServer(plain);
});

test("NTLS-26/28 setNoDelay/setKeepAlive on TLS sockets and Buffer ALPN", async () => {
    await withTlsPair(
        { ALPNProtocols: [Buffer.from("http/1.1")] },
        { ALPNProtocols: ["http/1.1", "h2"] },
        async (client) => {
            assert.strictEquals(client.alpnProtocol, "http/1.1");
            client.setNoDelay(true).setKeepAlive(true, 1000);
        },
    );
    const packed = Buffer.concat([Buffer.from([8]), Buffer.from("http/1.1")]);
    await withTlsPair(
        { ALPNProtocols: packed },
        { ALPNProtocols: ["http/1.1"] },
        async (client) => {
            assert.strictEquals(client.alpnProtocol, "http/1.1");
        },
    );
});

test("NTLS-29/30/31 servername, net.Socket inheritance, tlsClientError peer", async () => {
    const server = tls.createServer({ cert: CERT, key: KEY });
    await listen(server, 0, "127.0.0.1");
    const clientError = once(server, "tlsClientError");
    const plain = net.connect(server.address().port, "127.0.0.1");
    await once(plain, "connect");
    plain.destroy();
    const [err, failedSocket] = await clientError;
    assert.ok(err instanceof Error);
    assert.ok(failedSocket && typeof failedSocket.remoteAddress === "string", "tlsClientError carries the failing socket");
    await closeServer(server);
});

test("NTLS-13 options retention: no key material on socket/server objects", async () => {
    const server = tls.createServer({ cert: CERT, key: KEY, passphrase: PASSPHRASE }, () => {});
    server.on("secureConnection", (sock) => sock.on("error", () => {}));
    assert.strictEquals(server._options?.key, undefined);
    assert.strictEquals(JSON.stringify(server._options ?? {}).includes("PRIVATE KEY"), false);
    await listen(server, 0, "127.0.0.1");
    const client = tls.connect({
        host: "127.0.0.1",
        port: server.address().port,
        ca: CERT,
        servername: "localhost",
        key: KEY,
        cert: CERT,
    });
    await once(client, "secureConnect");
    assert.strictEquals(client._options?.key, undefined);
    client.destroy();
    await closeServer(server);
});

test("NTLS-15 ticket keys round-trip and validation", async () => {
    const server = tls.createServer({ cert: CERT, key: KEY });
    server.on("secureConnection", (sock) => sock.on("error", () => {}));
    const keys = server.getTicketKeys();
    assert.strictEquals(keys.length, 48);
    throwsCode(() => server.setTicketKeys(new Uint8Array(10)), "ERR_OUT_OF_RANGE");
    server.setTicketKeys(new Uint8Array(48));
    assert.ok(server.getTicketKeys().every((b) => b === 0));
    await listen(server, 0, "127.0.0.1");
    const client = tls.connect({
        host: "127.0.0.1",
        port: server.address().port,
        ca: CERT,
        servername: "localhost",
    });
    await once(client, "secureConnect");
    client.destroy();
    await closeServer(server);
});

test("R2-C1 mTLS authorized is honest under resumption and concurrency", async () => {
    async function waitFor(cond, label) {
        for (let i = 0; i < 60 && !cond(); i++) await delay(25);
        assert.ok(cond(), `timed out waiting for ${label}`);
    }
    // (a)+(b) permissive mTLS without a CA: an untrusted client cert must
    // report authorized:false on the first, resumed, and concurrent
    // handshakes alike (the old leaf-keyed outcome map flipped true).
    const peerSockets = [];
    const server = tls.createServer(
        {
            cert: CERT, key: KEY, requestCert: true, rejectUnauthorized: false,
            minVersion: "TLSv1.2", maxVersion: "TLSv1.2",
        },
        (socket) => { socket.on("error", () => {}); peerSockets.push(socket); },
    );
    await listen(server, 0, "127.0.0.1");
    const port = server.address().port;
    const connectClient = (opts = {}) => {
        const c = tls.connect({
            host: "127.0.0.1", port, ca: CERT, servername: "localhost",
            cert: CERT, key: KEY, minVersion: "TLSv1.2", maxVersion: "TLSv1.2",
            ...opts,
        });
        c.on("error", () => {});
        return c;
    };
    const first = connectClient();
    await once(first, "secureConnect");
    await waitFor(() => peerSockets.length >= 1, "first server socket");
    assert.strictEquals(peerSockets[0].authorized, false);
    assert.strictEquals(typeof peerSockets[0].authorizationError, "string");
    const firstSession = first.getSession();
    assert.ok(firstSession && firstSession.length > 0);
    first.destroy();
    const resumed = connectClient({ session: firstSession });
    await once(resumed, "secureConnect");
    await waitFor(() => peerSockets.length >= 2, "resumed server socket");
    assert.strictEquals(resumed.isSessionReused(), true);
    assert.strictEquals(peerSockets[1].authorized, false, "resumed untrusted client cert must stay unauthorized");
    assert.strictEquals(typeof peerSockets[1].authorizationError, "string");
    resumed.destroy();
    const c1 = connectClient();
    const c2 = connectClient();
    await Promise.all([once(c1, "secureConnect"), once(c2, "secureConnect")]);
    await waitFor(() => peerSockets.length >= 4, "concurrent server sockets");
    assert.strictEquals(peerSockets[2].authorized, false);
    assert.strictEquals(peerSockets[3].authorized, false);
    c1.destroy(); c2.destroy();
    await closeServer(server);

    // (c) trusted mTLS: resumed sessions stay authorized on both sides.
    const trustedSockets = [];
    const server2 = tls.createServer(
        {
            cert: CERT, key: KEY, requestCert: true, rejectUnauthorized: true, ca: CERT,
            minVersion: "TLSv1.2", maxVersion: "TLSv1.2",
        },
        (socket) => { socket.on("error", () => {}); trustedSockets.push(socket); },
    );
    await listen(server2, 0, "127.0.0.1");
    const port2 = server2.address().port;
    const connectTrusted = (opts = {}) => {
        const c = tls.connect({
            host: "127.0.0.1", port: port2, ca: CERT, servername: "localhost",
            cert: CERT, key: KEY, minVersion: "TLSv1.2", maxVersion: "TLSv1.2",
            ...opts,
        });
        c.on("error", () => {});
        return c;
    };
    const t1 = connectTrusted();
    await once(t1, "secureConnect");
    await waitFor(() => trustedSockets.length >= 1, "trusted server socket");
    assert.strictEquals(trustedSockets[0].authorized, true);
    const t1Session = t1.getSession();
    t1.destroy();
    const t2 = connectTrusted({ session: t1Session });
    await once(t2, "secureConnect");
    await waitFor(() => trustedSockets.length >= 2, "trusted resumed server socket");
    assert.strictEquals(t2.isSessionReused(), true);
    assert.strictEquals(t2.authorized, true, "resumed trusted client must stay authorized");
    assert.strictEquals(trustedSockets[1].authorized, true);
    t2.destroy();
    await closeServer(server2);
});

test("R2-H2 tls.connect destroy() cancels a pending dial promptly", async () => {
    const started = Date.now();
    const sock = tls.connect({ host: "10.255.255.1", port: 443, rejectUnauthorized: false });
    let settled = false;
    sock.on("error", () => { settled = true; });
    sock.on("close", () => { settled = true; });
    sock.destroy();
    for (let i = 0; i < 80 && !settled; i++) await delay(25);
    assert.ok(settled, "pending TLS dial must settle after destroy()");
    assert.ok(Date.now() - started < 4000, `pending TLS dial took ${Date.now() - started}ms to cancel`);
});

test("R2-H4 Promise.prototype.then poisoning cannot forge socket ids", async () => {
    const server = net.createServer((sock) => { sock.on("error", () => {}); sock.on("data", (d) => sock.write(d)); });
    await listen(server, 0, "127.0.0.1");
    const port = server.address().port;
    const origThen = Promise.prototype.then;
    let echoed = null;
    let tlsEchoed = null;
    Promise.prototype.then = function (onFulfilled, onRejected) {
        // A poisoned .then that hands every internal continuation a
        // forged id (1) instead of the real host result.
        return origThen.call(this, () => 1, onRejected);
    };
    try {
        const client = net.connect(port, "127.0.0.1");
        await once(client, "connect");
        const echo = once(client, "data");
        client.write("ping");
        const [data] = await echo;
        echoed = data.toString();
        client.destroy();
    } finally {
        Promise.prototype.then = origThen;
    }
    assert.strictEquals(echoed, "ping");
    await closeServer(server);
});

test("R2-M2 polluted Object.prototype cannot inject net/tls options", async () => {
    const server = net.createServer((sock) => { ignoreTeardownError(sock); sock.end("ok"); });
    await listen(server, 0, "127.0.0.1");
    const port = server.address().port;
    Object.prototype.path = "/tmp/vael-6a1-polluted.sock";
    Object.prototype.host = "does-not-exist.invalid";
    try {
        const client = net.connect({ port });
        await once(client, "connect");
        client.destroy();
    } finally {
        delete Object.prototype.path;
        delete Object.prototype.host;
    }
    const cert = { subject: { CN: "wrong.example" } };
    Object.prototype.subjectaltname = "DNS:localhost";
    try {
        const result = tls.checkServerIdentity("localhost", cert);
        assert.ok(result instanceof Error, "polluted subjectaltname must not be trusted");
    } finally {
        delete Object.prototype.subjectaltname;
    }
    await closeServer(server);
});

test("R2-REV1 custom lookup all:true falls back and destroy-before-lookup never dials", async () => {
    const connections = [];
    const server = net.createServer((sock) => { ignoreTeardownError(sock); connections.push(sock); sock.end("ok"); });
    await listen(server, 0, "127.0.0.1");
    const port = server.address().port;
    const client = net.connect({
        port,
        host: "whatever.invalid",
        lookup: (_host, opts, cb) => {
            assert.strictEquals(opts.all, true);
            // First address refuses (nothing listens on ::1:port), second works.
            cb(null, [{ address: "::1", family: 6 }, { address: "127.0.0.1", family: 4 }], 4);
        },
    });
    await once(client, "connect");
    client.destroy();
    for (let i = 0; i < 40 && connections.length < 1; i++) await delay(25);
    const before = connections.length;
    let savedCb = null;
    const late = net.connect({
        port,
        host: "whatever.invalid",
        lookup: (_host, _opts, cb) => { savedCb = cb; },
    });
    late.on("error", () => {});
    late.destroy();
    await delay(30);
    assert.ok(typeof savedCb === "function");
    savedCb(null, "127.0.0.1", 4);
    await delay(150);
    assert.strictEquals(connections.length, before, "destroyed socket must not dial after delayed lookup");
    await closeServer(server);
});

test("R2-REV3 session option: valid token resumes, omitted and bogus do not", async () => {
    const server = tls.createServer(
        { cert: CERT, key: KEY, minVersion: "TLSv1.2", maxVersion: "TLSv1.2" },
        (sock) => { sock.on("error", () => {}); sock.end("ok"); },
    );
    await listen(server, 0, "127.0.0.1");
    const port = server.address().port;
    const connect = (opts = {}) => {
        const c = tls.connect({
            host: "127.0.0.1", port, ca: CERT, servername: "localhost",
            minVersion: "TLSv1.2", maxVersion: "TLSv1.2", ...opts,
        });
        c.on("error", () => {});
        return c;
    };
    const first = connect();
    await once(first, "secureConnect");
    await once(first, "data").catch(() => {});
    assert.strictEquals(first.isSessionReused(), false);
    const firstSession = first.getSession();
    assert.ok(firstSession && firstSession.length > 0);
    first.destroy();
    const valid = connect({ session: firstSession });
    await once(valid, "secureConnect");
    assert.strictEquals(valid.isSessionReused(), true, "valid getSession() token must resume");
    valid.destroy();
    const omitted = connect();
    await once(omitted, "secureConnect");
    assert.strictEquals(omitted.isSessionReused(), false, "omitted session must not resume");
    omitted.destroy();
    const bogus = connect({ session: Buffer.from("bogus-session-token-for-test") });
    await once(bogus, "secureConnect");
    assert.strictEquals(bogus.isSessionReused(), false, "bogus session must not resume");
    bogus.destroy();
    throwsCode(
        () => tls.connect({ host: "127.0.0.1", port, ca: CERT, session: 123 }),
        "ERR_INVALID_ARG_TYPE",
    );
    await closeServer(server);
});

test("R2-REV5 ticket keys are installed at listen and enable cross-server resumption", async () => {
    const makeServer = (sockets) => tls.createServer(
        { cert: CERT, key: KEY, minVersion: "TLSv1.3", maxVersion: "TLSv1.3" },
        (sock) => { sock.on("error", () => {}); sockets.push(sock); sock.end("ok"); },
    );
    const aSockets = [];
    const bSockets = [];
    const serverA = makeServer(aSockets);
    // M6/REV-4: no public params/SNI/ticket surfaces on the server object.
    assert.strictEquals(serverA._params, undefined);
    assert.strictEquals(serverA._sniContexts, undefined);
    assert.strictEquals(serverA._ticketKeysBytes, undefined);
    const keysBefore = serverA.getTicketKeys();
    assert.strictEquals(keysBefore.length, 48);
    await listen(serverA, 0, "127.0.0.1");
    const keysAfter = serverA.getTicketKeys();
    assert.ok(keysBefore.every((b, i) => b === keysAfter[i]), "getTicketKeys() after listen must return the active keys");
    const serverB = makeServer(bSockets);
    serverB.setTicketKeys(keysBefore);
    await listen(serverB, 0, "127.0.0.1");
    const connect = (port, opts = {}) => {
        const c = tls.connect({
            host: "127.0.0.1", port, ca: CERT, servername: "localhost",
            minVersion: "TLSv1.3", maxVersion: "TLSv1.3", ...opts,
        });
        c.on("error", () => {});
        return c;
    };
    const first = connect(serverA.address().port);
    await once(first, "secureConnect");
    const firstData = once(first, "data");
    first.on("data", () => {});
    await firstData.catch(() => {});
    assert.strictEquals(first.isSessionReused(), false);
    const session = first.getSession();
    assert.ok(session && session.length > 0);
    first.destroy();
    const second = connect(serverB.address().port, { session });
    await once(second, "secureConnect");
    assert.strictEquals(second.isSessionReused(), true, "cross-server ticket resumption via shared ticket keys");
    second.destroy();
    await closeServer(serverA);
    await closeServer(serverB);
});

test("R2-REV6/L1 checkServerIdentity CN fallback and empty-label rejection", async () => {
    const emailOnly = { subjectaltname: "email:foo@example.com", subject: { CN: "example.com" } };
    assert.strictEquals(tls.checkServerIdentity("example.com", emailOnly), undefined);
    const ipOnly = { subjectaltname: "IP Address:127.0.0.1", subject: { CN: "example.com" } };
    assert.strictEquals(tls.checkServerIdentity("example.com", ipOnly), undefined);
    const dnsAndCn = { subjectaltname: "DNS:other.example", subject: { CN: "example.com" } };
    assert.ok(tls.checkServerIdentity("example.com", dnsAndCn) instanceof Error);
    const wildEmpty = { subjectaltname: "DNS:*..com", subject: { CN: "x" } };
    assert.ok(tls.checkServerIdentity("a..com", wildEmpty) instanceof Error);
    const wildOk = { subjectaltname: "DNS:*.example.com", subject: {} };
    assert.strictEquals(tls.checkServerIdentity("a.example.com", wildOk), undefined);
});

test("R2-REV7 destroy() propagates write-callback exceptions after flushing all callbacks", async () => {
    const seen = [];
    const w = new Writable({
        write(chunk, _enc, cb) { setTimeout(() => cb(), 30); },
    });
    w.on("error", () => {});
    w.write("one", () => seen.push("one"));
    w.write("two", () => { seen.push("two"); throw new Error("boom-callback"); });
    w.write("three", () => seen.push("three"));
    await delay(5);
    let thrown = null;
    try {
        w.destroy();
    } catch (err) {
        thrown = err;
    }
    assert.ok(thrown && thrown.message === "boom-callback", `expected callback exception to propagate, got ${thrown}`);
    assert.ok(seen.includes("two"), "throwing callback must still run");
    assert.ok(seen.includes("three"), "callbacks after the throwing one must still run");
    await delay(10);
    assert.strictEquals(w.destroyed, true);
});

test("R2-M5 !cipher exclusion and non-SNI default certificate", async () => {
    await withTlsPair(
        {
            ciphers: "TLS_AES_256_GCM_SHA384:TLS_AES_128_GCM_SHA256:!TLS_AES_256_GCM_SHA384",
            minVersion: "TLSv1.3", maxVersion: "TLSv1.3",
        },
        {},
        async (client) => {
            assert.strictEquals(client.getCipher().standardName, "TLS_AES_128_GCM_SHA256");
        },
    );
    const server = tls.createServer({ cert: CERT, key: KEY }, (sock) => sock.on("error", () => {}));
    server.addContext("other.example", { cert: CERT, key: KEY });
    await listen(server, 0, "127.0.0.1");
    const client = tls.connect({
        host: "127.0.0.1", port: server.address().port, ca: CERT, servername: "",
    });
    await once(client, "secureConnect");
    client.destroy();
    await closeServer(server);
});

test("R3-C1 http2 allowHTTP1 fallback verifies mTLS peer certs (authorized=false)", async () => {
    let seenAuthorized = "unset";
    let seenAuthorizationError = "unset";
    const server = http2.createSecureServer({
        key: KEY,
        cert: CERT,
        allowHTTP1: true,
        requestCert: true,
        rejectUnauthorized: false,
    });
    server.on("error", () => {});
    server.on("request", (req, res) => {
        if (req.httpVersion !== "1.1") return;
        seenAuthorized = req.socket.authorized;
        seenAuthorizationError = req.socket.authorizationError;
        res.end("h1-ok");
    });
    await listen(server, 0, "127.0.0.1");
    const port = server.address().port;
    const body = await new Promise((resolve, reject) => {
        const req = https.get({
            host: "127.0.0.1",
            port,
            path: "/fallback",
            ca: CERT,
            cert: CERT,
            key: KEY,
            servername: "localhost",
            ALPNProtocols: ["http/1.1"],
            headers: { host: `localhost:${port}` },
        }, (res) => {
            const chunks = [];
            res.on("data", (chunk) => chunks.push(chunk));
            res.on("end", () => resolve(Buffer.concat(chunks).toString()));
        });
        req.on("error", reject);
    });
    assert.strictEquals(body, "h1-ok");
    assert.strictEquals(seenAuthorized, false, "untrusted client cert on the HTTP/1.1 fallback must be unauthorized");
    assert.strictEquals(typeof seenAuthorizationError, "string");
    assert.ok(seenAuthorizationError.length > 0);
    if (typeof server.closeAllConnections === "function") server.closeAllConnections();
    await closeServer(server);
});

test("R3-M1 checkServerIdentity ignores poisoned RegExp.replace/Number.toString/Array.join", async () => {
    const cert = {
        subjectaltname: "DNS:*.example.com, IP Address:::1, IP Address:2001:db8::1",
        subject: { CN: "example.com" },
    };
    const origReplace = RegExp.prototype[Symbol.replace];
    const origNumberToString = Number.prototype.toString;
    const origJoin = Array.prototype.join;
    let results;
    try {
        RegExp.prototype[Symbol.replace] = function () { throw new Error("poisoned replace"); };
        Number.prototype.toString = function () { throw new Error("poisoned toString"); };
        Array.prototype.join = function () { throw new Error("poisoned join"); };
        results = [
            tls.checkServerIdentity("a.example.com.", cert),
            tls.checkServerIdentity("::1", cert),
            tls.checkServerIdentity("0:0:0:0:0:0:0:1", cert),
            tls.checkServerIdentity("2001:0db8:0000:0000:0000:0000:0000:0001", cert),
            tls.checkServerIdentity("wrong.example.org", cert),
            tls.checkServerIdentity("example.com", cert),
        ];
    } finally {
        RegExp.prototype[Symbol.replace] = origReplace;
        Number.prototype.toString = origNumberToString;
        Array.prototype.join = origJoin;
    }
    assert.strictEquals(results[0], undefined, "trailing-dot wildcard host must match without RegExp.replace");
    assert.strictEquals(results[1], undefined, "IPv6 loopback must match without Number.toString/Array.join");
    assert.strictEquals(results[2], undefined, "expanded IPv6 loopback must match");
    assert.strictEquals(results[3], undefined, "expanded IPv6 SAN must match");
    assert.ok(results[4] instanceof Error, "non-matching host must still error");
    assert.ok(results[5] instanceof Error, "wildcard must not match the bare apex");
});

test("R3-M1 DataView PEM material (offset views) works for server and client", async () => {
    const toOffsetDataView = (text) => {
        const bytes = Buffer.from(text, "utf8");
        const padded = new Uint8Array(bytes.length + 5);
        padded.set(bytes, 3);
        return new DataView(padded.buffer, 3, bytes.length);
    };
    let serverSocket = null;
    const server = tls.createServer(
        { cert: toOffsetDataView(CERT), key: toOffsetDataView(KEY), requestCert: true, rejectUnauthorized: false },
        (socket) => { socket.on("error", () => {}); serverSocket = socket; },
    );
    await listen(server, 0, "127.0.0.1");
    const client = tls.connect({
        host: "127.0.0.1",
        port: server.address().port,
        ca: toOffsetDataView(CERT),
        cert: toOffsetDataView(CERT),
        key: toOffsetDataView(KEY),
        servername: "localhost",
    });
    client.on("error", () => {});
    await once(client, "secureConnect");
    for (let i = 0; i < 40 && !serverSocket; i++) await delay(25);
    assert.ok(serverSocket, "DataView server key/cert must handshake");
    assert.strictEquals(client.authorized, true);
    client.destroy();
    if (serverSocket) serverSocket.destroy();
    await closeServer(server);
});

test("R3-REV1 getSession tokens are unique per connection and stores do not overwrite", async () => {
    const server = tls.createServer(
        { cert: CERT, key: KEY, minVersion: "TLSv1.2", maxVersion: "TLSv1.2" },
        (sock) => { sock.on("error", () => {}); sock.end("ok"); },
    );
    await listen(server, 0, "127.0.0.1");
    const port = server.address().port;
    const connect = (opts = {}) => {
        const c = tls.connect({
            host: "127.0.0.1", port, ca: CERT, servername: "localhost",
            minVersion: "TLSv1.2", maxVersion: "TLSv1.2", ...opts,
        });
        c.on("error", () => {});
        c.on("data", () => {});
        return c;
    };
    const first = connect();
    await once(first, "secureConnect");
    assert.strictEquals(first.isSessionReused(), false);
    const firstSession = first.getSession();
    assert.ok(firstSession && firstSession.length > 0);
    first.destroy();
    const second = connect();
    await once(second, "secureConnect");
    assert.strictEquals(second.isSessionReused(), false);
    const secondSession = second.getSession();
    assert.ok(secondSession && secondSession.length > 0);
    second.destroy();
    assert.ok(
        !Buffer.from(firstSession).equals(Buffer.from(secondSession)),
        "identical-metadata connections must receive distinct session tokens",
    );
    const resumedFirst = connect({ session: firstSession });
    await once(resumedFirst, "secureConnect");
    assert.strictEquals(resumedFirst.isSessionReused(), true, "first token must still resume its own store");
    resumedFirst.destroy();
    const resumedSecond = connect({ session: secondSession });
    await once(resumedSecond, "secureConnect");
    assert.strictEquals(resumedSecond.isSessionReused(), true, "second token must still resume its own store");
    resumedSecond.destroy();
    await closeServer(server);
});

test("R3-REV2 _destroy exception timing: sync rethrows, async defers until cleanup", async () => {
    // Synchronous _destroy: the flushed callback exception rethrows out
    // of destroy() only after every queued callback ran and cleanup ran.
    const syncSeen = [];
    let syncCleaned = false;
    const wSync = new Writable({
        write(_chunk, _encoding, cb) { setTimeout(() => cb(), 30); },
        destroy(err, cb) { syncCleaned = true; cb(err); },
    });
    wSync.on("error", () => {});
    wSync.write("one", () => syncSeen.push("one"));
    wSync.write("two", () => { syncSeen.push("two"); throw new Error("boom-sync-destroy"); });
    wSync.write("three", () => syncSeen.push("three"));
    await delay(5);
    let syncThrown = null;
    try {
        wSync.destroy();
    } catch (err) {
        syncThrown = err;
    }
    assert.ok(syncThrown && syncThrown.message === "boom-sync-destroy", `sync _destroy must rethrow from destroy(), got ${syncThrown}`);
    assert.strictEquals(syncCleaned, true);
    assert.ok(syncSeen.includes("two") && syncSeen.includes("three"), "all queued callbacks must run first");
    await delay(10);

    // Asynchronous _destroy: destroy() must NOT throw before cleanup
    // completes; the exception surfaces inside the completion callback.
    const asyncSeen = [];
    let asyncCleaned = false;
    let asyncCaptured = null;
    const wAsync = new Writable({
        write(_chunk, _encoding, cb) { setTimeout(() => cb(), 30); },
        destroy(err, cb) {
            setTimeout(() => {
                asyncCleaned = true;
                try {
                    cb(err);
                } catch (captured) {
                    asyncCaptured = captured;
                }
            }, 20);
        },
    });
    wAsync.on("error", () => {});
    const asyncClosed = once(wAsync, "close").then(() => "closed", () => "closed");
    wAsync.write("one", () => asyncSeen.push("one"));
    wAsync.write("two", () => { asyncSeen.push("two"); throw new Error("boom-async-destroy"); });
    wAsync.write("three", () => asyncSeen.push("three"));
    await delay(5);
    let asyncThrown = null;
    try {
        wAsync.destroy();
    } catch (err) {
        asyncThrown = err;
    }
    assert.strictEquals(asyncThrown, null, "async _destroy must not throw synchronously from destroy()");
    assert.strictEquals(asyncCleaned, false, "cleanup must still be pending right after destroy()");
    // Abort the losing race timer so no ref'd 800ms timer leaves the
    // event loop unsettled after this test.
    const raceAbort = new AbortController();
    const outcome = await Promise.race([
        asyncClosed,
        delay(800, undefined, { signal: raceAbort.signal }).then(() => "timeout", () => "aborted"),
    ]);
    raceAbort.abort();
    assert.strictEquals(outcome, "closed");
    assert.strictEquals(asyncCleaned, true);
    assert.ok(asyncCaptured && asyncCaptured.message === "boom-async-destroy", `async exception must surface in the completion callback, got ${asyncCaptured}`);
    assert.ok(asyncSeen.includes("two") && asyncSeen.includes("three"), "all queued callbacks must run first");
});

test("R4-M1 Array.prototype[0] accessor does not bypass checkServerIdentity", async () => {
    const cert = { subjectaltname: "DNS:good.com" };
    const priorDesc = Object.getOwnPropertyDescriptor(Array.prototype, "0");
    let mismatch = null;
    let match = "unset";
    try {
        // `[[Set]]`-based appends (live `Array.prototype.push`, even the
        // boot-captured intrinsic) and prototype-mediated reads would let
        // this accessor substitute "evil.com" for the real first SAN entry.
        Object.defineProperty(Array.prototype, "0", {
            configurable: true,
            enumerable: false,
            get() { return "evil.com"; },
            set() {},
        });
        mismatch = tls.checkServerIdentity("evil.com", cert);
        match = tls.checkServerIdentity("good.com", cert);
    } finally {
        if (priorDesc) Object.defineProperty(Array.prototype, "0", priorDesc);
        else delete Array.prototype[0];
    }
    assert.ok(mismatch instanceof Error, "poisoned Array.prototype[0] must not make evil.com match DNS:good.com");
    assert.strictEquals(mismatch.code, "ERR_TLS_CERT_ALTNAME_INVALID");
    assert.strictEquals(match, undefined, "good.com must still match DNS:good.com under the accessor poison");
});

test("R4-M1 String.prototype[Symbol.split] does not bypass checkServerIdentity", async () => {
    const cert = { subjectaltname: "DNS:*.good.com" };
    const origSplit = String.prototype[Symbol.split];
    let mismatch = null;
    let match = "unset";
    try {
        // A live (or even boot-captured) `String.prototype.split` consults
        // `String.prototype[Symbol.split]`; returning three identical fake
        // labels would make any 3-label host "match" the wildcard pattern.
        String.prototype[Symbol.split] = () => ["*", "a", "b"];
        mismatch = tls.checkServerIdentity("evil.org", cert);
        match = tls.checkServerIdentity("x.good.com", cert);
    } finally {
        String.prototype[Symbol.split] = origSplit;
    }
    assert.ok(mismatch instanceof Error, "poisoned Symbol.split must not make evil.org match DNS:*.good.com");
    assert.strictEquals(mismatch.code, "ERR_TLS_CERT_ALTNAME_INVALID");
    assert.strictEquals(match, undefined, "x.good.com must still match DNS:*.good.com under the split poison");
});

test("R4-M1 species/push/Array.from/Map-iterator poisons do not break tls createServer/addContext/connect", async () => {
    const savedPromiseSpecies = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    const savedArraySpecies = Object.getOwnPropertyDescriptor(Array, Symbol.species);
    const savedArrayFrom = Array.from;
    const savedArrayPush = Array.prototype.push;
    const savedMapIterator = Map.prototype[Symbol.iterator];
    const restoreOwn = (obj, key, desc) => {
        if (desc) Object.defineProperty(obj, key, desc);
        else delete obj[key];
    };
    const installPoisons = () => {
        Object.defineProperty(Promise, Symbol.species, {
            configurable: true,
            get() { throw new Error("poisoned Promise species"); },
        });
        Object.defineProperty(Array, Symbol.species, {
            configurable: true,
            get() { throw new Error("poisoned Array species"); },
        });
        Array.from = () => { throw new Error("poisoned Array.from"); };
        Array.prototype.push = () => { throw new Error("poisoned Array.prototype.push"); };
        Map.prototype[Symbol.iterator] = () => { throw new Error("poisoned Map iterator"); };
    };
    const restorePoisons = () => {
        restoreOwn(Promise, Symbol.species, savedPromiseSpecies);
        restoreOwn(Array, Symbol.species, savedArraySpecies);
        Array.from = savedArrayFrom;
        Array.prototype.push = savedArrayPush;
        Map.prototype[Symbol.iterator] = savedMapIterator;
    };

    // Clean phase: establish a pair, then get a write in flight. The
    // write's host op (and its species-free reaction attach) is created
    // synchronously before the poisons install, so settlement and
    // read-loop delivery happen under poison. On V8 a *new* async op
    // cannot even be created under a throwing Promise species getter:
    // deno_core's `00_infra` `setPromise` attaches a primordials
    // `.catch` to every op promise at creation, consulting
    // `Promise[Symbol.species]` before any node:tls code runs. That is
    // platform infra outside this batch, so on V8 the poison window
    // covers the synchronous tls surfaces plus in-flight settlement;
    // on Lite, whose host ops do not route through `setPromise`, the
    // full listen+connect flow also runs under poison.
    let server = null;
    let client = null;
    let peer = null;
    let peerData = null;
    let peerChunk = null;
    server = tls.createServer({ cert: CERT, key: KEY }, (sock) => {
        sock.on("error", () => {});
        peer = sock;
        // Manual promise (not events.once): once-wrapper removal goes
        // through a species-consulting splice, which is exactly the
        // gadget class under test here.
        peerData = new Promise((resolve) => {
            sock.on("data", (d) => { peerChunk = d; resolve(); });
        });
    });
    await listen(server, 0, "127.0.0.1");
    client = tls.connect({
        host: "127.0.0.1",
        port: server.address().port,
        ca: CERT,
        servername: "localhost",
    });
    client.on("error", () => {});
    await once(client, "secureConnect");
    for (let i = 0; i < 40 && !peerData; i++) await delay(25);
    assert.ok(peerData, "server peer must be established before poisoning");
    client.write("r4poison");
    installPoisons();

    let sniCallbackCode = null;
    let ticketLen = -1;
    let ticketAllZero = false;
    let cipherCount = -1;
    let detailedCn = null;
    let detailedIssuerCn = null;
    let received = null;
    let liteSecure = false;
    let liteCipherCount = -1;
    let liteDetailedCn = null;
    let litePeer = null;
    let liteClient = null;
    let liteServer = null;
    try {
        // SNICallback option rejection is documented existing behavior
        // and must remain a clean coded error under poison as well.
        try {
            tls.createServer({ cert: CERT, key: KEY, SNICallback: () => {} });
        } catch (err) {
            sniCallbackCode = err && err.code;
        }
        const server2 = tls.createServer(
            { cert: CERT, key: KEY, ticketKeys: new Uint8Array(48) },
            () => {},
        );
        server2.addContext("localhost", { cert: CERT, key: KEY });
        const keys = server2.getTicketKeys();
        ticketLen = keys.length;
        ticketAllZero = keys.every((b) => b === 0);
        cipherCount = tls.getCiphers().length;
        const detailed = client.getPeerCertificate(true);
        detailedCn = detailed.subject.CN;
        detailedIssuerCn = detailed.issuerCertificate.subject.CN;
        await peerData;
        if (Vael.engine === "vael-lite") {
            liteServer = tls.createServer(
                { cert: CERT, key: KEY, ticketKeys: new Uint8Array(48) },
                (sock) => { sock.on("error", () => {}); litePeer = sock; },
            );
            liteServer.addContext("localhost", { cert: CERT, key: KEY });
            // No listen callback and no events.once under poison:
            // both register once-wrappers whose removal splices
            // (species-consulting). Manual `on` promises instead.
            const liteListening = new Promise((resolve) => {
                liteServer.on("listening", resolve);
            });
            liteServer.listen(0, "127.0.0.1");
            await liteListening;
            liteClient = tls.connect({
                host: "127.0.0.1",
                port: liteServer.address().port,
                ca: CERT,
                servername: "localhost",
            });
            liteClient.on("error", () => {});
            const liteSecuredPromise = new Promise((resolve) => {
                liteClient.on("secureConnect", resolve);
            });
            await liteSecuredPromise;
            liteSecure = true;
            liteCipherCount = tls.getCiphers().length;
            liteDetailedCn = liteClient.getPeerCertificate(true).subject.CN;
        }
    } finally {
        restorePoisons();
    }
    received = peerChunk && peerChunk.toString();
    assert.strictEquals(sniCallbackCode, "ERR_NOT_IMPLEMENTED");
    assert.strictEquals(ticketLen, 48, "ticketKeys option must round-trip under poison");
    assert.strictEquals(ticketAllZero, true);
    assert.ok(cipherCount > 0, "getCiphers() must return the cipher list under poison");
    assert.strictEquals(detailedCn, "localhost");
    assert.strictEquals(detailedIssuerCn, "localhost", "detailed peer cert chain must resolve under poison");
    assert.strictEquals(received, "r4poison", "in-flight write must deliver under poison");
    if (Vael.engine === "vael-lite") {
        assert.strictEquals(liteSecure, true, "tls.connect must complete under species/push/from/iterator poisons on Lite");
        assert.ok(liteCipherCount > 0, "getCiphers() must work on the poisoned Lite connect");
        assert.strictEquals(liteDetailedCn, "localhost");
    }
    if (liteClient) liteClient.destroy();
    if (litePeer) litePeer.destroy();
    if (liteServer) await closeServer(liteServer);
    client.destroy();
    if (peer) peer.destroy();
    await closeServer(server);
});

test("R5-M1 Object.prototype.rejectUnauthorized=false does not disable tls.connect fail-closed verification", async () => {
    const server = tls.createServer({ cert: CERT, key: KEY });
    await listen(server, 0, "127.0.0.1");
    const port = server.address().port;
    const savedDesc = Object.getOwnPropertyDescriptor(Object.prototype, "rejectUnauthorized");
    let client = null;
    let outcome = null;
    try {
        // Data-property pollution: a plain `{}` options bag (or merged
        // params built by spread into one) would inherit `false` here
        // and silently disable verification of the self-signed cert.
        Object.prototype.rejectUnauthorized = false;
        outcome = await new Promise((resolve) => {
            client = tls.connect({ host: "127.0.0.1", port, servername: "localhost" });
            client.once("secureConnect", () => resolve("secureConnect"));
            client.once("error", () => resolve("error"));
            setTimeout(() => resolve("timeout"), 5000).unref?.();
        });
    } finally {
        if (savedDesc) Object.defineProperty(Object.prototype, "rejectUnauthorized", savedDesc);
        else delete Object.prototype.rejectUnauthorized;
    }
    assert.strictEquals(outcome, "error", "untrusted cert must still fail closed under Object.prototype pollution");
    assert.strictEquals(client.authorized, false);
    client.destroy();
    await closeServer(server);
});

test("R5-M1 Object.prototype setters on key/passphrase/host/port are never invoked", async () => {
    const plain = net.createServer((sock) => { ignoreTeardownError(sock); sock.end("ok"); });
    await listen(plain, 0, "127.0.0.1");
    const plainPort = plain.address().port;
    const server = tls.createServer({ cert: CERT, key: KEY }, (sock) => { ignoreTeardownError(sock); });
    await listen(server, 0, "127.0.0.1");
    const tlsPort = server.address().port;
    const keys = ["key", "passphrase", "host", "port", "rejectUnauthorized", "ca", "ticketKeys"];
    const saved = [];
    let setterCalls = 0;
    let tlsClient = null;
    let plainClient = null;
    try {
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            saved.push([key, Object.getOwnPropertyDescriptor(Object.prototype, key)]);
            Object.defineProperty(Object.prototype, key, {
                configurable: true,
                enumerable: false,
                get() { return undefined; },
                set() { setterCalls++; },
            });
        }
        // Synchronous constructions only under the accessor poison; every
        // option write must land on a null-prototype bag via
        // defineDataProp, never through Object.prototype setters.
        const ctx = tls.createSecureContext({ cert: CERT, key: KEY, passphrase: "unused" });
        assert.ok(ctx);
        const extra = tls.createServer({ cert: CERT, key: KEY });
        extra.setSecureContext({ cert: CERT, key: KEY });
        tlsClient = tls.connect({
            host: "127.0.0.1", port: tlsPort, ca: CERT, servername: "localhost", rejectUnauthorized: false,
        });
        tlsClient.on("error", () => {});
        plainClient = net.connect({ port: plainPort, host: "127.0.0.1" });
        plainClient.on("error", () => {});
        const extraServer = extra;
        extraServer.close(() => {});
    } finally {
        for (let i = 0; i < saved.length; i++) {
            const [key, desc] = saved[i];
            if (desc) Object.defineProperty(Object.prototype, key, desc);
            else delete Object.prototype[key];
        }
    }
    assert.strictEquals(setterCalls, 0, "Object.prototype option setters must never fire");
    if (tlsClient) tlsClient.destroy();
    if (plainClient) plainClient.destroy();
    await closeServer(server);
    await closeServer(plain);
});

test("R5-M2 poisoning Map.prototype.set does not intercept server.addContext", async () => {
    const server = tls.createServer({ cert: CERT, key: KEY }, (sock) => { ignoreTeardownError(sock); });
    const origSet = Map.prototype.set;
    let poisonCalls = 0;
    try {
        Map.prototype.set = function () { poisonCalls++; throw new Error("poisoned Map.prototype.set"); };
        server.addContext("localhost", { cert: CERT, key: KEY });
    } finally {
        Map.prototype.set = origSet;
    }
    assert.strictEquals(poisonCalls, 0, "addContext must use the boot-captured Map set intrinsic");
    await listen(server, 0, "127.0.0.1");
    const client = tls.connect({
        host: "127.0.0.1",
        port: server.address().port,
        ca: CERT,
        servername: "localhost",
    });
    client.on("error", () => {});
    await once(client, "secureConnect");
    client.destroy();
    await closeServer(server);
});

test("R5-M2 RegExp replace/match and Array iterator poisons do not break encrypted-key decrypt or getPeerCertificate().raw", async () => {
    const server = tls.createServer({ cert: CERT, key: KEY }, (sock) => { ignoreTeardownError(sock); });
    await listen(server, 0, "127.0.0.1");
    const client = tls.connect({
        host: "127.0.0.1",
        port: server.address().port,
        ca: CERT,
        servername: "localhost",
    });
    client.on("error", () => {});
    await once(client, "secureConnect");
    const savedReplace = RegExp.prototype[Symbol.replace];
    const savedMatch = RegExp.prototype[Symbol.match];
    const savedArrayIterator = Array.prototype[Symbol.iterator];
    let ctx = null;
    let legacyCtx = null;
    let rawIsUint8 = false;
    let rawLength = 0;
    try {
        RegExp.prototype[Symbol.replace] = () => { throw new Error("poisoned RegExp replace"); };
        RegExp.prototype[Symbol.match] = () => { throw new Error("poisoned RegExp match"); };
        Array.prototype[Symbol.iterator] = () => { throw new Error("poisoned Array iterator"); };
        // PKCS#8 encrypted key and legacy DEK-Info key decrypt with
        // char/indexOf-based PEM parsing only.
        ctx = tls.createSecureContext({ cert: CERT, key: ENC_KEY, passphrase: PASSPHRASE });
        legacyCtx = tls.createSecureContext({ cert: CERT, key: LEGACY_ENC_KEY, passphrase: PASSPHRASE });
        // First (uncached) getPeerCertificate call converts the host's
        // plain-array `raw` via an indexed boot-Uint8Array copy.
        const cert = client.getPeerCertificate();
        rawIsUint8 = cert.raw instanceof Uint8Array;
        rawLength = cert.raw ? cert.raw.length : 0;
    } finally {
        RegExp.prototype[Symbol.replace] = savedReplace;
        RegExp.prototype[Symbol.match] = savedMatch;
        Array.prototype[Symbol.iterator] = savedArrayIterator;
    }
    assert.ok(ctx, "PKCS#8 encrypted key must decrypt under RegExp/Array-iterator poison");
    assert.ok(legacyCtx, "legacy DEK-Info encrypted key must decrypt under RegExp/Array-iterator poison");
    assert.strictEquals(rawIsUint8, true, "getPeerCertificate().raw must be a Uint8Array built without Array iterator");
    assert.ok(rawLength > 0, "getPeerCertificate().raw must carry the peer cert bytes");
    client.destroy();
    await closeServer(server);
});

test("R2 setup-error onConnected: ERR_STREAM_DESTROYED destroys silently, other errors emit error", async () => {
    const origRefresh = net.Socket.prototype._refreshAddresses;
    assert.strictEquals(typeof origRefresh, "function");
    const runClientCase = async (makeErr) => {
        let serverSocket = null;
        const server = net.createServer((sock) => {
            sock.on("error", () => {});
            serverSocket = sock;
            sock.end("ok");
        });
        await listen(server, 0, "127.0.0.1");
        const events = { connect: 0, errors: [], close: 0 };
        let client = null;
        let thrown = false;
        try {
            net.Socket.prototype._refreshAddresses = function () {
                if (this === client && !thrown) { thrown = true; throw makeErr(); }
                return origRefresh.call(this);
            };
            client = net.connect(server.address().port, "127.0.0.1");
            client.on("connect", () => { events.connect++; });
            client.on("error", (err) => { events.errors.push(err); });
            client.on("close", () => { events.close++; });
            for (let i = 0; i < 80 && events.close === 0; i++) await delay(25);
            assert.ok(thrown, "onConnected setup wrapper must throw once");
            assert.ok(events.close > 0, "client must close after setup error");
            assert.strictEquals(client.destroyed, true);
            return events;
        } finally {
            net.Socket.prototype._refreshAddresses = origRefresh;
            if (client) client.destroy();
            if (serverSocket) serverSocket.destroy();
            await closeServer(server);
        }
    };
    const destroyedEvents = await runClientCase(
        () => Object.assign(new Error("closed"), { code: "ERR_STREAM_DESTROYED" }),
    );
    assert.strictEquals(destroyedEvents.connect, 0);
    assert.strictEquals(destroyedEvents.errors.length, 0);
    const boomEvents = await runClientCase(() => new Error("boom-setup"));
    assert.strictEquals(boomEvents.connect, 0);
    assert.strictEquals(boomEvents.errors.length, 1);
    assert.strictEquals(boomEvents.errors[0].message, "boom-setup");
});

test("R2 setup-error _acceptLoop: ERR_STREAM_DESTROYED is silent, other errors emit server error, server keeps accepting", async () => {
    const origRefresh = net.Socket.prototype._refreshAddresses;
    assert.strictEquals(typeof origRefresh, "function");
    const runServerCase = async (makeErr) => {
        const connections = [];
        const errors = [];
        const server = net.createServer();
        server.on("connection", (sock) => {
            sock.on("error", () => {});
            connections.push(sock);
            sock.end("ok");
        });
        server.on("error", (err) => { errors.push(err); });
        await listen(server, 0, "127.0.0.1");
        const port = server.address().port;
        const clientSockets = new Set();
        let thrown = false;
        const connectClient = () => {
            const c = net.connect(port, "127.0.0.1");
            clientSockets.add(c);
            c.on("error", () => {});
            c.on("data", () => {});
            return c;
        };
        let first = null;
        let second = null;
        try {
            net.Socket.prototype._refreshAddresses = function () {
                if (!clientSockets.has(this) && !thrown) { thrown = true; throw makeErr(); }
                return origRefresh.call(this);
            };
            first = connectClient();
            for (let i = 0; i < 80 && !thrown; i++) await delay(25);
            assert.ok(thrown, "_acceptLoop setup wrapper must throw once");
            await delay(150);
            const snapshot = { connections: connections.length, errors: errors.slice() };
            net.Socket.prototype._refreshAddresses = origRefresh;
            second = connectClient();
            const body = once(second, "data");
            await once(second, "connect");
            for (let i = 0; i < 80 && connections.length < 1; i++) await delay(25);
            assert.strictEquals(connections.length, 1, "server must accept a subsequent normal connection");
            assert.strictEquals((await body)[0].toString(), "ok");
            second.destroy();
            first.destroy();
            return snapshot;
        } finally {
            net.Socket.prototype._refreshAddresses = origRefresh;
            if (second) second.destroy();
            if (first) first.destroy();
            for (const sock of connections) sock.destroy();
            await closeServer(server);
        }
    };
    const destroyedSnapshot = await runServerCase(
        () => Object.assign(new Error("closed"), { code: "ERR_STREAM_DESTROYED" }),
    );
    assert.strictEquals(destroyedSnapshot.connections, 0);
    assert.strictEquals(destroyedSnapshot.errors.length, 0);
    const boomSnapshot = await runServerCase(() => new Error("boom-setup"));
    assert.strictEquals(boomSnapshot.connections, 0);
    assert.strictEquals(boomSnapshot.errors.length, 1);
    assert.strictEquals(boomSnapshot.errors[0].message, "boom-setup");
});
