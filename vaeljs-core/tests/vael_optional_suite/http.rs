//! Integration tests for `vael:http` (both enabled and `--no-default-features`).

use std::fs;

use vaeljs_core::Runtime;

fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("vael:http assertions");
}

#[cfg(not(feature = "vael-http"))]
#[test]
fn vael_http_is_refused_when_feature_disabled() {
    run_js(
        r#"
if (Vael.getBuiltInModulesList().includes("vael:http")) {
    throw new Error("vael:http must not appear in getBuiltInModulesList when disabled");
}
if (Vael.getBuiltInModule("vael:http") !== undefined) {
    throw new Error("Vael.getBuiltInModule('vael:http') must be undefined when disabled");
}
if ("__vaelInspectWebResponseBody" in globalThis) {
    throw new Error("__vaelInspectWebResponseBody must never leak on globalThis when vael:http is disabled");
}
if (globalThis.__vaelHttpBootstrap && "inspectWebResponseBody" in globalThis.__vaelHttpBootstrap) {
    throw new Error("inspectWebResponseBody must not be exposed on __vaelHttpBootstrap when vael:http is disabled");
}
let imported = false;
try {
    await import("vael:http");
    imported = true;
} catch (err) {
    if (!(err instanceof TypeError)) throw err;
}
if (imported) {
    throw new Error("import('vael:http') must fail when vael-http feature is disabled");
}
"#,
    );
}

#[cfg(feature = "vael-http")]
mod enabled {
    use super::run_js;
    use std::fs;
    use std::io::{Read as _, Write as _};
    use std::net::TcpStream;
    use std::time::{Duration, Instant};
    use vaeljs_core::Runtime;

    #[test]
    fn servemux_routing_groups_middleware_fetch_and_builders() {
        run_js(
            r#"
import assert from "vael:assert";
import * as http from "vael:http";
import {
    ServeMux,
    createRouter,
    response,
    json,
    html,
    text,
    redirect,
    noContent,
    setCookie,
    HttpError,
    httpError,
    badRequest,
    unauthorized,
    forbidden,
    notFound,
    conflict,
    methodNotAllowed,
    recover,
    requestId,
    logger,
    securityHeaders,
    cors,
    compose,
    parseCookies,
    formatSetCookie,
} from "vael:http";

const reg = Vael.getBuiltInModule("vael:http");
assert.strictEquals(http.createRouter, reg.createRouter);
assert.strictEquals(http.ServeMux, reg.ServeMux);

// Response builders & immutability
const r1 = json({ hello: "world" }, { status: 201, headers: { "X-Custom": "abc" } });
assert.strictEquals(r1.status, 201);
assert.strictEquals(r1.header("content-type"), "application/json; charset=utf-8");
assert.strictEquals(r1.header("X-Custom"), "abc");
assert.equals(r1.json(), { hello: "world" });

const r2 = setCookie(r1, {
    name: "sid",
    value: "tok123",
    path: "/",
    httpOnly: true,
    secure: true,
    sameSite: "Strict",
});
const r3 = setCookie(r2, { name: "prefs", value: "dark", maxAge: 3600 });
assert.strictEquals(r1.headerValues("set-cookie").length, 0);
assert.equals(r2.headerValues("set-cookie"), [
    "sid=tok123; Path=/; HttpOnly; Secure; SameSite=Strict",
]);
assert.equals(r3.headerValues("set-cookie"), [
    "sid=tok123; Path=/; HttpOnly; Secure; SameSite=Strict",
    "prefs=dark; Max-Age=3600; HttpOnly; SameSite=Lax",
]);

assert.strictEquals(html("<h1>Hi</h1>").header("content-type"), "text/html; charset=utf-8");
assert.strictEquals(text("ok").header("content-type"), "text/plain; charset=utf-8");
const redir = redirect("/login", 307);
assert.strictEquals(redir.status, 307);
assert.strictEquals(redir.header("location"), "/login");
assert.strictEquals(redirect("/home").status, 302);
assert.strictEquals(noContent().status, 204);

// CRLF / invalid cookie / header rejection
assert.throws(() => response("x", { headers: { "Bad\r\nHeader": "1" } }));
assert.throws(() => response("x", { headers: { "x-test": "bad\r\nEvil: 1" } }));
assert.throws(() => redirect("/ok\r\nSet-Cookie: pwn=1"));
assert.throws(() => setCookie(r1, { name: "a", value: "1", sameSite: "None", secure: false }));
assert.throws(() => formatSetCookie({ name: "a", value: "bad;val" }));
assert.equals(parseCookies("session=xyz; theme=\"light\""), {
    __proto__: null,
    session: "xyz",
    theme: "light",
});
assert.strictEquals(Object.getPrototypeOf(parseCookies("a=1")), null);

// ServeMux + Go 1.22+ patterns + groups + middleware + fetch
const logs = [];
const recoveredErrors = [];
const mux = createRouter();
assert.ok(mux instanceof ServeMux);

mux.use(
    recover({
        onError(err) {
            recoveredErrors.push(err);
        },
    }),
    requestId(),
    logger({
        sink(entry) {
            logs.push(entry);
        },
    }),
    securityHeaders(),
    cors({ origin: ["https://app.example"], credentials: true }),
);

mux
    .get("/users/{id}", (req, ctx) =>
        json({
            route: "param",
            id: req.param("id"),
            ctxId: ctx.params.id,
            q: req.query.get("tab"),
            tags: req.query.getAll("tag"),
            cookie: req.cookies.sid,
            rid: ctx.state.requestId,
        }),
    )
    .get("/users/me", () => json({ route: "literal" }))
    .handle("/files/{path...}", (req) => text(`file:${req.param("path")}`))
    .post("/echo", async (req) => {
        const body = await req.json();
        return json({ got: body, ct: req.header("Content-Type") });
    })
    .put("/form", async (req) => {
        const form = await req.form();
        return json({ name: form.get("name"), items: form.getAll("item") });
    })
    .patch("/item", () => text("patched"))
    .delete("/item", () => noContent())
    .get("/boom-http", () => {
        throw notFound("user missing");
    })
    .get("/boom-unexpected", () => {
        throw new Error("SECRET_DB_PASSWORD_LEAK");
    });

mux.group("/api", (api) => {
    api.use((next) => async (req, ctx) => {
        if (req.header("authorization") !== "Bearer secret") {
            throw unauthorized("missing token");
        }
        ctx.state.role = "admin";
        return next(req, ctx);
    });
    api.get("/profile", (_req, ctx) => json({ role: ctx.state.role }));
    api.group("/v2", (v2) => {
        v2.use((next) => async (req, ctx) => {
            const res = await next(req, ctx);
            return response(res.body, {
                status: res.status,
                headers: { ...res.headers, "x-api-version": "2" },
            });
        });
        v2.get("/status", (_req, ctx) => json({ ok: true, role: ctx.state.role }));
    });
});

// Literal beats {id}
const meRes = await mux.fetch("/users/me");
assert.strictEquals(meRes.status, 200);
assert.equals(meRes.json(), { route: "literal" });
assert.strictEquals(meRes.header("x-content-type-options"), "nosniff");
assert.strictEquals(meRes.header("x-frame-options"), "DENY");
assert.strictEquals(meRes.header("referrer-policy"), "no-referrer");
assert.ok(typeof meRes.header("x-request-id") === "string" && meRes.header("x-request-id").length > 0);

// Params, query, cookies, request-id propagation
const userRes = await mux.fetch("/users/alice%20smith?tab=info&tag=a&tag=b", {
    headers: {
        Cookie: "sid=s42",
        "X-Request-Id": "req-123_abc",
    },
});
assert.strictEquals(userRes.status, 200);
assert.strictEquals(userRes.header("x-request-id"), "req-123_abc");
assert.equals(userRes.json(), {
    route: "param",
    id: "alice smith",
    ctxId: "alice smith",
    q: "info",
    tags: ["a", "b"],
    cookie: "s42",
    rid: "req-123_abc",
});

// Wildcard
const fileRes = await mux.fetch("/files/docs/2026/guide.md");
assert.strictEquals(fileRes.status, 200);
assert.strictEquals(fileRes.text(), "file:docs/2026/guide.md");

// HEAD automatic fallback & 405 Allow
const headRes = await mux.fetch("/users/42", { method: "HEAD" });
assert.strictEquals(headRes.status, 200);

const wrongMethod = await mux.fetch("/users/42", {
    method: "POST",
    headers: { Accept: "application/json" },
});
assert.strictEquals(wrongMethod.status, 405);
assert.strictEquals(wrongMethod.header("allow"), "GET, HEAD");
assert.strictEquals(wrongMethod.json().status, 405);

// 404
const missing = await mux.fetch("/nope");
assert.strictEquals(missing.status, 404);

// JSON POST & form PUT
const echoRes = await mux.fetch("/echo", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ n: 7 }),
});
assert.strictEquals(echoRes.status, 200);
assert.equals(echoRes.json(), { got: { n: 7 }, ct: "application/json" });

const badJsonRes = await mux.fetch("/echo", {
    method: "POST",
    headers: { Accept: "application/json" },
    body: "{not-json",
});
assert.strictEquals(badJsonRes.status, 400);
assert.strictEquals(badJsonRes.json().code, "VAEL_HTTP_INVALID_JSON");

const formRes = await mux.fetch("/form", {
    method: "PUT",
    body: "name=hello+world&item=x&item=y",
});
assert.equals(formRes.json(), { name: "hello world", items: ["x", "y"] });

// HttpError & recover()
const httpErrRes = await mux.fetch("/boom-http", {
    headers: { Accept: "application/json" },
});
assert.strictEquals(httpErrRes.status, 404);
assert.equals(httpErrRes.json(), {
    error: "user missing",
    status: 404,
    code: "VAEL_HTTP_NOT_FOUND",
});

const unexpRes = await mux.fetch("/boom-unexpected", {
    headers: { Accept: "application/json" },
});
assert.strictEquals(unexpRes.status, 500);
assert.ok(!unexpRes.text().includes("SECRET_DB_PASSWORD_LEAK"));
assert.strictEquals(recoveredErrors.length, 1);

// Group-local middleware & nested group
const unauth = await mux.fetch("/api/profile", { headers: { Accept: "application/json" } });
assert.strictEquals(unauth.status, 401);

const authOk = await mux.fetch("/api/v2/status", {
    headers: { Authorization: "Bearer secret" },
});
assert.strictEquals(authOk.status, 200);
assert.strictEquals(authOk.header("x-api-version"), "2");
assert.equals(authOk.json(), { ok: true, role: "admin" });

// CORS preflight & origin header
const preflight = await mux.fetch("/api/profile", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "GET",
    },
});
assert.strictEquals(preflight.status, 204);
assert.strictEquals(preflight.header("access-control-allow-origin"), "https://app.example");
assert.strictEquals(preflight.header("access-control-allow-credentials"), "true");
assert.strictEquals(preflight.header("vary"), "Origin");

// compose left-to-right order
const trace = [];
const mwA = (next) => async (req, ctx) => {
    trace.push("A1");
    const r = await next(req, ctx);
    trace.push("A2");
    return r;
};
const mwB = (next) => async (req, ctx) => {
    trace.push("B1");
    const r = await next(req, ctx);
    trace.push("B2");
    return r;
};
const composed = compose(mwA, mwB)(() => {
    trace.push("H");
    return text("ok");
});
await composed({ method: "GET", url: "/", path: "/" }, { state: {} });
assert.equals(trace, ["A1", "B1", "H", "B2", "A2"]);

// Error factories sanity
assert.ok(httpError(418, "teapot") instanceof HttpError);
assert.strictEquals(badRequest().status, 400);
assert.strictEquals(forbidden().status, 403);
assert.strictEquals(conflict().status, 409);
assert.strictEquals(methodNotAllowed(["GET"]).headers.allow, "GET");

