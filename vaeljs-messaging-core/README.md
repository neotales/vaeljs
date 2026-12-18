# vaeljs-messaging-core

Engine-neutral pure-Rust async messaging core (Redis RESP2/RESP3, NATS + JetStream, AMQP 0-9-1) over TCP and `rustls` TLS.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-messaging-core --features all
```

Or select individual protocol clients (`redis`, `nats`, `amqp`):

```sh
cargo add vaeljs-messaging-core --features redis,nats
```

## What you can do 🔧

**Connect to Redis with RESP2/RESP3 pooling and Pub/Sub.** `RedisClient` negotiates RESP3 with RESP2 fallback (or an explicit `RedisProtocol`), pools stateless commands, and isolates Pub/Sub on dedicated connections.

```rust,no_run
use vaeljs_messaging_core::Zeroizing;
use vaeljs_messaging_core::redis::{RedisClient, RedisConfig, RespValue};

async fn run_redis() -> Result<(), vaeljs_messaging_core::MessagingError> {
    let config = RedisConfig {
        host: "redis.example.com".to_owned(),
        port: 6379,
        tls: true,
        password: Some(Zeroizing::new("secret".to_owned())),
        ..RedisConfig::default()
    };
    let client = RedisClient::connect(config).await?;
    let pong = client.command(&[b"PING".to_vec()]).await?;
    assert_eq!(pong, RespValue::SimpleString("PONG".to_owned()));
    client.close().await;
    Ok(())
}
```

**Publish, subscribe, request-reply, and access JetStream over NATS.** `NatsClient` manages the `INFO`/`CONNECT` handshake, optional TLS upgrade, bounded subscription queues, and `$JS.API.*` JetStream helpers.

```rust,no_run
use vaeljs_messaging_core::Zeroizing;
use vaeljs_messaging_core::nats::{NatsClient, NatsConfig, NatsSubscribeOptions};

async fn run_nats() -> Result<(), vaeljs_messaging_core::MessagingError> {
    let config = NatsConfig {
        host: "nats.example.com".to_owned(),
        port: 4222,
        tls: true,
        token: Some(Zeroizing::new("token".to_owned())),
        ..NatsConfig::default()
    };
    let client = NatsClient::connect(config).await?;
    let sub = client.subscribe("events.>", NatsSubscribeOptions::default())?;
    client.publish("events.created", b"hello", None, None).await?;
    client.flush().await?;
    if let Ok(Some(msg)) = sub.next().await {
        assert_eq!(msg.payload, b"hello");
    }
    sub.unsubscribe().await?;
    client.close().await?;
    Ok(())
}
```

**Exchange messages over AMQP 0-9-1 channels and consumers.** `AmqpConnection` multiplexes `AmqpChannel` handles with SASL PLAIN authentication, heartbeats, exchange/queue declarations, `Basic.Publish`, `Basic.Get`, and `Basic.Consume`.

```rust,no_run
use vaeljs_messaging_core::Zeroizing;
use vaeljs_messaging_core::amqp::{
    AmqpConfig, AmqpConnection, BasicProperties, QueueDeclareOptions,
};

async fn run_amqp() -> Result<(), vaeljs_messaging_core::MessagingError> {
    let config = AmqpConfig {
        host: "broker.example.com".to_owned(),
        port: 5671,
        tls: true,
        username: "app".to_owned(),
        password: Zeroizing::new("secret".to_owned()),
        ..AmqpConfig::default()
    };
    let conn = AmqpConnection::connect(config).await?;
    let ch = conn.create_channel().await?;
    ch.declare_queue(
        "jobs",
        QueueDeclareOptions {
            durable: true,
            ..Default::default()
        },
    )
    .await?;
    ch.publish("", "jobs", b"work", false, false, BasicProperties::default())
        .await?;
    conn.close().await?;
    Ok(())
}
```

## Scope

`vaeljs-messaging-core` provides pure-Rust async protocol clients (`#![forbid(unsafe_code)]`) shared by the `vael:redis`, `vael:nats`, and `vael:amqp` V8 bindings in [`vaeljs-core`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-core/README.md). It has no JavaScript engine dependency.

All three protocol modules share:

* **Fail-closed TLS transport:** `rustls` + `ring` + `webpki-roots` with strict hostname validation when `tls: true` (and NATS rejects plaintext if the server advertises `tls_required: true`).
* **Credential hygiene:** `Zeroizing<String>` credential buffers and redacted `Debug` implementations (`host`, `username`, `password`, and `token` print as `[REDACTED]`).
* **Static redacted errors:** `MessagingError` returns fixed descriptions classified by `MessagingErrorKind` without echoing hosts, passwords, tokens, or broker payloads.
* **Bounded frames and queues:** `MAX_FRAME_BYTES` (`16 MiB`), `MAX_HOST_BYTES` (`255`), `MAX_RESP_DEPTH` (`32`), `MAX_FIELD_TABLE_DEPTH` (`16`), and bounded per-subscription/consumer queues (`10_000` messages) with shared `Instant` deadlines.

## Features

| Feature | Default | What it enables |
| --- | --- | --- |
| `redis` | No | `vaeljs_messaging_core::redis` (`RedisClient`, `RedisConfig`, `RedisProtocol`, `RespValue`, `RedisSubscription`). |
| `nats` | No | `vaeljs_messaging_core::nats` (`NatsClient`, `NatsConfig`, `NatsSubscription`, `JetStreamClient`). |
| `amqp` | No | `vaeljs_messaging_core::amqp` (`AmqpConnection`, `AmqpConfig`, `AmqpChannel`, `AmqpConsumer`). |
| `all` | No | Enables `redis`, `nats`, and `amqp`. |

## Limitations

* **Async Tokio runtime required:** Built on `tokio` sockets and tasks; there is no synchronous/QuickJS client surface (`vjs-lite` does not expose `vael:redis`, `vael:nats`, or `vael:amqp`).
* **Plaintext is allowed when `tls: false`:** `RedisConfig::default()`, `NatsConfig::default()`, and `AmqpConfig::default()` default `tls` to `false` for local development; set `tls: true` for production links.
* **No custom CA or mTLS client certificates:** TLS uses `webpki-roots` server verification only.
* **No SSRF/host allowlist:** Clients connect using the host process's network authority.

## Verification

```sh
cargo test -p vaeljs-messaging-core --all-features --all-targets
cargo clippy -p vaeljs-messaging-core --all-features --all-targets -- -D warnings
cargo doc -p vaeljs-messaging-core --all-features --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md).
