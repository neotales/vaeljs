//! V8/`deno_core` host ops for `vael:s3`.
//!
//! The shared JS facade ([`vaeljs_std::s3::JS_FACADE`]) validates options and
//! serializes a camelCase config/args pair; these ops parse the JSON and
//! dispatch to the engine-neutral [`vaeljs_std::s3`] core. Async variants run
//! on `spawn_blocking`; sync variants run inline. No Tokio types leak into
//! the core itself.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::rc::Rc;

use deno_core::OpState;
use deno_core::ToV8;
use deno_core::op2;
use deno_core::v8;
use deno_error::JsErrorBox;
use serde_json::Value as JsonValue;
use vaeljs_std::s3::{S3Error, S3ErrorCode, dispatch_s3_json};

struct S3State {
    driver: Option<tokio::runtime::Handle>,
}

impl S3State {
    fn capture() -> Self {
        Self {
            driver: tokio::runtime::Handle::try_current().ok(),
        }
    }
}

fn parse_json_arg(text: &str, label: &str) -> Result<JsonValue, S3Error> {
    serde_json::from_str(text).map_err(|_| {
        S3Error::new(
            S3ErrorCode::InvalidOption,
            format!("{label} must be valid JSON"),
        )
    })
}

fn run_dispatch(op: &str, config_json: &str, args_json: &str) -> String {
    let config = match parse_json_arg(config_json, "s3 client config") {
        Ok(v) => v,
        Err(err) => {
            return serde_json::json!({
                "ok": false,
                "code": err.code.as_str(),
                "message": err.message,
                "retryable": false,
            })
            .to_string();
        }
    };
    let args = match parse_json_arg(args_json, "s3 operation arguments") {
        Ok(v) => v,
        Err(err) => {
            return serde_json::json!({
                "ok": false,
                "code": err.code.as_str(),
                "message": err.message,
                "retryable": false,
            })
            .to_string();
        }
    };
    dispatch_s3_json(op, &config, &args).to_string()
}

struct S3OutcomeText(String);

impl<'a> ToV8<'a> for S3OutcomeText {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let text = v8::String::new(scope, &self.0)
            .ok_or_else(|| JsErrorBox::generic("s3 outcome string allocation failed"))?;
        Ok(text.into())
    }
}

#[op2]
#[string]
fn op_vael_s3_call(
    #[string] op: String,
    #[string] config_json: String,
    #[string] args_json: String,
) -> String {
    run_dispatch(&op, &config_json, &args_json)
}

#[op2]
async fn op_vael_s3_call_async(
    state: Rc<RefCell<OpState>>,
    #[string] op: String,
    #[string] config_json: String,
    #[string] args_json: String,
) -> S3OutcomeText {
    let join = if tokio::runtime::Handle::try_current().is_ok() {
        tokio::task::spawn_blocking(move || run_dispatch(&op, &config_json, &args_json))
    } else {
        let driver = state
            .borrow()
            .try_borrow::<S3State>()
            .and_then(|s| s.driver.clone());
        match driver {
            Some(driver) => {
                driver.spawn_blocking(move || run_dispatch(&op, &config_json, &args_json))
            }
            None => {
                return S3OutcomeText(
                    serde_json::json!({
                        "ok": false,
                        "code": "VAEL_S3_NETWORK",
                        "message": "async s3 requires a Tokio runtime",
                        "retryable": false,
                    })
                    .to_string(),
                );
            }
        }
    };
    match join.await {
        Ok(text) => S3OutcomeText(text),
        Err(_) => S3OutcomeText(
            serde_json::json!({
                "ok": false,
                "code": "VAEL_S3_NETWORK",
                "message": "s3 worker task panicked or was cancelled",
                "retryable": true,
            })
            .to_string(),
        ),
    }
}

#[op2]
#[string]
fn op_vael_s3_env_get(#[string] name: String) -> Option<String> {
    std::env::var(&name).ok()
}

#[op2(fast)]
fn op_vael_s3_is_proxy(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_proxy()
}

deno_core::extension!(
    vaeljs_s3,
    ops = [
        op_vael_s3_call,
        op_vael_s3_call_async,
        op_vael_s3_env_get,
        op_vael_s3_is_proxy,
    ],
    state = |state| {
        state.put(S3State::capture());
    },
    docs = "S3 object storage ops behind `Vael.getBuiltInModule(\"vael:s3\")`."
);