assert.ok(logs.length >= 10);
"#,
        );
    }

    #[test]
    fn static_files_serves_mime_types_and_blocks_traversal_and_symlink_escape() {
        let dir = tempfile::tempdir().expect("temp dir");
        let assets = dir.path().join("assets");
        let sub = assets.join("sub");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&sub).expect("create assets/sub");
        fs::create_dir_all(&outside).expect("create outside");

        fs::write(assets.join("index.html"), "<h1>Home</h1>").expect("write index.html");
        fs::write(assets.join("app.mjs"), "export const x = 1;").expect("write app.mjs");
        fs::write(sub.join("data.json"), "{\"ok\":true}").expect("write data.json");
        fs::write(outside.join("secret.txt"), "TOP_SECRET").expect("write secret.txt");

        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.join("secret.txt"), assets.join("escape.txt"))
            .expect("create symlink escape");

        let entry = dir.path().join("main.js");
        let assets_lit = serde_json::to_string(assets.to_str().expect("UTF-8 path")).unwrap();
        let is_unix = cfg!(unix);

        let js = format!(
            r#"
import assert from "vael:assert";
import {{ createRouter }} from "vael:http";

const mux = createRouter().static("/assets", {assets_lit});

const rootRes = await mux.fetch("/assets");
assert.strictEquals(rootRes.status, 200);
assert.strictEquals(rootRes.header("content-type"), "text/html; charset=utf-8");
assert.strictEquals(rootRes.text(), "<h1>Home</h1>");

const slashRes = await mux.fetch("/assets/");
assert.strictEquals(slashRes.status, 200);
assert.strictEquals(slashRes.text(), "<h1>Home</h1>");

const jsRes = await mux.fetch("/assets/app.mjs");
assert.strictEquals(jsRes.status, 200);
assert.strictEquals(jsRes.header("content-type"), "text/javascript; charset=utf-8");

const nestedRes = await mux.fetch("/assets/sub/data.json");
assert.strictEquals(nestedRes.status, 200);
assert.strictEquals(nestedRes.header("content-type"), "application/json");
assert.equals(nestedRes.json(), {{ ok: true }});

const missingRes = await mux.fetch("/assets/does-not-exist.txt");
assert.strictEquals(missingRes.status, 404);

const postRes = await mux.fetch("/assets/app.mjs", {{ method: "POST" }});
assert.strictEquals(postRes.status, 405);
assert.strictEquals(postRes.header("allow"), "GET, HEAD");

for (const badPath of [
    "/assets/../outside/secret.txt",
    "/assets/%2e%2e/outside/secret.txt",
    "/assets/..%2foutside/secret.txt",
]) {{
    const badRes = await mux.fetch(badPath);
    assert.ok(badRes.status === 400 || badRes.status === 404, `expected 400/404 for ${{badPath}}, got ${{badRes.status}}`);
    assert.ok(!badRes.text().includes("TOP_SECRET"));
}}

if ({is_unix}) {{
    const escRes = await mux.fetch("/assets/escape.txt");
    assert.ok(escRes.status === 400 || escRes.status === 404, `expected 400/404 for symlink escape, got ${{escRes.status}}`);
    assert.ok(!escRes.text().includes("TOP_SECRET"));
}}
"#
        );

        fs::write(&entry, js).expect("write main.js");
        let mut runtime = Runtime::new().expect("runtime");
        runtime.run_file(&entry).expect("static assertions");
    }

    fn send_raw_http(addr: &str, raw_request: &str) -> String {
        let mut stream = TcpStream::connect(addr).expect("connect to live vael:http server");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set read timeout");
        stream
            .write_all(raw_request.as_bytes())
            .expect("write HTTP request");
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).expect("read HTTP response");
        String::from_utf8_lossy(&buf).into_owned()
    }

    #[test]
    fn live_hyper_tcp_server_handles_requests_limits_crlf_and_clean_close() {
        let dir = tempfile::tempdir().expect("temp dir");
        let assets = dir.path().join("public");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&assets).expect("create public");
        fs::create_dir_all(&outside).expect("create outside");
        fs::write(assets.join("hello.txt"), "hello-static").expect("write hello.txt");
        fs::write(outside.join("secret.txt"), "TOP_SECRET").expect("write secret.txt");

        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.join("secret.txt"), assets.join("escape.txt"))
            .expect("create symlink");

        let ready_file = dir.path().join("server.addr");
        let entry = dir.path().join("server.js");

        let js = format!(
            r#"
import {{ writeTextFileSync as writeTextFile }} from "vael:fs";
import {{
    createRouter,
    json,
    text,
    setCookie,
    recover,
    requestId,
    securityHeaders,
    serve,
}} from "vael:http";

const mux = createRouter()
    .use(recover(), requestId(), securityHeaders())
    .get("/users/{{id}}", (req, ctx) =>
        json({{
            id: req.param("id"),
            q: req.query.get("q"),
            cookie: req.cookies.sid ?? null,
            requestId: ctx.state.requestId,
        }})
    )
    .post("/echo", async (req) => {{
        const data = await req.json();
        return json({{ echoed: data }});
    }})
    .get("/cookies", () => {{
        let res = text("ok");
        res = setCookie(res, {{ name: "a", value: "1", httpOnly: true }});
        res = setCookie(res, {{ name: "b", value: "2", path: "/" }});
        return res;
    }})
    .static("/assets", {assets_path});

let server;
mux.post("/shutdown", () => {{
    // Schedule close right after returning this response.
    Promise.resolve().then(() => server.close());
    return json({{ closing: true }});
}});

server = serve({{ host: "127.0.0.1", port: 0, maxBodyBytes: 64 }}, mux);
writeTextFile({ready_path}, server.addr);
await server.finished;
"#,
            assets_path = serde_json::to_string(assets.to_str().unwrap()).unwrap(),
            ready_path = serde_json::to_string(ready_file.to_str().unwrap()).unwrap(),
        );

        fs::write(&entry, js).expect("write server.js");

        let handle = std::thread::spawn(move || {
            let mut runtime = Runtime::new().expect("runtime");
            runtime.run_file(&entry).expect("live server run_file");
        });

        // Wait for ready_file to appear with non-empty addr.
        let deadline = Instant::now() + Duration::from_secs(10);
        let addr = loop {
            if let Ok(contents) = fs::read_to_string(&ready_file)
                && !contents.trim().is_empty()
            {
                break contents.trim().to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for server ready"
            );
            std::thread::sleep(Duration::from_millis(10));
        };

        // 1. GET with path param, query, cookies
        let resp1 = send_raw_http(
            &addr,
            "GET /users/42?q=rust HTTP/1.1\r\nHost: localhost\r\nCookie: sid=abc\r\nConnection: close\r\n\r\n",
        );
        assert!(resp1.starts_with("HTTP/1.1 200 OK\r\n"), "{resp1}");
        assert!(resp1.contains("x-content-type-options: nosniff"), "{resp1}");
        assert!(resp1.contains("x-request-id:"), "{resp1}");
        assert!(resp1.contains(r#""id":"42""#), "{resp1}");
        assert!(resp1.contains(r#""q":"rust""#), "{resp1}");
        assert!(resp1.contains(r#""cookie":"abc""#), "{resp1}");

        // 2. POST JSON body
        let body = r#"{"msg":"hi"}"#;
        let req2 = format!(
            "POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let resp2 = send_raw_http(&addr, &req2);
        assert!(resp2.starts_with("HTTP/1.1 200 OK\r\n"), "{resp2}");
        assert!(resp2.contains(r#"{"echoed":{"msg":"hi"}}"#), "{resp2}");

        // 3. Multiple Set-Cookie headers
        let resp3 = send_raw_http(
            &addr,
            "GET /cookies HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(resp3.starts_with("HTTP/1.1 200 OK\r\n"), "{resp3}");
        assert!(
            resp3.contains("set-cookie: a=1; HttpOnly; SameSite=Lax\r\n"),
            "{resp3}"
        );
        assert!(
            resp3.contains("set-cookie: b=2; Path=/; HttpOnly; SameSite=Lax\r\n"),
            "{resp3}"
        );

        // 4. Static file serving + traversal/symlink rejection
        let resp4 = send_raw_http(
            &addr,
            "GET /assets/hello.txt HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(resp4.starts_with("HTTP/1.1 200 OK\r\n"), "{resp4}");
        assert!(resp4.ends_with("hello-static"), "{resp4}");

        let resp_trav = send_raw_http(
            &addr,
            "GET /assets/%2e%2e/outside/secret.txt HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            resp_trav.starts_with("HTTP/1.1 400 Bad Request\r\n"),
            "{resp_trav}"
        );
        assert!(!resp_trav.contains("TOP_SECRET"), "{resp_trav}");

        #[cfg(unix)]
        {
            let resp_sym = send_raw_http(
                &addr,
                "GET /assets/escape.txt HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            );
            assert!(
                resp_sym.starts_with("HTTP/1.1 400 Bad Request\r\n"),
                "{resp_sym}"
            );
            assert!(!resp_sym.contains("TOP_SECRET"), "{resp_sym}");
        }

        // 5. Oversized body (> 64 bytes) -> 413 Payload Too Large
        let big = "x".repeat(128);
        let req_big = format!(
            "POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            big.len(),
            big
        );
        let resp_big = send_raw_http(&addr, &req_big);
        assert!(
            resp_big.starts_with("HTTP/1.1 413 Payload Too Large\r\n"),
            "{resp_big}"
        );

        // 6. Malformed header / CRLF rejection by Hyper parser -> 400 Bad Request
        let resp_bad = send_raw_http(
            &addr,
            "GET /users/1 HTTP/1.1\r\nHost: localhost\r\nBad Header: nope\r\nConnection: close\r\n\r\n",
        );
        assert!(
            resp_bad.starts_with("HTTP/1.1 400 Bad Request\r\n"),
            "{resp_bad}"
        );

        // 7. Clean shutdown
        let resp_shut = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(resp_shut.starts_with("HTTP/1.1 200 OK\r\n"), "{resp_shut}");
        assert!(resp_shut.contains(r#""closing":true"#), "{resp_shut}");

        handle.join().expect("server thread must exit cleanly");

        // Port must be released immediately after server.close().
        assert!(
            TcpStream::connect(&addr).is_err(),
            "listener port {addr} should be closed after server.close()"
        );
    }

    #[test]
    fn live_server_accepts_plain_handler_and_abort_signal() {
        let dir = tempfile::tempdir().expect("temp dir");
        let ready_file = dir.path().join("handler.addr");
        let entry = dir.path().join("handler.js");

        let js = format!(
            r#"
import {{ writeTextFileSync as writeTextFile }} from "vael:fs";
import {{ serve, text }} from "vael:http";

let abortCb = null;
const signal = {{
    aborted: false,
    addEventListener(type, fn) {{
        if (type === "abort") abortCb = fn;
    }},
    removeEventListener() {{}},
}};

const server = serve(
    {{ host: "127.0.0.1", port: 0, signal }},
    (req) => {{
        if (req.path === "/abort") {{
            signal.aborted = true;
            if (abortCb) abortCb();
        }}
        return text(`raw:${{req.method}}:${{req.path}}`);
    }},
);
writeTextFile({ready_path}, server.addr);
await server.finished;
"#,
            ready_path = serde_json::to_string(ready_file.to_str().unwrap()).unwrap(),
        );
        fs::write(&entry, js).expect("write handler.js");

        let handle = std::thread::spawn(move || {
            let mut runtime = Runtime::new().expect("runtime");
            runtime.run_file(&entry).expect("plain handler run_file");
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        let addr = loop {
            if let Ok(contents) = fs::read_to_string(&ready_file)
                && !contents.trim().is_empty()
            {
                break contents.trim().to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for handler server"
            );
            std::thread::sleep(Duration::from_millis(10));
        };

        let resp1 = send_raw_http(
            &addr,
            "GET /hello HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(resp1.starts_with("HTTP/1.1 200 OK\r\n"), "{resp1}");
        assert!(resp1.ends_with("raw:GET:/hello"), "{resp1}");

        let resp2 = send_raw_http(
            &addr,
            "POST /abort HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(resp2.starts_with("HTTP/1.1 200 OK\r\n"), "{resp2}");
        assert!(resp2.ends_with("raw:POST:/abort"), "{resp2}");

        handle.join().expect("handler server thread exited cleanly");
    }

    #[test]
    fn live_server_dispatches_concurrent_async_handlers_and_async_dispose() {
        let dir = tempfile::tempdir().expect("temp dir");
        let ready_file = dir.path().join("concurrent.addr");
        let entry = dir.path().join("concurrent.js");

        let js = format!(
            r#"
import {{ writeTextFileSync as writeTextFile }} from "vael:fs";
import {{ createRouter, serve, text }} from "vael:http";

let releaseSlow;
const slowGate = new Promise((resolve) => {{
    releaseSlow = resolve;
}});

const mux = createRouter()
    .get("/slow", async () => {{
        await slowGate;
        return text("slow-done");
    }})
    .get("/fast", () => {{
        releaseSlow();
        return text("fast-done");
    }});

const server = serve({{ host: "127.0.0.1", port: 0 }}, mux);
writeTextFile({ready_path}, server.addr);

// Close once both requests have been served; verify Symbol.asyncDispose exists.
if (typeof server[Symbol.asyncDispose] !== "function") {{
    throw new Error("missing Symbol.asyncDispose");
}}
await slowGate;
await server[Symbol.asyncDispose]();
await server.finished;
"#,
            ready_path = serde_json::to_string(ready_file.to_str().unwrap()).unwrap(),
        );
        fs::write(&entry, js).expect("write concurrent.js");

        let handle = std::thread::spawn(move || {
            let mut runtime = Runtime::new().expect("runtime");
            runtime
                .run_file(&entry)
                .expect("concurrent server run_file");
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        let addr = loop {
            if let Ok(contents) = fs::read_to_string(&ready_file)
                && !contents.trim().is_empty()
            {
                break contents.trim().to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for concurrent server"
            );
            std::thread::sleep(Duration::from_millis(10));
        };

        let addr_slow = addr.clone();
        let slow_thread = std::thread::spawn(move || {
            send_raw_http(
                &addr_slow,
                "GET /slow HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            )
        });

        // Wait briefly so /slow enters the JS handler and awaits slowGate before /fast runs.
        std::thread::sleep(Duration::from_millis(30));

        let fast_resp = send_raw_http(
            &addr,
            "GET /fast HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(fast_resp.starts_with("HTTP/1.1 200 OK\r\n"), "{fast_resp}");
        assert!(fast_resp.ends_with("fast-done"), "{fast_resp}");

        let slow_resp = slow_thread.join().expect("slow thread");
        assert!(slow_resp.starts_with("HTTP/1.1 200 OK\r\n"), "{slow_resp}");
        assert!(slow_resp.ends_with("slow-done"), "{slow_resp}");

        handle.join().expect("concurrent server exited cleanly");
    }

    #[test]
    fn regression_cors_prototype_pollution_rab_and_serve_validation() {
        run_js(
            r#"
import assert from "vael:assert";
import {
    createRouter,
    response,
    json,
    text,
    httpError,
    HttpError,
    cors,
    logger,
    serve,
    parseCookies,
} from "vael:http";

// 1. cors({ origin: "*", credentials: true }) must throw TypeError at setup.
assert.throws(
    () => cors({ origin: "*", credentials: true }),
    TypeError,
);
assert.throws(
    () => cors({ credentials: true }),
    TypeError,
);

// 2. Dynamic/restricted cors() must emit Vary: Origin even when allowedOrigin is null.
const restrictedMux = createRouter()
    .use(cors({ origin: ["https://allowed.example"], credentials: true }))
    .get("/data", () => json({ ok: true }));

const disallowed = await restrictedMux.fetch("/data", {
    headers: { Origin: "https://evil.example" },
});
assert.strictEquals(disallowed.status, 200);
assert.strictEquals(disallowed.header("access-control-allow-origin"), undefined);
assert.strictEquals(disallowed.header("vary"), "Origin");

const disallowedPreflight = await restrictedMux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://evil.example",
        "Access-Control-Request-Method": "GET",
    },
});
assert.strictEquals(disallowedPreflight.status, 204);
assert.strictEquals(disallowedPreflight.header("access-control-allow-origin"), undefined);
assert.strictEquals(disallowedPreflight.header("vary"), "Origin");

// 3. serve(null, fn) and serve(false, fn) must throw TypeError (never coerce via || {}).
assert.throws(() => serve(null, () => text("ok")), TypeError);
assert.throws(() => serve(false, () => text("ok")), TypeError);
assert.throws(() => serve(123, () => text("ok")), TypeError);

// 4. OOB ResizableArrayBuffer Uint8Array view must be rejected cleanly with TypeError.
const ab = new ArrayBuffer(16, { maxByteLength: 32 });
const oobView = new Uint8Array(ab, 8, 4);
ab.resize(4);
assert.throws(() => response(oobView), TypeError);
await assert.rejects(
    () => restrictedMux.fetch("/data", { method: "POST", body: oobView }),
    TypeError,
);

// 5. Subclassed / fake Uint8Array must be rejected cleanly.
const fakeU8 = Object.create(Uint8Array.prototype);
assert.throws(() => response(fakeU8), TypeError);

// 6. ServeMux.handle invalid pattern must not leak handler slots.
const mux2 = createRouter();
assert.throws(() => mux2.handle("INVALID PATTERN", () => text("no")));
mux2.get("/ok", () => text("yes"));
assert.strictEquals((await mux2.fetch("/ok")).text(), "yes");

// 7. Object.prototype pollution resilience.
Object.defineProperty(Object.prototype, "code", {
    configurable: true,
    set() {
        throw new Error("code setter trap");
    },
    get() {
        return "POLLUTED_CODE";
    },
});
Object.defineProperty(Object.prototype, "host", {
    configurable: true,
    value: "evil.invalid",
});
Object.defineProperty(Object.prototype, "credentials", {
    configurable: true,
    value: true,
});
Object.defineProperty(Object.prototype, "admin", {
    configurable: true,
    value: "1",
});
try {
    const err = httpError(400, "bad", "MY_CODE");
    assert.ok(err instanceof HttpError);
    assert.strictEquals(err.code, "MY_CODE");
    assert.strictEquals(err.status, 400);

    const cookies = parseCookies("sid=abc");
    assert.strictEquals(Object.getPrototypeOf(cookies), null);
    assert.strictEquals(cookies.admin, undefined);

    const pollMux = createRouter().get("/items/{id}", (req) =>
        json({
            hasAdminHeader: "admin" in req.headers,
            hasAdminParam: "admin" in req.params,
            hasAdminCookie: "admin" in req.cookies,
            protoHeaders: Object.getPrototypeOf(req.headers) === null,
            protoParams: Object.getPrototypeOf(req.params) === null,
            protoCookies: Object.getPrototypeOf(req.cookies) === null,
        }),
    );
    const pollRes = await pollMux.fetch("/items/1", { headers: { Cookie: "sid=1" } });
    assert.equals(pollRes.json(), {
        hasAdminHeader: false,
        hasAdminParam: false,
        hasAdminCookie: false,
        protoHeaders: true,
        protoParams: true,
        protoCookies: true,
    });

    // Empty cors({}) must not pick up Object.prototype.credentials = true.
    const cleanCors = cors({});
    assert.strictEquals(typeof cleanCors, "function");

    // logger() must sanitize control characters and ANSI escapes before emitting log lines.
    const emitted = [];
    const logMux = createRouter()
        .use(
            logger({
                sink(_entry, line) {
                    emitted.push(String(line));
                },
            }),
        )
        .get("/hello", () => text("ok"));
    await logMux.fetch("/hello\r\nFAKE 200\x1b[31m\x7f\u2028\u2029");
    assert.strictEquals(emitted.length, 1);
    const line = emitted[0];
    assert.ok(!/[\x00-\x1f\x7f-\x9f]/.test(line), `control chars leaked: ${JSON.stringify(line)}`);
    assert.ok(!line.includes("\u2028"), `raw U+2028 leaked: ${JSON.stringify(line)}`);
    assert.ok(!line.includes("\u2029"), `raw U+2029 leaked: ${JSON.stringify(line)}`);
    assert.ok(line.includes("\\x0d\\x0a"), line);
    assert.ok(line.includes("\\x1b"), line);
    assert.ok(line.includes("\\x7f"), line);
    assert.ok(line.includes("\\u2028"), line);
    assert.ok(line.includes("\\u2029"), line);
} finally {
    delete Object.prototype.code;
    delete Object.prototype.host;
    delete Object.prototype.credentials;
    delete Object.prototype.admin;
}
"#,
        );
    }

    #[test]
    fn live_server_handles_conflicting_framing_and_unserializable_httperror() {
        let dir = tempfile::tempdir().expect("temp dir");
        let ready_file = dir.path().join("framing.addr");
        let entry = dir.path().join("framing.js");

        let js = format!(
            r#"
import {{ writeTextFileSync as writeTextFile }} from "vael:fs";
import {{ createRouter, response, httpError, serve }} from "vael:http";

let server;
const mux = createRouter()
    .get("/bad-framing", () =>
        response("hello", {{
            status: 200,
            headers: {{
                "content-length": "999",
                "transfer-encoding": "chunked",
            }},
        }})
    )
    .get("/head-ok", () =>
        response(null, {{
            status: 200,
            headers: {{
                "content-length": "1234",
            }},
        }})
    )
    .get("/bigint-error", () => {{
        throw httpError(400, "bad", "BAD_BIGINT", {{ n: 1n }});
    }})
    .post("/close", () => {{
        Promise.resolve().then(() => server.close());
        return response("bye", {{ status: 200 }});
    }});

server = serve({{ host: "127.0.0.1", port: 0 }}, mux);
writeTextFile({ready_path}, server.addr);
await server.finished;
"#,
            ready_path = serde_json::to_string(ready_file.to_str().unwrap()).unwrap(),
        );
        fs::write(&entry, js).expect("write framing.js");

        let handle = std::thread::spawn(move || {
            let mut runtime = Runtime::new().expect("runtime");
            runtime.run_file(&entry).expect("framing server run_file");
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        let addr = loop {
            if let Ok(contents) = fs::read_to_string(&ready_file)
                && !contents.trim().is_empty()
            {
                break contents.trim().to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for framing server"
            );
            std::thread::sleep(Duration::from_millis(10));
        };

        // 1. Conflicting Content-Length / Transfer-Encoding must not panic Hyper; body length 5 wins.
        let r1 = send_raw_http(
            &addr,
            "GET /bad-framing HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(r1.starts_with("HTTP/1.1 200 OK\r\n"), "{r1}");
        assert!(r1.contains("content-length: 5\r\n"), "{r1}");
        assert!(
            !r1.to_ascii_lowercase().contains("transfer-encoding:"),
            "{r1}"
        );
        assert!(r1.ends_with("hello"), "{r1}");

        // 2. HEAD response preserves valid numeric Content-Length with empty body.
        let r_head = send_raw_http(
            &addr,
            "HEAD /head-ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(r_head.starts_with("HTTP/1.1 200 OK\r\n"), "{r_head}");
        assert!(r_head.contains("content-length: 1234\r\n"), "{r_head}");

        // 3. HttpError with BigInt details + Accept: application/json must still reply cleanly (500), never hang!
        let r_bigint = send_raw_http(
            &addr,
            "GET /bigint-error HTTP/1.1\r\nHost: localhost\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
        );
        assert!(
            r_bigint.starts_with("HTTP/1.1 500 Internal Server Error\r\n"),
            "{r_bigint}"
        );

        // 4. Subsequent request works and clean close finishes cleanly.
        let r_close = send_raw_http(
            &addr,
            "POST /close HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(r_close.starts_with("HTTP/1.1 200 OK\r\n"), "{r_close}");
        assert!(r_close.ends_with("bye"), "{r_close}");

        handle.join().expect("framing server exited cleanly");
    }

    fn spawn_test_server(
        js_template: &str,
    ) -> (tempfile::TempDir, String, std::thread::JoinHandle<()>) {
        let dir = tempfile::tempdir().expect("temp dir");
        let ready_file = dir.path().join("server.addr");
        let entry = dir.path().join("server.js");
        let ready_lit = serde_json::to_string(ready_file.to_str().unwrap()).unwrap();
        let js = js_template.replace("__READY_PATH__", &ready_lit);
        fs::write(&entry, js).expect("write test server script");

        let handle = std::thread::spawn(move || {
            let mut runtime = Runtime::new().expect("runtime");
            runtime.run_file(&entry).expect("test server run_file");
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        let addr = loop {
            if let Ok(contents) = fs::read_to_string(&ready_file)
                && !contents.trim().is_empty()
            {
                break contents.trim().to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for test server ready"
            );
            std::thread::sleep(Duration::from_millis(10));
        };

        (dir, addr, handle)
    }

    fn read_http_response(stream: &mut TcpStream, buf: &mut Vec<u8>) -> (String, Vec<u8>) {
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            let mut tmp = [0_u8; 4096];
            let n = stream.read(&mut tmp).expect("read response header");
            assert!(n > 0, "unexpected EOF while reading response headers");
            buf.extend_from_slice(&tmp[..n]);
        };

        let headers_bytes = buf[..header_end].to_vec();
        let headers_str = String::from_utf8_lossy(&headers_bytes).into_owned();
        let mut rest = buf.split_off(header_end + 4);
        *buf = rest;

        let content_length = headers_str
            .lines()
            .skip(1)
            .find_map(|line| {
                let (name, val) = line.split_once(':')?;
                if name.trim().eq_ignore_ascii_case("content-length") {
                    val.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);

        while buf.len() < content_length {
            let mut tmp = [0_u8; 4096];
            let n = stream.read(&mut tmp).expect("read response body");
            assert!(n > 0, "unexpected EOF while reading response body");
            buf.extend_from_slice(&tmp[..n]);
        }

        let body = buf[..content_length].to_vec();
        rest = buf.split_off(content_length);
        *buf = rest;

        (headers_str, body)
    }

    #[test]
    fn live_server_rejects_oversized_chunked_body_without_oom() {
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, json, serve } from "vael:http";

let server;
const mux = createRouter()
    .post("/upload", async (req) => {
        const text = await req.text();
        return json({ len: text.length, body: text });
    })
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return json({ ok: true });
    });

server = serve({ host: "127.0.0.1", port: 0, maxBodyBytes: 64 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );

        // 1. Complete chunked request exceeding maxBodyBytes (80 > 64) without Content-Length.
        let chunk1 = "a".repeat(40);
        let chunk2 = "b".repeat(40);
        let req_full = format!(
            "POST /upload HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            chunk1.len(),
            chunk1,
            chunk2.len(),
            chunk2,
        );
        let resp_full = send_raw_http(&addr, &req_full);
        assert!(
            resp_full.starts_with("HTTP/1.1 413 Payload Too Large\r\n"),
            "{resp_full}"
        );

        // 2. Streaming chunked request exceeding maxBodyBytes mid-stream without terminating 0-chunk.
        let mut stream = TcpStream::connect(&addr).expect("connect streaming chunked");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("set read timeout");
        stream
            .write_all(
                b"POST /upload HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n20\r\n",
            )
            .expect("write chunked head");
        stream.write_all(&[b'x'; 32]).expect("write chunk 1");
        stream.write_all(b"\r\n").expect("write chunk 1 crlf");
        stream.flush().expect("flush chunk 1");
        std::thread::sleep(Duration::from_millis(10));
        stream.write_all(b"40\r\n").expect("write chunk 2 size");
        stream.write_all(&[b'y'; 64]).expect("write chunk 2");
        stream.write_all(b"\r\n").expect("write chunk 2 crlf");
        stream.flush().expect("flush chunk 2");

        let mut resp_buf = Vec::new();
        let _ = stream.read_to_end(&mut resp_buf);
        let resp_stream = String::from_utf8_lossy(&resp_buf);
        assert!(
            resp_stream.starts_with("HTTP/1.1 413 Payload Too Large\r\n"),
            "{resp_stream}"
        );
        drop(stream);

        // 3. Valid small chunked request still succeeds afterward.
        let valid_chunk = "hello-chunk!";
        let req_ok = format!(
            "POST /upload HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            valid_chunk.len(),
            valid_chunk,
        );
        let resp_ok = send_raw_http(&addr, &req_ok);
        assert!(resp_ok.starts_with("HTTP/1.1 200 OK\r\n"), "{resp_ok}");
        assert!(resp_ok.contains(r#""len":12"#), "{resp_ok}");
        assert!(resp_ok.contains(valid_chunk), "{resp_ok}");

        let shut = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(shut.starts_with("HTTP/1.1 200 OK\r\n"), "{shut}");
        handle.join().expect("chunked server exited cleanly");
    }

    #[test]
    fn live_server_reuses_keep_alive_connections_sequentially_and_concurrently() {
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
const mux = createRouter()
    .get("/ping/{n}", (req) => text(`pong:${req.param("n")}`))
    .post("/echo", async (req) => text(`echo:${await req.text()}`))
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return text("bye");
    });

server = serve({ host: "127.0.0.1", port: 0 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );

        // 1. Sequential reuse over one TCP connection.
        {
            let mut stream = TcpStream::connect(&addr).expect("connect sequential keep-alive");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            let mut buf = Vec::new();
            for i in 0..10 {
                let conn_hdr = if i == 9 { "close" } else { "keep-alive" };
                let req = if i % 2 == 0 {
                    format!(
                        "GET /ping/{i} HTTP/1.1\r\nHost: localhost\r\nConnection: {conn_hdr}\r\n\r\n"
                    )
                } else {
                    let payload = format!("msg-{i}");
                    format!(
                        "POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: {conn_hdr}\r\n\r\n{payload}",
                        payload.len()
                    )
                };
                stream
                    .write_all(req.as_bytes())
                    .expect("write keep-alive request");
                let (headers, body) = read_http_response(&mut stream, &mut buf);
                assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{headers}");
                let expected = if i % 2 == 0 {
                    format!("pong:{i}")
                } else {
                    format!("echo:msg-{i}")
                };
                assert_eq!(String::from_utf8_lossy(&body), expected);
            }
        }

        // 2. Pipelined requests over one TCP connection.
        {
            let mut stream = TcpStream::connect(&addr).expect("connect pipelined keep-alive");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            let pipelined = concat!(
                "GET /ping/100 HTTP/1.1\r\nHost: localhost\r\nConnection: keep-alive\r\n\r\n",
                "GET /ping/101 HTTP/1.1\r\nHost: localhost\r\nConnection: keep-alive\r\n\r\n",
                "GET /ping/102 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            );
            stream
                .write_all(pipelined.as_bytes())
                .expect("write pipelined requests");
            let mut buf = Vec::new();
            for expected in ["pong:100", "pong:101", "pong:102"] {
                let (headers, body) = read_http_response(&mut stream, &mut buf);
                assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{headers}");
                assert_eq!(String::from_utf8_lossy(&body), expected);
            }
        }

        // 3. Concurrent keep-alive clients.
        let mut workers = Vec::new();
        for worker_id in 0..4 {
            let worker_addr = addr.clone();
            workers.push(std::thread::spawn(move || {
                let mut stream =
                    TcpStream::connect(&worker_addr).expect("connect concurrent keep-alive");
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .expect("read timeout");
                let mut buf = Vec::new();
                for step in 0..5 {
                    let conn_hdr = if step == 4 { "close" } else { "keep-alive" };
                    let req = format!(
                        "GET /ping/{worker_id}-{step} HTTP/1.1\r\nHost: localhost\r\nConnection: {conn_hdr}\r\n\r\n"
                    );
                    stream.write_all(req.as_bytes()).expect("write request");
                    let (headers, body) = read_http_response(&mut stream, &mut buf);
                    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{headers}");
                    assert_eq!(
                        String::from_utf8_lossy(&body),
                        format!("pong:{worker_id}-{step}")
                    );
                }
            }));
        }
        for w in workers {
            w.join().expect("keep-alive worker succeeded");
        }

        let shut = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(shut.starts_with("HTTP/1.1 200 OK\r\n"), "{shut}");
        handle.join().expect("keep-alive server exited cleanly");
    }

    #[cfg(not(feature = "test-support"))]
    #[test]
    fn test_timeout_op_is_absent_in_default_builds() {
        run_js(
            r#"
import assert from "vael:assert";
assert.strictEquals(typeof globalThis.Deno, "undefined");
"#,
        );
    }

    #[test]
    fn live_server_handles_connection_churn_and_abrupt_disconnects_without_permit_leak() {
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
const mux = createRouter()
    .get("/ok", () => text("ok"))
    .get("/slow-ack", async () => {
        const { setTimeout } = await import("node:timers");
        await new Promise((r) => setTimeout(r, 5));
        return text("done");
    })
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return text("bye");
    });

server = serve({ host: "127.0.0.1", port: 0 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );

        // Exceed MAX_CONCURRENT_CONNECTIONS (1024) across rapid abrupt disconnect cycles
        // to prove semaphore permits and active connection guards never leak.
        for i in 0..1100 {
            let mut stream = TcpStream::connect(&addr).expect("connect churn");
            match i % 3 {
                0 => {
                    // Immediate disconnect with zero bytes.
                }
                1 => {
                    // Partial request line then abrupt disconnect.
                    let _ = stream.write_all(b"GET /ok HTTP/1.");
                }
                _ => {
                    // Complete request then drop before reading async response.
                    let _ = stream.write_all(
                        b"GET /slow-ack HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                    );
                }
            }
            drop(stream);

            if i % 200 == 199 {
                let probe = send_raw_http(
                    &addr,
                    "GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                );
                assert!(probe.starts_with("HTTP/1.1 200 OK\r\n"), "{probe}");
                assert!(probe.ends_with("ok"), "{probe}");
            }
        }

        let final_ok = send_raw_http(
            &addr,
            "GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(final_ok.starts_with("HTTP/1.1 200 OK\r\n"), "{final_ok}");
        assert!(final_ok.ends_with("ok"), "{final_ok}");

        let shut = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(shut.starts_with("HTTP/1.1 200 OK\r\n"), "{shut}");

        handle.join().expect("churn server exited cleanly");
        assert!(
            TcpStream::connect(&addr).is_err(),
            "listener port {addr} must be closed after server.close()"
        );
    }

    #[test]
    fn live_server_aggregate_body_budget_returns_503_and_recovers() {
        let dir = tempfile::tempdir().expect("temp dir");
        let ready_file = dir.path().join("budget.addr");
        let held_file = dir.path().join("held");
        let release_file = dir.path().join("release");
        let entry = dir.path().join("budget.js");
        let ready_lit = format!("{:?}", ready_file.to_str().expect("ready path"));
        let held_lit = format!("{:?}", held_file.to_str().expect("held path"));
        let release_lit = format!("{:?}", release_file.to_str().expect("release path"));
        let js = format!(
            r#"
import {{ writeTextFileSync, readTextFileSync }} from "vael:fs";
import {{ createRouter, serve, text }} from "vael:http";

let server;
const mux = createRouter()
    .post("/hold", async (req) => {{
        const n = req.bodyBytes().byteLength;
        writeTextFileSync({held_lit}, String(n));
        for (;;) {{
            try {{
                if (readTextFileSync({release_lit}).trim() === "go") break;
            }} catch {{}}
            await new Promise((resolve) => setTimeout(resolve, 20));
        }}
        return text("held");
    }})
    .post("/echo", async (req) => text(String(req.bodyBytes().byteLength)))
    .post("/shutdown", () => {{
        Promise.resolve().then(() => server.close());
        return text("bye");
    }});

server = serve({{
    host: "127.0.0.1",
    port: 0,
    maxBodyBytes: 4096,
    maxAggregateBodyBytes: 1000,
}}, mux);
writeTextFileSync({ready_lit}, server.addr);
await server.finished;
"#
        );
        fs::write(&entry, js).expect("write budget server");
        let handle = std::thread::spawn(move || {
            let mut runtime = Runtime::new().expect("runtime");
            runtime.run_file(&entry).expect("budget server");
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let addr = loop {
            if let Ok(contents) = fs::read_to_string(&ready_file)
                && !contents.trim().is_empty()
            {
                break contents.trim().to_owned();
            }
            assert!(Instant::now() < deadline, "budget server did not start");
            std::thread::sleep(Duration::from_millis(10));
        };

        struct ReleaseOnDrop<'a>(&'a std::path::Path);
        impl Drop for ReleaseOnDrop<'_> {
            fn drop(&mut self) {
                let _ = fs::write(self.0, "go");
            }
        }
        let _release = ReleaseOnDrop(&release_file);

        let payload = "x".repeat(800);
        let hold_req = format!(
            "POST /hold HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            payload.len(),
            payload
        );
        let mut hold = TcpStream::connect(&addr).expect("connect hold");
        hold.set_read_timeout(Some(Duration::from_secs(5)))
            .expect("hold read timeout");
        hold.write_all(hold_req.as_bytes()).expect("write hold");

        let held_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if fs::read_to_string(&held_file).ok().as_deref() == Some("800") {
                break;
            }
            assert!(Instant::now() < held_deadline, "hold handler did not start");
            std::thread::sleep(Duration::from_millis(10));
        }

        let rejected = send_raw_http(
            &addr,
            &format!(
                "POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            ),
        );
        assert!(
            rejected.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
            "{rejected}"
        );
        assert!(rejected.contains("Service Unavailable"), "{rejected}");

        fs::write(&release_file, "go").expect("release hold");
        let mut held_resp = Vec::new();
        hold.read_to_end(&mut held_resp)
            .expect("read hold response");
        let held_text = String::from_utf8_lossy(&held_resp);
        assert!(held_text.starts_with("HTTP/1.1 200 OK\r\n"), "{held_text}");
        assert!(held_text.ends_with("held"), "{held_text}");

        let recovered = send_raw_http(
            &addr,
            &format!(
                "POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            ),
        );
        assert!(recovered.starts_with("HTTP/1.1 200 OK\r\n"), "{recovered}");
        assert!(recovered.ends_with("800"), "{recovered}");

        let shut = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(shut.starts_with("HTTP/1.1 200 OK\r\n"), "{shut}");
        handle.join().expect("budget server exited cleanly");
    }

    #[test]
    fn cors_preflight_validates_requested_method_and_headers() {
        run_js(
            r#"
import assert from "vael:assert";
import { createRouter, cors, text } from "vael:http";

const mux = createRouter()
    .use(cors({
        origin: "https://app.example",
        methods: ["GET", "POST"],
        allowHeaders: ["Content-Type", "X-Custom"],
    }))
    .get("/data", () => text("ok"))
    .post("/data", () => text("ok"));

function assertNoAllowHeaders(res, label) {
    assert.strictEquals(res.header("access-control-allow-origin"), undefined, label);
    assert.strictEquals(res.header("access-control-allow-methods"), undefined, label);
    assert.strictEquals(res.header("access-control-allow-headers"), undefined, label);
    assert.strictEquals(res.header("access-control-allow-credentials"), undefined, label);
    assert.strictEquals(res.header("access-control-max-age"), undefined, label);
}

// Valid preflight: method in set (exact case), headers case-insensitive.
const valid = await mux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "POST",
        "Access-Control-Request-Headers": "content-type, x-custom",
    },
});
assert.strictEquals(valid.status, 204);
assert.strictEquals(valid.header("access-control-allow-origin"), "https://app.example");
assert.ok((valid.header("access-control-allow-methods") || "").includes("POST"));
assert.ok((valid.header("access-control-allow-headers") || "").includes("X-Custom"));

// Method not in the configured set -> rejected, no allow headers.
const badMethod = await mux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "DELETE",
    },
});
assert.strictEquals(badMethod.status, 403);
assertNoAllowHeaders(badMethod, "bad method preflight");

// Method matching is case-sensitive.
const lowerMethod = await mux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "post",
    },
});
assert.strictEquals(lowerMethod.status, 403);
assertNoAllowHeaders(lowerMethod, "lowercase method preflight");

// Any requested header outside the allowlist rejects the whole preflight.
const badHeader = await mux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "GET",
        "Access-Control-Request-Headers": "Content-Type, X-Evil",
    },
});
assert.strictEquals(badHeader.status, 403);
assertNoAllowHeaders(badHeader, "bad header preflight");

// Present-but-empty Access-Control-Request-Method is an invalid
// preflight (403, no CORS headers), never a fall-through to ordinary CORS.
const emptyMethod = await mux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "",
    },
});
assert.strictEquals(emptyMethod.status, 403);
assertNoAllowHeaders(emptyMethod, "empty request-method preflight");

const blankMethod = await mux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "   ",
    },
});
assert.strictEquals(blankMethod.status, 403);
assertNoAllowHeaders(blankMethod, "blank request-method preflight");

// Present-but-empty Access-Control-Request-Headers (zero valid tokens)
// with a valid method is likewise an invalid preflight.
const emptyReqHeaders = await mux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "GET",
        "Access-Control-Request-Headers": "",
    },
});
assert.strictEquals(emptyReqHeaders.status, 403);
assertNoAllowHeaders(emptyReqHeaders, "empty request-headers preflight");

const commaOnlyReqHeaders = await mux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "GET",
        "Access-Control-Request-Headers": ", ,",
    },
});
assert.strictEquals(commaOnlyReqHeaders.status, 403);
assertNoAllowHeaders(commaOnlyReqHeaders, "comma-only request-headers preflight");

// Wildcard configs still validate token syntax, never cover
// `Authorization` via "*", and lose their shortcut under credentials.
const wildMux = createRouter()
    .use(cors({
        origin: "https://app.example",
        methods: ["*"],
        allowHeaders: ["*"],
    }))
    .get("/data", () => text("ok"))
    .put("/data", () => text("ok"));

const wildOk = await wildMux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "PUT",
        "Access-Control-Request-Headers": "X-Custom",
    },
});
assert.strictEquals(wildOk.status, 204);

const wildBadMethod = await wildMux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "GE T",
    },
});
assert.strictEquals(wildBadMethod.status, 403);
assertNoAllowHeaders(wildBadMethod, "wildcard invalid method token");

const wildBadHeader = await wildMux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "PUT",
        "Access-Control-Request-Headers": "X Bad",
    },
});
assert.strictEquals(wildBadHeader.status, 403);
assertNoAllowHeaders(wildBadHeader, "wildcard invalid header token");

const wildAuth = await wildMux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "PUT",
        "Access-Control-Request-Headers": "Authorization",
    },
});
assert.strictEquals(wildAuth.status, 403);
assertNoAllowHeaders(wildAuth, "wildcard must not cover Authorization");

const credMux = createRouter()
    .use(cors({
        origin: "https://app.example",
        credentials: true,
        methods: ["*"],
        allowHeaders: ["*", "X-Custom"],
    }))
    .get("/data", () => text("ok"));

const credExplicit = await credMux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "GET",
        "Access-Control-Request-Headers": "X-Custom",
    },
});
assert.strictEquals(credExplicit.status, 403);
assertNoAllowHeaders(credExplicit, "credentials disables method wildcard");

const credHeaderWildcard = await credMux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "GET",
        "Access-Control-Request-Headers": "X-Other",
    },
});
assert.strictEquals(credHeaderWildcard.status, 403);
assertNoAllowHeaders(credHeaderWildcard, "credentials disables header wildcard");

const credHeaderMux = createRouter()
    .use(cors({
        origin: "https://app.example",
        credentials: true,
        methods: ["GET"],
        allowHeaders: ["*"],
    }))
    .get("/data", () => text("ok"));

const credHeaderOnly = await credHeaderMux.fetch("/data", {
    method: "OPTIONS",
    headers: {
        Origin: "https://app.example",
        "Access-Control-Request-Method": "GET",
        "Access-Control-Request-Headers": "X-Custom",
    },
});
assert.strictEquals(credHeaderOnly.status, 403);
assertNoAllowHeaders(credHeaderOnly, "credentials disables header wildcard alone");

// Actual (non-preflight) requests still carry the allow-origin header.
const actual = await mux.fetch("/data", {
    headers: { Origin: "https://app.example" },
});
assert.strictEquals(actual.status, 200);
assert.strictEquals(actual.header("access-control-allow-origin"), "https://app.example");
"#,
        );
    }

    #[test]
    fn web_response_stream_skips_empty_chunks_and_caps_chunk_count() {
        run_js(
            r#"
import assert from "vael:assert";
import { createRouter, text } from "vael:http";

const enc = new TextEncoder();
let phase = 0;
const stream = new ReadableStream({
    pull(controller) {
        phase += 1;
        if (phase === 1) controller.enqueue(new Uint8Array(0));
        else if (phase === 2) controller.enqueue(enc.encode("he"));
        else if (phase === 3) controller.enqueue(new Uint8Array(0));
        else if (phase === 4) controller.enqueue(enc.encode("llo"));
        else controller.close();
    },
});
const mux = createRouter()
    .get("/web", () => new Response(stream))
    .get("/many", () => {
        let n = 0;
        const many = new ReadableStream({
            pull(controller) {
                n += 1;
                if (n <= 65537) controller.enqueue(new Uint8Array([120]));
                else controller.close();
            },
        });
        return new Response(many);
    })
    .get("/ok", () => text("ok"));

const res = await mux.fetch("/web");
assert.strictEquals(res.status, 200);
assert.strictEquals(res.text(), "hello");

// Exceeding the hard chunk-count cap rejects instead of buffering forever.
await assert.rejects(() => mux.fetch("/many"), RangeError);

const ok = await mux.fetch("/ok");
assert.strictEquals(ok.text(), "ok");
"#,
        );
    }

    #[test]
    fn response_header_byte_cap_applies_at_public_construction() {
        run_js(
            r#"
import assert from "vael:assert";
import { text, response } from "vael:http";

// Single oversized header: rejected by the pre-copy Rust cap.
assert.throws(() => text("x", { headers: { "x-big": "x".repeat(70000) } }), RangeError);
// Cumulative oversized headers: rejected at HttpResponse construction.
assert.throws(
    () => response("x", { headers: { "x-a": "a".repeat(40000), "x-b": "b".repeat(40000) } }),
    RangeError,
);
// Within the cap still works.
assert.strictEquals(text("x", { headers: { "x-a": "a".repeat(1000) } }).status, 200);
"#,
        );
    }

    #[test]
    fn web_response_infinite_empty_reads_and_stalling_cancel_reject() {
        run_js(
            r#"
import assert from "vael:assert";
import { createRouter, text } from "vael:http";

const mux = createRouter()
    .get("/empty-forever", () => new Response(new ReadableStream({
        pull(controller) {
            controller.enqueue(new Uint8Array(0));
        },
    })))
    .get("/stall-cancel", () => new Response(new ReadableStream({
        pull(controller) {
            controller.enqueue(new Uint8Array(0));
        },
        cancel() {
            return new Promise(() => {});
        },
    })))
    .get("/slices", () => {
        const big = new Uint8Array(1 << 20);
        big[0] = 104; // h
        big[1] = 105; // i
        let calls = 0;
        const stream = new ReadableStream({
            pull(controller) {
                calls += 1;
                if (calls === 1) controller.enqueue(big.subarray(0, 1));
                else if (calls === 2) controller.enqueue(big.subarray(1, 2));
                else controller.close();
            },
        });
        return new Response(stream);
    })
    .get("/ok", () => text("ok"));

// Infinite empty chunks hit the bounded read count instead of stalling.
await assert.rejects(() => mux.fetch("/empty-forever"), RangeError);

// A cancel() that never settles is detached after a short timeout; the
// already-released buffers cannot be retained by the stalled promise.
await assert.rejects(() => mux.fetch("/stall-cancel"), RangeError);

// Slice views over a 1 MiB backing buffer copy only their visible bytes.
const slices = await mux.fetch("/slices");
assert.strictEquals(slices.status, 200);
assert.strictEquals(slices.text(), "hi");

const ok = await mux.fetch("/ok");
assert.strictEquals(ok.text(), "ok");
"#,
        );
    }

    #[test]
    fn mux_fetch_skips_dispatch_when_aborted_during_listener_setup() {
        run_js(
            r#"
import assert from "vael:assert";
import { createRouter, text } from "vael:http";

let handlerInvoked = false;
let middlewareInvoked = false;
const mux = createRouter()
    .use((next) => async (req, ctx) => {
        middlewareInvoked = true;
        return next(req, ctx);
    })
    .get("/guarded", () => {
        handlerInvoked = true;
        return text("sentinel");
    });

// Abort fires DURING listener setup: the initial aborted check in
// `mux.fetch` still sees `false`, then this signal-like object's
// `addEventListener` (invoked while the fetch attaches its abort
// listener, before dispatch) aborts the underlying controller. The
// pre-dispatch recheck must reject immediately WITHOUT calling
// `dispatch(...)` — zero handler (and middleware) side effects.
const ac = new AbortController();
const setupAbortSignal = {
    get aborted() {
        return ac.signal.aborted;
    },
    addEventListener() {
        ac.abort(new Error("setup-abort"));
    },
    removeEventListener() {},
};

let caught = null;
try {
    await mux.fetch("/guarded", { signal: setupAbortSignal });
} catch (err) {
    caught = err;
}
assert.ok(caught, "mux.fetch must reject when aborted during listener setup");
assert.strictEquals(caught.name, "AbortError", `expected AbortError, got ${caught && caught.name}: ${caught && caught.message}`);
assert.strictEquals(handlerInvoked, false, "route handler must NEVER be invoked after setup-window abort");
assert.strictEquals(middlewareInvoked, false, "middleware must NEVER be invoked after setup-window abort");

// A non-aborted fetch on the same mux still dispatches normally.
const ok = await mux.fetch("/guarded");
assert.strictEquals(ok.status, 200);
assert.strictEquals(ok.text(), "sentinel");
assert.strictEquals(handlerInvoked, true, "handler runs for a non-aborted fetch");
"#,
        );
    }

    #[test]
    fn mux_fetch_skips_dispatch_when_aborted_getter_fires_trigger_and_returns_false() {
        run_js(
            r#"
import assert from "vael:assert";
import { createRouter, text } from "vael:http";

let handlerInvoked = false;
const mux = createRouter().get("/guarded", () => {
    handlerInvoked = true;
    return text("sentinel");
});

// The `aborted` getter fires the real abort hook synchronously
// (setting `fetchRegistry.triggered` via the registered listener)
// but returns `false`. The pre-dispatch recheck must read
// `triggered` AFTER calling the getter, so `setupAborted` is
// still true and `dispatch` is NEVER called.
const ac = new AbortController();
let getterCalls = 0;
let firing = false;
const trickySignal = {
    get aborted() {
        getterCalls += 1;
        // Fire only on the setup-window recheck read (the third
        // read: initial validation, post-attach recheck, then the
        // pre-dispatch check), exactly once.
        if (getterCalls === 3 && !firing) {
            firing = true;
            try {
                ac.abort(new Error("getter-fired-abort"));
            } finally {
                firing = false;
            }
        }
        return false;
    },
    addEventListener(type, cb) {
        ac.signal.addEventListener(type, cb);
    },
    removeEventListener(type, cb) {
        ac.signal.removeEventListener(type, cb);
    },
};

let caught = null;
try {
    await mux.fetch("/guarded", { signal: trickySignal });
} catch (err) {
    caught = err;
}
assert.ok(caught, "mux.fetch must reject when the getter fired the abort trigger during setup");
assert.strictEquals(handlerInvoked, false, "route handler must NEVER be invoked when the getter fired the trigger");

const ok = await mux.fetch("/guarded");
assert.strictEquals(ok.status, 200);
assert.strictEquals(handlerInvoked, true, "handler runs for a non-aborted fetch");
"#,
        );
    }

    #[test]
    fn http_bootstrap_capture_survives_global_mutation_before_import() {
        run_js(
            r#"
import assert from "vael:assert";

const realResponse = globalThis.Response;
const realSetTimeout = globalThis.setTimeout;
const realClearTimeout = globalThis.clearTimeout;
const realJoin = Array.prototype.join;
const realThen = Promise.prototype.then;
let http;
try {
    globalThis.Response = class FakeResponse {};
    globalThis.setTimeout = () => { throw new Error("tampered setTimeout"); };
    globalThis.clearTimeout = () => { throw new Error("tampered clearTimeout"); };
    Array.prototype.join = () => "tampered";
    Promise.prototype.then = () => { throw new Error("tampered then"); };
    http = await import("vael:http");
} finally {
    Array.prototype.join = realJoin;
    Promise.prototype.then = realThen;
}
try {
    const { createRouter, serve } = http;
    const mux = createRouter().get("/web", () => new realResponse("web-ok"));
    const res = await mux.fetch("/web");
    assert.strictEquals(res.status, 200);
    assert.strictEquals(res.text(), "web-ok");

    // Live shutdown uses bootstrap-captured timers, not the tampered
    // globals (still in place here), and settles at the shared deadline.
    const server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 150 }, mux);
    const started = Date.now();
    await server.close();
    const elapsed = Date.now() - started;
    assert.ok(elapsed < 2000, "close settled promptly, got " + elapsed);
    await server.finished;
} finally {
    globalThis.Response = realResponse;
    globalThis.setTimeout = realSetTimeout;
    globalThis.clearTimeout = realClearTimeout;
}
"#,
        );
    }

    #[test]
    fn request_id_and_intrinsics_are_validated_and_captured_at_bootstrap() {
        run_js(
            r#"
import assert from "vael:assert";

// Tamper with realm globals BEFORE the first vael:http import. Bootstrap
// capture (in the vael.js shim's frozen vaelEnv bag, passed through
// builtins.rs) must make http immune to these replacements.
const realFreeze = Object.freeze;
const realDate = globalThis.Date;
const realToLowerCase = String.prototype.toLowerCase;
let http;
try {
    Object.freeze = () => { throw new Error("tampered freeze"); };
    globalThis.Date = class { static now() { return 999999999; } };
    String.prototype.toLowerCase = () => "tampered";
    http = await import("vael:http");
} finally {
    Object.freeze = realFreeze;
    globalThis.Date = realDate;
    String.prototype.toLowerCase = realToLowerCase;
}
const { createRouter, text, requestId } = http;

// requestId header names are validated BEFORE lowercasing: whitespace and
// a Kelvin sign (which lowercases to ASCII "k") must both be rejected.
assert.throws(() => requestId({ headerName: "Bad Header" }));
assert.throws(() => requestId({ headerName: "x\tbad" }));
assert.throws(() => requestId({ headerName: "\u212A-Request-Id" }));
assert.strictEquals(typeof requestId({ headerName: "X-Request-Id" }), "function");

// Captured string casing still works despite the earlier tampering.
const seen = {};
const mux = createRouter().get("/case", (req) => {
    seen.method = req.method;
    seen.header = req.header("x-custom-case");
    return text("ok");
});
const res = await mux.fetch("/CASE", { headers: { "X-Custom-Case": "Value" } });
assert.strictEquals(res.status, 404);
const res2 = await mux.fetch("/case", { headers: { "X-Custom-Case": "Value" } });
assert.strictEquals(res2.status, 200);
assert.strictEquals(seen.method, "GET");
assert.strictEquals(seen.header, "Value");

// Object.prototype setters must never fire for HttpRequest field writes.
Object.defineProperty(Object.prototype, "method", {
    configurable: true,
    get() { return "polluted"; },
    set() { throw new Error("method setter trap"); },
});
try {
    let trapped = null;
    const trapMux = createRouter().get("/items", (req) => {
        trapped = req.method;
        return text("ok");
    });
    const trappedRes = await trapMux.fetch("/items");
    assert.strictEquals(trappedRes.status, 200);
    assert.strictEquals(trapped, "GET");
} finally {
    delete Object.prototype.method;
}
"#,
        );
    }

    #[test]
    fn live_server_rejects_oversized_response_header_bytes() {
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
const mux = createRouter()
    .get("/big-header", () => text("ok", { headers: { "x-big": "x".repeat(70000) } }))
    .get("/ok", () => text("ok"))
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return text("bye");
    });

server = serve({ host: "127.0.0.1", port: 0 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );

        // 70_000 header bytes exceed the 64 KiB cap enforced in Rust before
        // copying: the response falls back to a clean 500, never a hang.
        let resp_big = send_raw_http(
            &addr,
            "GET /big-header HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            resp_big.starts_with("HTTP/1.1 500 Internal Server Error\r\n"),
            "{resp_big}"
        );

        let resp_ok = send_raw_http(
            &addr,
            "GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(resp_ok.starts_with("HTTP/1.1 200 OK\r\n"), "{resp_ok}");
        assert!(resp_ok.ends_with("ok"), "{resp_ok}");

        let shut = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(shut.starts_with("HTTP/1.1 200 OK\r\n"), "{shut}");
        handle.join().expect("header-cap server exited cleanly");
    }

    fn join_with_timeout(handle: std::thread::JoinHandle<()>, secs: u64, label: &str) {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = handle.join();
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(secs))
            .unwrap_or_else(|_| panic!("{label} did not settle within {secs}s"));
    }

    #[test]
    fn inspect_web_response_body_is_never_exposed_to_user_code() {
        // Neither the hidden web-globals carrier nor the bootstrap
        // property may be reachable from user code — before or after
        // the `vael:http` factory captures the inspector privately.
        run_js(
            r#"
if ("__vaelInspectWebResponseBody" in globalThis) {
    throw new Error("__vaelInspectWebResponseBody leaked on globalThis before import");
}
const http = await import("vael:http");
if (!http || typeof http.serve !== "function") throw new Error("vael:http failed to load");
if ("__vaelInspectWebResponseBody" in globalThis) {
    throw new Error("__vaelInspectWebResponseBody leaked on globalThis after import");
}
if (globalThis.__vaelHttpBootstrap && "inspectWebResponseBody" in globalThis.__vaelHttpBootstrap) {
    throw new Error("inspectWebResponseBody exposed on __vaelHttpBootstrap after import");
}
"#,
        );
    }

    #[test]
    fn inspect_web_response_body_is_never_exposed_when_http_blocked() {
        // Blocked `vael:http`: the factory never runs, so neither the
        // legacy global carrier nor a bootstrap property may exist —
        // checked before and after the refused import.
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("main.js");
        fs::write(
            &file,
            r#"
if ("__vaelInspectWebResponseBody" in globalThis) {
    throw new Error("__vaelInspectWebResponseBody leaked on globalThis when vael:http is blocked");
}
if (globalThis.__vaelHttpBootstrap && "inspectWebResponseBody" in globalThis.__vaelHttpBootstrap) {
    throw new Error("inspectWebResponseBody exposed on __vaelHttpBootstrap when vael:http is blocked");
}
let imported = false;
try {
    await import("vael:http");
    imported = true;
} catch {}
if (imported) {
    throw new Error("blocked vael:http import must fail");
}
if ("__vaelInspectWebResponseBody" in globalThis) {
    throw new Error("__vaelInspectWebResponseBody leaked on globalThis after blocked import");
}
if (globalThis.__vaelHttpBootstrap && "inspectWebResponseBody" in globalThis.__vaelHttpBootstrap) {
    throw new Error("inspectWebResponseBody exposed on __vaelHttpBootstrap after blocked import");
}
"#,
        )
        .expect("write main.js");
        let mut runtime = Runtime::with_options(
            vaeljs_core::RuntimeOptions::new().with_blocked_builtins(vec!["vael:http".to_owned()]),
        )
        .expect("runtime");
        runtime
            .run_file(&file)
            .expect("blocked inspect-carrier assertions");
    }

    #[test]
    fn live_server_stalled_web_response_stream_times_out_and_releases_slot() {
        // A handler returning a never-enqueueing ReadableStream must
        // abort within the configured write/response timeout: the
        // read is cancelled, a clean 500 is sent, and the request
        // slot is released for the next request (no hang).
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
const mux = createRouter()
    .get("/stall", () => new Response(new ReadableStream({ start() {} })))
    .get("/ok", () => text("slot-free"))
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return text("bye");
    });
server = serve({ host: "127.0.0.1", port: 0, writeTimeoutMs: 250, shutdownTimeoutMs: 3000 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );

        let started = Instant::now();
        let resp = send_raw_http(
            &addr,
            "GET /stall HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        let elapsed = started.elapsed();
        assert!(
            resp.starts_with("HTTP/1.1 500 Internal Server Error\r\n"),
            "stalled stream must abort with a clean 500, got: {resp}"
        );
        assert!(
            elapsed >= Duration::from_millis(200) && elapsed < Duration::from_secs(4),
            "stalled stream must abort near the 250ms response timeout, took {elapsed:?}"
        );

        let resp_ok = send_raw_http(
            &addr,
            "GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(resp_ok.starts_with("HTTP/1.1 200 OK\r\n"), "{resp_ok}");
        assert!(resp_ok.ends_with("slot-free"), "{resp_ok}");

        let shut = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(shut.starts_with("HTTP/1.1 200 OK\r\n"), "{shut}");
        join_with_timeout(handle, 5, "stalled-stream server");
    }

    #[test]
    fn live_server_head_and_304_null_body_keep_declared_content_length() {
        // RFC 9110 §8.6: HEAD and 304 may carry the representation's
        // Content-Length with no message body — a valid nonzero
        // declaration on a null-body Web Response is not a mismatch
        // there (but still is for a plain GET 200), and a
        // Content-Length padded with non-OWS Unicode whitespace
        // (NBSP) is rejected, not trimmed.
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
const mux = createRouter()
    .get("/head-null", () => new Response(null, { status: 200, headers: { "content-length": "1234" } }))
    .get("/notmod-null", () => new Response(null, { status: 304, headers: { "content-length": "1234" } }))
    .get("/get-null-cl", () => new Response(null, { headers: { "content-length": "1234" } }))
    .get("/nbsp-cl", () => new Response(null, { headers: { "content-length": "5\u00A0" } }))
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return text("bye");
    });
server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 3000 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );

        let head = send_raw_http(
            &addr,
            "HEAD /head-null HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        assert!(
            head.to_ascii_lowercase()
                .contains("content-length: 1234\r\n"),
            "HEAD must keep the declared representation length: {head}"
        );

        let notmod = send_raw_http(
            &addr,
            "GET /notmod-null HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            notmod.starts_with("HTTP/1.1 304 Not Modified\r\n"),
            "{notmod}"
        );
        // Regression core: this was a 500 before the §8.6 allowance.
        // (Hyper may still omit the entity Content-Length on the wire
        // for a 304, so only the status is asserted here; our own
        // sanitizer keeps a valid declaration.)

        let get_null = send_raw_http(
            &addr,
            "GET /get-null-cl HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            get_null.starts_with("HTTP/1.1 500 Internal Server Error\r\n"),
            "plain GET null-body with nonzero Content-Length must stay a 500: {get_null}"
        );

        let nbsp = send_raw_http(
            &addr,
            "GET /nbsp-cl HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            nbsp.starts_with("HTTP/1.1 500 Internal Server Error\r\n"),
            "NBSP-padded Content-Length must be rejected (ASCII OWS trim only): {nbsp}"
        );

        let shut = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(shut.starts_with("HTTP/1.1 200 OK\r\n"), "{shut}");
        join_with_timeout(handle, 5, "head/304 content-length server");
    }

    #[test]
    fn live_server_handler_completing_inside_flush_reserve_still_flushes() {
        // shutdownTimeoutMs 800 => flush-reserve window starts at
        // 700ms. The handler starts close(), completes its buffered
        // response at ~750ms (inside the reserve window, before the
        // actual 800ms deadline) and must flush its own 200 — not be
        // prematurely force-aborted with a generated 503 at 700ms.
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
const mux = createRouter().get("/late", async () => {
    void server.close();
    await new Promise((resolve) => setTimeout(resolve, 750));
    return text("late-buffered");
});
server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 800 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );

        let started = Instant::now();
        let resp = send_raw_http(
            &addr,
            "GET /late HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            resp.starts_with("HTTP/1.1 200 OK\r\n"),
            "handler completing inside the flush-reserve window must flush its own response: {resp}"
        );
        assert!(resp.ends_with("late-buffered"), "{resp}");
        assert!(
            started.elapsed() >= Duration::from_millis(700),
            "response arrived before the handler completed: {:?}",
            started.elapsed()
        );
        join_with_timeout(handle, 5, "flush-reserve server");
    }

    #[test]
    fn live_server_graceful_close_allows_already_buffered_web_response() {
        // External close() fires while the handler is still pending;
        // the handler then resolves to an already-buffered Web
        // `Response`. Within the drain window that response must be
        // delivered (200 + body), not rejected with a spurious 500
        // merely because graceful close started.
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve } from "vael:http";

const mux = createRouter().get("/buffered", async () => {
    await new Promise((resolve) => setTimeout(resolve, 350));
    return new Response("buffered-done", { status: 200 });
});
const server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 3000 }, mux);
writeTextFile(__READY_PATH__, server.addr);
setTimeout(() => { void server.close(); }, 120);
await server.finished;
"#,
        );

        let resp = send_raw_http(
            &addr,
            "GET /buffered HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"), "{resp}");
        assert!(resp.ends_with("buffered-done"), "{resp}");
        join_with_timeout(handle, 5, "graceful-close buffered-response server");
    }

    #[test]
    fn live_server_external_close_while_handler_pending_settles_cleanly() {
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

const mux = createRouter().get("/slow", async () => {
    await new Promise((resolve) => setTimeout(resolve, 350));
    return text("slow-done");
});
const server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 3000 }, mux);
writeTextFile(__READY_PATH__, server.addr);
setTimeout(() => { void server.close(); }, 120);
await server.finished;
"#,
        );

        // External close() at ~120ms while /slow is pending: the graceful
        // drain lets the handler finish and deliver its response.
        let resp = send_raw_http(
            &addr,
            "GET /slow HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"), "{resp}");
        assert!(resp.ends_with("slow-done"), "{resp}");
        join_with_timeout(handle, 5, "external-close server");
    }

    #[test]
    fn live_server_external_close_force_settles_at_shutdown_timeout_when_handler_stalls() {
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

const mux = createRouter().get("/hang", async () => {
    await new Promise(() => {});
    return text("never");
});
const server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 400 }, mux);
writeTextFile(__READY_PATH__, server.addr);
setTimeout(() => { void server.close(); }, 120);
await server.finished;
"#,
        );

        let mut stream = TcpStream::connect(&addr).expect("connect hanging handler");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("read timeout");
        stream
            .write_all(b"GET /hang HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .expect("write hanging request");
        let started = Instant::now();
        // The handler never returns; close() and finished must still force-
        // settle at shutdownTimeoutMs instead of hanging forever.
        join_with_timeout(handle, 5, "stalled-handler server");
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "shutdown took too long: {:?}",
            started.elapsed()
        );
        drop(stream);
    }

    #[test]
    fn live_server_close_aborts_stalled_web_response_body_read() {
        // A handler returning a Web `Response` whose stream stalls forever
        // after enqueueing one chunk: `server.close()` must abort the
        // in-flight `reader.read()` (releasing the buffered bytes)
        // immediately, so `finished` settles well before the long
        // configured shutdown timeout instead of pinning the budget.
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve } from "vael:http";

const mux = createRouter().get("/stall", () => new Response(new ReadableStream({
    pull(controller) {
        controller.enqueue(new TextEncoder().encode("partial"));
        // Never close and never enqueue again: the next read stalls.
    },
})));
const server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 3000 }, mux);
writeTextFile(__READY_PATH__, server.addr);
setTimeout(() => { void server.close(); }, 150);
await server.finished;
"#,
        );

        let mut stream = TcpStream::connect(&addr).expect("connect stalling response handler");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("read timeout");
        stream
            .write_all(b"GET /stall HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .expect("write hanging request");
        let started = Instant::now();
        join_with_timeout(handle, 5, "stalled web-response server");
        // Close fires at ~150ms; with the shutdown race the server settles
        // promptly (bounded reader cancel ~100ms), far inside the 3000ms
        // configured drain deadline a stalled read would otherwise pin.
        assert!(
            started.elapsed() < Duration::from_millis(2000),
            "stalled web response shutdown took too long: {:?}",
            started.elapsed()
        );
        drop(stream);
    }

    #[test]
    fn live_server_in_handler_close_unawaited_and_awaited_both_settle() {
        // Unawaited in-handler close(): the handler still returns cleanly.
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
const mux = createRouter().get("/close-fire", () => {
    void server.close();
    return text("fire-done");
});
server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 500 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );
        let resp = send_raw_http(
            &addr,
            "GET /close-fire HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"), "{resp}");
        assert!(resp.ends_with("fire-done"), "{resp}");
        join_with_timeout(handle, 5, "unawaited in-handler close server");

        // Awaited in-handler close(): settles by force-abort at the shared
        // shutdownTimeoutMs deadline (503) rather than hanging forever.
        let (_dir2, addr2, handle2) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
const mux = createRouter().get("/close-await", async () => {
    await server.close();
    return text("after-close");
});
server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 500 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );
        let started = Instant::now();
        let resp2 = send_raw_http(
            &addr2,
            "GET /close-await HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            resp2.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
            "{resp2}"
        );
        assert!(
            started.elapsed() >= Duration::from_millis(400),
            "awaited in-handler close settled before the deadline: {:?}",
            started.elapsed()
        );
        join_with_timeout(handle2, 5, "awaited in-handler close server");
    }

    #[test]
    fn live_server_shutdown_deadline_honors_short_and_long_timeouts() {
        // Short custom deadline (150ms): a hanging handler is force-settled
        // promptly instead of outliving it under a hardcoded native window.
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

const mux = createRouter().get("/hang", async () => {
    await new Promise(() => {});
    return text("never");
});
const server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 150 }, mux);
writeTextFile(__READY_PATH__, server.addr);
setTimeout(() => { void server.close(); }, 50);
await server.finished;
"#,
        );
        let mut stream = TcpStream::connect(&addr).expect("connect hanging handler");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("read timeout");
        stream
            .write_all(b"GET /hang HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .expect("write hanging request");
        let started = Instant::now();
        join_with_timeout(handle, 5, "short-deadline server");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "short shutdown deadline took too long: {:?}",
            started.elapsed()
        );
        drop(stream);

        // Longer custom deadline (3000ms): a slow-but-finite handler
        // completes inside the window and its 200 response is delivered,
        // proving the native drain does not cut a longer budget short.
        let (_dir2, addr2, handle2) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

const mux = createRouter().get("/slow", async () => {
    await new Promise((resolve) => setTimeout(resolve, 900));
    return text("slow-done");
});
const server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 3000 }, mux);
writeTextFile(__READY_PATH__, server.addr);
setTimeout(() => { void server.close(); }, 100);
await server.finished;
"#,
        );
        let resp = send_raw_http(
            &addr2,
            "GET /slow HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"), "{resp}");
        assert!(resp.ends_with("slow-done"), "{resp}");
        join_with_timeout(handle2, 8, "long-deadline server");
    }
    #[test]
    fn live_obs_text_if_none_match_returns_304_not_400() {
        let dir = tempfile::tempdir().expect("temp dir");
        let assets = dir.path().join("public");
        fs::create_dir_all(&assets).expect("create public");
        fs::write(assets.join("hello.txt"), "hello-static").expect("write hello.txt");
        let assets_lit = serde_json::to_string(assets.to_str().unwrap()).unwrap();
        let (_dir2, addr, handle) = spawn_test_server(&format!(
            r#"
import {{ writeTextFileSync as writeTextFile }} from "vael:fs";
import {{ createRouter, serve, json }} from "vael:http";
const mux = createRouter().static("/assets", {assets_lit});
let server;
mux.post("/shutdown", () => {{ Promise.resolve().then(() => server.close()); return json({{ closing: true }}); }});
server = serve({{ host: "127.0.0.1", port: 0 }}, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#
        ));
        let first = send_raw_http(
            &addr,
            "GET /assets/hello.txt HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(first.starts_with("HTTP/1.1 200 OK\r\n"), "{first}");
        let etag = first
            .lines()
            .find_map(|line| {
                let (name, val) = line.split_once(':')?;
                name.trim()
                    .eq_ignore_ascii_case("etag")
                    .then(|| val.trim().to_owned())
            })
            .expect("etag header");
        // obs-text byte 0x80 inside a quoted list element plus the valid etag.
        let send_raw_bytes = |req: &[u8]| -> String {
            let mut stream = TcpStream::connect(&addr).expect("connect");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("timeout");
            stream.write_all(req).expect("write request");
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).expect("read response");
            String::from_utf8_lossy(&buf).into_owned()
        };
        let mut req = Vec::new();
        req.extend_from_slice(b"GET /assets/hello.txt HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nIf-None-Match: \"");
        req.push(0x80);
        req.extend_from_slice(format!("\", {etag}\r\n\r\n").as_bytes());
        let resp = send_raw_bytes(&req);
        assert!(
            resp.starts_with("HTTP/1.1 304"),
            "obs-text If-None-Match must 304, got: {resp}"
        );
        // Empty If-Range (present-but-empty) with Range -> full 200, not 206.
        let resp = send_raw_http(
            &addr,
            "GET /assets/hello.txt HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nRange: bytes=0-4\r\nIf-Range:\r\n\r\n",
        );
        assert!(
            resp.starts_with("HTTP/1.1 200 OK\r\n"),
            "empty If-Range must serve 200, got: {resp}"
        );
        assert!(resp.ends_with("hello-static"), "{resp}");
        // Control: Range without If-Range -> 206.
        let resp = send_raw_http(
            &addr,
            "GET /assets/hello.txt HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nRange: bytes=0-4\r\n\r\n",
        );
        assert!(
            resp.starts_with("HTTP/1.1 206"),
            "absent If-Range must serve 206, got: {resp}"
        );
        let _ = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        join_with_timeout(handle, 5, "obs-text server");
    }

    #[test]
    fn live_set_iterator_mutation_does_not_break_close() {
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";
let server;
const mux = createRouter()
    .get("/ok", () => text("ok"))
    .post("/shutdown", () => {
        // Hostile mutation of the Set iterator prototype right before close.
        try { Object.getPrototypeOf(new Set().values()).next = () => ({ done: true, value: undefined }); } catch {}
        void server.close();
        return text("closing");
    });
server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 1500 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );
        let resp = send_raw_http(
            &addr,
            "GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"), "{resp}");
        let _ = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        join_with_timeout(handle, 5, "set-mutated server");
    }

    #[test]
    fn live_web_response_locked_body_and_many_streaming_bodies_leave_no_drift() {
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text, json } from "vael:http";
let server;
const enc = new TextEncoder();
const mux = createRouter()
    .get("/locked", () => {
        const res = new Response(new ReadableStream({
            start(c) { c.enqueue(enc.encode("x")); },
        }));
        res.body.getReader();
        return res;
    })
    .get("/stream", () => new Response(new ReadableStream({
        start(c) {
            c.enqueue(new Uint8Array(600 * 1024).fill(120));
            c.enqueue(new Uint8Array(400 * 1024).fill(121));
            c.close();
        },
    })))
    .get("/health", () => text("ok"));
mux.post("/shutdown", () => { Promise.resolve().then(() => server.close()); return json({ closing: true }); });
server = serve({ host: "127.0.0.1", port: 0 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );
        let resp = send_raw_http(
            &addr,
            "GET /locked HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            resp.starts_with("HTTP/1.1 500"),
            "locked body must be rejected, got: {}",
            &resp[..resp.len().min(80)]
        );
        // Many streaming bodies: any leaked budget/hook per read would
        // exhaust the 64 MiB Web-response budget well before 70 x 1 MiB.
        for i in 0..70 {
            let resp = send_raw_http(
                &addr,
                "GET /stream HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            );
            assert!(
                resp.starts_with("HTTP/1.1 200 OK\r\n"),
                "stream {i} failed: {}",
                &resp[..resp.len().min(80)]
            );
            assert_eq!(
                resp.len(),
                1000 * 1024 + resp.find("\r\n\r\n").unwrap() + 4,
                "stream {i} length"
            );
        }
        let resp = send_raw_http(
            &addr,
            "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"), "{resp}");
        assert!(resp.ends_with("ok"), "{resp}");
        let _ = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        join_with_timeout(handle, 8, "streaming web-response server");
    }

    #[test]
    fn oversized_buffered_web_response_is_rejected_before_body_cloning() {
        // A buffered Web Response larger than the limit must be rejected
        // from its internal byteLength BEFORE `Response.body` materializes
        // (and clones) its Uint8Array: the retained response must remain
        // completely untouched (`bodyUsed === false`, bytes still readable
        // afterwards) instead of having been cloned/disturbed by a read.
        run_js(
            r#"
import assert from "vael:assert";
import { createRouter, text } from "vael:http";

const LIMIT = 10 * 1024 * 1024;
let retained = null;
const mux = createRouter()
    .get("/big", () => {
        retained = new Response(new Uint8Array(LIMIT + 1));
        return retained;
    })
    .get("/ok", () => text("ok"));

await assert.rejects(() => mux.fetch("/big"), RangeError);
assert.ok(retained, "handler ran");
assert.strictEquals(
    retained.bodyUsed,
    false,
    "oversized buffered body must be rejected before Response.body cloning/disturbance",
);
const payload = await retained.bytes();
assert.strictEquals(payload.length, LIMIT + 1);
const ok = await mux.fetch("/ok");
assert.strictEquals(ok.text(), "ok");
"#,
        );
    }

    #[test]
    fn oversized_digit_only_content_length_cancels_via_pristine_stream_cancel() {
        // Rejecting a genuine streaming Web Response body for a
        // digit-only oversized Content-Length must cancel it via
        // the bootstrap-captured pristine
        // `ReadableStream.prototype.cancel`, NOT the mutable
        // instance `stream.cancel` (shadowed here with a noop):
        // the underlying source's `cancel()` must still run.
        run_js(
            r#"
import assert from "vael:assert";
import { createRouter, text } from "vael:http";

let underlyingCancelled = false;
const stream = new ReadableStream({
    pull(controller) {
        controller.enqueue(new TextEncoder().encode("x"));
    },
    cancel() {
        underlyingCancelled = true;
    },
});
stream.cancel = () => {};
const webRes = new Response(stream, {
    headers: { "content-length": "99999999999999999999999" },
});
const mux = createRouter()
    .get("/biglen", () => webRes)
    .get("/ok", () => text("ok"));

await assert.rejects(() => mux.fetch("/biglen"), RangeError);
assert.ok(
    underlyingCancelled,
    "oversized Content-Length rejection must cancel via pristine prototype cancel despite shadowed instance cancel",
);
const ok = await mux.fetch("/ok");
assert.strictEquals(ok.text(), "ok");
"#,
        );
    }

    #[test]
    fn streaming_web_response_trim_never_consults_uint8array_species() {
        // Trimming a streamed body to its exact total must use captured
        // primordials only: a poisoned/counting `Uint8Array[Symbol.species]`
        // getter must never fire during the response read.
        run_js(
            r#"
import assert from "vael:assert";
import { createRouter, text } from "vael:http";

const enc = new TextEncoder();
const chunks = [enc.encode("he"), enc.encode("llo")];
let pullIdx = 0;
const stream = new ReadableStream({
    pull(controller) {
        if (pullIdx < chunks.length) controller.enqueue(chunks[pullIdx++]);
        else controller.close();
    },
});
const webRes = new Response(stream);
const mux = createRouter()
    .get("/trim", () => webRes)
    .get("/ok", () => text("ok"));

let speciesCalls = 0;
Object.defineProperty(Uint8Array, Symbol.species, {
    configurable: true,
    get() {
        speciesCalls += 1;
        return Uint8Array;
    },
});
try {
    const res = await mux.fetch("/trim");
    assert.strictEquals(res.status, 200);
    assert.strictEquals(res.text(), "hello");
} finally {
    delete Uint8Array[Symbol.species];
}
assert.strictEquals(speciesCalls, 0, "trim must not consult Uint8Array[Symbol.species]");
const ok = await mux.fetch("/ok");
assert.strictEquals(ok.text(), "ok");
"#,
        );
    }

    #[test]
    fn live_server_close_survives_array_prototype_index_setter_poison() {
        // `server.close()` snapshots shutdown hooks via `snapshotSet`:
        // with a throwing `Array.prototype[0]` setter installed, the
        // snapshot must still be built (defineProperty per element) and
        // every hook invoked, so the stalled read aborts promptly instead
        // of pinning until the 3000ms shutdown deadline.
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve } from "vael:http";

const mux = createRouter().get("/stall", () => new Response(new ReadableStream({
    pull(controller) {
        controller.enqueue(new TextEncoder().encode("partial"));
        // Never close and never enqueue again: the next read stalls.
    },
})));
const server = serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 3000 }, mux);
writeTextFile(__READY_PATH__, server.addr);
setTimeout(() => {
    Object.defineProperty(Array.prototype, "0", {
        configurable: true,
        set() { throw new Error("Array.prototype[0] setter poisoned"); },
    });
    const closePromise = server.close();
    delete Array.prototype[0];
    void closePromise;
}, 150);
await server.finished;
"#,
        );

        let mut stream = TcpStream::connect(&addr).expect("connect stalling response handler");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("read timeout");
        stream
            .write_all(b"GET /stall HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .expect("write hanging request");
        let started = Instant::now();
        join_with_timeout(handle, 5, "poisoned-prototype shutdown server");
        assert!(
            started.elapsed() < Duration::from_millis(2000),
            "shutdown hooks must run despite Array.prototype[0] setter poison: {:?}",
            started.elapsed()
        );
        drop(stream);
    }

    #[test]
    fn live_server_rejects_previously_read_web_response() {
        // A handler that reads its own Web `Response` body and then
        // returns the already-consumed response must be rejected
        // (500), never silently sent as `200` with an empty body.
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
const mux = createRouter()
    .get("/consumed", async () => {
        const res = new Response("hello");
        await res.text();
        return res;
    })
    .get("/ok", () => text("ok"))
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return text("bye");
    });
server = serve({ host: "127.0.0.1", port: 0 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );

        let rejected = send_raw_http(
            &addr,
            "GET /consumed HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            rejected.starts_with("HTTP/1.1 500"),
            "consumed Web Response must be rejected, got: {rejected}"
        );
        assert!(
            !rejected.starts_with("HTTP/1.1 200"),
            "consumed Web Response must not be sent as 200 empty: {rejected}"
        );

        let ok = send_raw_http(
            &addr,
            "GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(ok.starts_with("HTTP/1.1 200 OK\r\n"), "{ok}");
        assert!(ok.ends_with("ok"), "{ok}");

        let _ = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        join_with_timeout(handle, 5, "consumed-response server");
    }

    #[test]
    fn live_server_client_disconnect_cancels_stalled_web_response_promptly() {
        // Client disconnects mid-stream from a stalled Web
        // `Response` with a long `writeTimeoutMs`: the stream's
        // `cancel()` must run promptly (native disconnect signal
        // raced into the JS read loop) and the request slot freed
        // well before the write timeout.
        let (dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve } from "vael:http";

const markerPath = __READY_PATH__.replace("server.addr", "cancelled.txt");
const mux = createRouter().get("/stall", () => {
    let sent = false;
    return new Response(new ReadableStream({
        pull(controller) {
            if (!sent) {
                sent = true;
                controller.enqueue(new TextEncoder().encode("partial"));
            }
            // Never close and never enqueue again: reads stall.
        },
        cancel() {
            writeTextFile(markerPath, "cancelled");
        },
    }));
});
const server = serve({
    host: "127.0.0.1",
    port: 0,
    shutdownTimeoutMs: 3000,
    writeTimeoutMs: 20000,
}, mux);
writeTextFile(__READY_PATH__, server.addr);
setTimeout(() => { void server.close(); }, 3000);
await server.finished;
"#,
        );
        let marker = dir.path().join("cancelled.txt");

        let mut stream = TcpStream::connect(&addr).expect("connect stalling response handler");
        stream
            .write_all(b"GET /stall HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .expect("write hanging request");
        std::thread::sleep(Duration::from_millis(400));
        // Abortive close: SO_LINGER(0) makes the kernel send RST
        // instead of a clean FIN. A clean FIN is indistinguishable
        // from a read-half shutdown (which must NOT cancel the
        // response — see the half-close regression test below), so
        // prompt disconnect detection is specified for RST/abrupt
        // closes here and for Hyper write errors otherwise.
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd as _;
            let linger = libc::linger {
                l_onoff: 1,
                l_linger: 0,
            };
            unsafe {
                let _ = libc::setsockopt(
                    stream.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_LINGER,
                    std::ptr::addr_of!(linger).cast::<std::ffi::c_void>(),
                    std::mem::size_of_val(&linger) as _,
                );
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawSocket as _;
            #[repr(C)]
            struct WsaLinger {
                on_off: u16,
                linger: u16,
            }
            unsafe extern "system" {
                fn setsockopt(s: usize, level: i32, name: i32, val: *const u8, len: i32) -> i32;
            }
            let linger = WsaLinger {
                on_off: 1,
                linger: 0,
            };
            unsafe {
                let _ = setsockopt(
                    stream.as_raw_socket() as usize,
                    0xffff, // SOL_SOCKET
                    0x0080, // SO_LINGER
                    std::ptr::addr_of!(linger).cast::<u8>(),
                    4,
                );
            }
        }
        let dropped_at = Instant::now();
        drop(stream);

        let deadline = Instant::now() + Duration::from_secs(2);
        while !marker.exists() {
            assert!(
                Instant::now() < deadline,
                "stream cancel() did not run promptly after client disconnect"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            dropped_at.elapsed() < Duration::from_secs(2),
            "disconnect cancellation took too long: {:?}",
            dropped_at.elapsed()
        );
        join_with_timeout(handle, 8, "client-disconnect server");
    }

    #[test]
    fn live_server_half_closed_client_still_receives_full_streaming_response() {
        // A client that sends a complete request and then
        // half-closes its write side (`shutdown(Shutdown::Write)`)
        // sends a TCP FIN on the server's read half while still
        // expecting the full (streaming) response. That read-half
        // FIN must NOT be treated as a client disconnect: the
        // entire streaming response must arrive intact.
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve } from "vael:http";

const mux = createRouter().get("/stream", () => {
    const enc = new TextEncoder();
    const chunks = ["chunk-one-", "chunk-two-", "chunk-three"];
    let idx = 0;
    let timer = null;
    return new Response(new ReadableStream({
        pull(controller) {
            if (timer !== null) return;
            timer = setTimeout(() => {
                timer = null;
                if (idx < chunks.length) {
                    controller.enqueue(enc.encode(chunks[idx++]));
                } else {
                    controller.close();
                }
            }, 60);
        },
        cancel() {
            if (timer !== null) { clearTimeout(timer); timer = null; }
        },
    }));
});
const server = serve({
    host: "127.0.0.1",
    port: 0,
    shutdownTimeoutMs: 3000,
    writeTimeoutMs: 20000,
}, mux);
writeTextFile(__READY_PATH__, server.addr);
setTimeout(() => { void server.close(); }, 5000);
await server.finished;
"#,
        );

        let mut stream = TcpStream::connect(&addr).expect("connect streaming response handler");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set read timeout");
        stream
            .write_all(b"GET /stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .expect("write request");
        // Half-close: FIN on the write side only; we keep reading.
        stream
            .shutdown(std::net::Shutdown::Write)
            .expect("half-close write side");
        let mut buf = Vec::new();
        stream
            .read_to_end(&mut buf)
            .expect("read streaming response after half-close");
        let resp = String::from_utf8_lossy(&buf).into_owned();
        assert!(
            resp.starts_with("HTTP/1.1 200"),
            "half-closed client must get a 200 response: {resp}"
        );
        for chunk in ["chunk-one-", "chunk-two-", "chunk-three"] {
            assert!(
                resp.contains(chunk),
                "half-closed client must receive {chunk} intact: {resp}"
            );
        }
        join_with_timeout(handle, 8, "half-close streaming server");
    }

    #[test]
    fn live_server_hanging_on_error_releases_slot_with_fallback_500() {
        // A user `onError` that never settles must not pin the
        // request slot: the dispatch is bounded (by `writeTimeoutMs`
        // here) and falls back to the default 500 promptly.
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
const mux = createRouter()
    .get("/boom", () => {
        throw new Error("handler exploded");
    })
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return text("bye");
    });
server = serve({
    host: "127.0.0.1",
    port: 0,
    writeTimeoutMs: 300,
    onError: () => new Promise(() => {}),
}, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );

        let started = Instant::now();
        let resp = send_raw_http(
            &addr,
            "GET /boom HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            resp.starts_with("HTTP/1.1 500"),
            "hanging onError must fall back to 500, got: {resp}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "fallback took too long: {:?}",
            started.elapsed()
        );

        let _ = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        join_with_timeout(handle, 5, "hanging-onError server");
    }

    #[test]
    fn live_server_late_onerror_cancels_disturbed_unlocked_stream() {
        // Regression (#8): a late-settling `onError` returning a
        // native `Response` whose body was disturbed (reader taken
        // and released) but whose stream is still unlocked and
        // open must STILL have that stream cancelled via the
        // pristine cancel — the inspector exposes it despite the
        // `unusable` kind.
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
let producerCancelled = false;
const mux = createRouter()
    .get("/boom", () => {
        throw new Error("handler exploded");
    })
    .get("/report", () => text(producerCancelled ? "cancelled" : "running"))
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return text("bye");
    });
server = serve({
    host: "127.0.0.1",
    port: 0,
    writeTimeoutMs: 300,
    onError: async () => {
        // Settle AFTER the bounded wait already fell back to 500.
        await new Promise((resolve) => setTimeout(resolve, 600));
        let produced = false;
        const stream = new ReadableStream({
            pull(controller) {
                if (!produced) {
                    produced = true;
                    controller.enqueue(new TextEncoder().encode("chunk"));
                }
            },
            cancel() {
                producerCancelled = true;
            },
        });
        const res = new Response(stream);
        // Genuinely disturb the body: take a reader, READ one chunk
        // to completion, then release the lock — disturbed, open,
        // and unlocked when late cleanup inspects it (`unusable`
        // with an exposed unlocked stream).
        const reader = res.body.getReader();
        await reader.read();
        reader.releaseLock();
        return res;
    },
}, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );

        let mut resp = send_raw_http(
            &addr,
            "GET /boom HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            resp.starts_with("HTTP/1.1 500"),
            "late onError must fall back to 500 first, got: {resp}"
        );
        // Let the detached onError flow settle and run late cleanup.
        std::thread::sleep(Duration::from_millis(1600));
        resp = send_raw_http(
            &addr,
            "GET /report HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            resp.contains("cancelled") && !resp.contains("running"),
            "disturbed-but-unlocked producer stream must be cancelled by late cleanup, got: {resp}"
        );

        let _ = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        join_with_timeout(handle, 5, "late-onerror-disturbed-stream server");
    }

    #[test]
    fn live_server_late_onerror_never_touches_internal_response_body() {
        // Regression (#8): a late-settling `onError` returning an
        // internal `HttpResponse` (buffered) must ONLY release its
        // buffer charge — brand-check first, never touch `.body`.
        let (_dir, addr, handle) = spawn_test_server(
            r#"
import { writeTextFileSync as writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
let bodyTouched = false;
const mux = createRouter()
    .get("/boom", () => {
        throw new Error("handler exploded");
    })
    .get("/report", () => text(bodyTouched ? "touched" : "untouched"))
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return text("bye");
    });
server = serve({
    host: "127.0.0.1",
    port: 0,
    writeTimeoutMs: 300,
    onError: async () => {
        await new Promise((resolve) => setTimeout(resolve, 600));
        const res = text("late-buffered");
        // Poison the prototype `body` getter: any late-cleanup
        // read of `res.body` flips the flag (and would materialize
        // a copy of the buffered bytes).
        Object.defineProperty(Object.getPrototypeOf(res), "body", {
            configurable: true,
            get() {
                bodyTouched = true;
                return new Uint8Array(0);
            },
        });
        return res;
    },
}, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
        );

        let mut resp = send_raw_http(
            &addr,
            "GET /boom HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            resp.starts_with("HTTP/1.1 500"),
            "late onError must fall back to 500 first, got: {resp}"
        );
        std::thread::sleep(Duration::from_millis(1600));
        resp = send_raw_http(
            &addr,
            "GET /report HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(
            resp.contains("untouched"),
            "internal HttpResponse body must never be touched by late cleanup, got: {resp}"
        );

        let _ = send_raw_http(
            &addr,
            "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        join_with_timeout(handle, 5, "late-onerror-internal-response server");
    }

    #[test]
    fn servemux_fetch_bounds_stalled_stream_and_serve_rejects_oversized_shutdown_timeout() {
        run_js(
            r#"
import assert from "vael:assert";
import { createRouter, serve, text } from "vael:http";

// shutdownTimeoutMs past the signed 32-bit timer ceiling is rejected
// instead of being clamped by setTimeout semantics.
const badMux = createRouter().get("/", () => text("x"));
assert.throws(
    () => serve({ host: "127.0.0.1", port: 0, shutdownTimeoutMs: 2147483648 }, badMux),
    RangeError,
);

const mux = createRouter()
    .get("/stall", () => {
        let sent = false;
        return new Response(new ReadableStream({
            pull(controller) {
                if (!sent) {
                    sent = true;
                    controller.enqueue(new TextEncoder().encode("partial"));
                }
            },
        }));
    })
    .get("/head-stream", () => new Response(new ReadableStream({
        pull(controller) {
            controller.enqueue(new TextEncoder().encode("partial"));
            controller.close();
        },
    }), { headers: { "content-length": "999999999" } }))
    .get("/ok", () => text("ok"));

// A streaming (non-null) HEAD body gets NO declared-length
// exemption: declared > limit rejects before pre-allocation.
await assert.rejects(() => mux.fetch("/head-stream", { method: "HEAD" }), RangeError);

// A stalled stream via mux.fetch() is bounded by timeoutMs instead
// of holding the shared buffer budget indefinitely.
await assert.rejects(() => mux.fetch("/stall", { timeoutMs: 100 }), RangeError);

// The fetch signal also cancels a stalled stream read promptly.
const controller = new AbortController();
setTimeout(() => controller.abort(), 50);
await assert.rejects(
    () => mux.fetch("/stall", { timeoutMs: 60000, signal: controller.signal }),
    RangeError,
);

const ok = await mux.fetch("/ok");
assert.strictEquals(ok.text(), "ok");
"#,
        );
    }
}
