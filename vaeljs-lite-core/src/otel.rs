//! Native QuickJS `vael:otel` host bindings (non-`wasm32` only).
//!
//! All OTLP state lives in a context-local [`RefCell`] table; these synchronous
//! host functions only map bounded JSON text to the shared
//! [`vaeljs_std::otel::ExporterTable`] bridge and return fixed safe outcomes.
//! No Tokio, V8, resolved endpoint, header or credential crosses this boundary.

use std::collections::HashMap;
use std::rc::Rc;

use rquickjs::{
    Ctx, Exception, Function, Object, Result, String as JsString, Value, function::Rest,
};
use vaeljs_std::otel::model::Signal;
use vaeljs_std::otel::{
    Admission, ControlKind, DropReason, ErrorCode, ExporterState, ExporterTable, OtelError, Poll,
    Prepared, SignalStats, Stats, Ticket,
};

use crate::native::{define_own_prop, new_null_proto_object};

const ENV_KEYS: &[&str] = &[
    "OTEL_SDK_DISABLED",
    "OTEL_EXPORTER_OTLP_ENDPOINT",
    "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
    "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT",
    "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
    "OTEL_EXPORTER_OTLP_PROTOCOL",
    "OTEL_EXPORTER_OTLP_COMPRESSION",
    "OTEL_EXPORTER_OTLP_TIMEOUT",
    "OTEL_EXPORTER_OTLP_HEADERS",
    "OTEL_SERVICE_NAME",
    "OTEL_RESOURCE_ATTRIBUTES",
    "OTEL_TRACES_SAMPLER",
    "OTEL_TRACES_SAMPLER_ARG",
    "VAEL_OTEL_LOG_LEVEL",
    "OTEL_BSP_MAX_QUEUE_SIZE",
    "OTEL_BSP_MAX_EXPORT_BATCH_SIZE",
    "OTEL_BSP_SCHEDULE_DELAY",
    "OTEL_METRIC_EXPORT_INTERVAL",
    "OTEL_METRIC_EXPORT_TIMEOUT",
];

/// Per-runtime OTLP exporter table and opaque ticket map.
pub(crate) struct OtelState {
    table: ExporterTable,
    tickets: HashMap<u64, (u64, ControlKind, Ticket)>,
    next_ticket: u64,
}

impl OtelState {
    pub(crate) fn new() -> Self {
        Self {
            table: ExporterTable::new(),
            tickets: HashMap::new(),
            next_ticket: 1,
        }
    }

    pub(crate) fn shutdown(&mut self) {
        let _ = self.table.close_all();
        self.tickets.clear();
    }
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn ok_unit() -> String {
    "{\"ok\":true}".to_owned()
}

fn ok_value(value: &str) -> String {
    format!("{{\"ok\":true,\"value\":{value}}}")
}

fn err_outcome(err: &OtelError) -> String {
    let mut out = format!("{{\"ok\":false,\"code\":\"{}\"", err.code().as_str());
    if let Some(signal) = err.signal() {
        out.push_str(&format!(",\"signal\":\"{}\"", signal.as_str()));
    }
    if let Some(status) = err.status() {
        out.push_str(&format!(",\"status\":{status}"));
    }
    if let Some(rejected) = err.rejected() {
        out.push_str(&format!(",\"rejected\":{rejected}"));
    }
    if !err.message().is_empty() {
        out.push_str(&format!(",\"message\":\"{}\"", json_escape(err.message())));
    }
    out.push('}');
    out
}

fn err_code(code: ErrorCode, message: &'static str) -> String {
    err_outcome(&OtelError::new(code, message))
}

fn err_telemetry(code: &str, message: &'static str) -> String {
    format!(
        "{{\"ok\":false,\"code\":\"{code}\",\"message\":\"{}\"}}",
        json_escape(message)
    )
}

fn prepared_outcome(prepared: &Prepared) -> String {
    let threshold = match prepared.sampler_threshold {
        Some(value) => format!("\"{value}\""),
        None => "null".to_owned(),
    };
    let value = format!(
        "{{\"id\":{},\"enabled\":{},\"level\":\"{}\",\"metricIntervalMs\":{},\"sampler\":\"{}\",\"samplerThreshold\":{}}}",
        prepared.id,
        if prepared.enabled { "true" } else { "false" },
        prepared.level.as_str(),
        prepared.metric_interval_ms,
        prepared.sampler.as_str(),
        threshold
    );
    ok_value(&value)
}

fn state_text(state: ExporterState) -> &'static str {
    match state {
        ExporterState::Disabled => "disabled",
        ExporterState::Running => "running",
        ExporterState::Closing => "closing",
        ExporterState::Closed => "closed",
    }
}

fn signal_stats_json(stats: &SignalStats) -> String {
    let mut out = format!(
        "{{\"queued\":{},\"inFlight\":{},\"accepted\":{},\"sent\":{},\"dropped\":{},\"failed\":{},\"rejected\":{},\"retries\":{},\"warnings\":{},\"sampledOut\":{}",
        stats.queued,
        stats.in_flight,
        stats.accepted,
        stats.sent,
        stats.dropped,
        stats.failed,
        stats.rejected,
        stats.retries,
        stats.warnings,
        stats.sampled_out
    );
    if let Some(code) = stats.last_error_code {
        out.push_str(&format!(",\"lastErrorCode\":\"{}\"", code.as_str()));
    }
    out.push('}');
    out
}

fn stats_json(stats: &Stats) -> String {
    format!(
        "{{\"state\":\"{}\",\"logs\":{},\"traces\":{},\"metrics\":{}}}",
        state_text(stats.state),
        signal_stats_json(&stats.logs),
        signal_stats_json(&stats.traces),
        signal_stats_json(&stats.metrics)
    )
}

fn admission_json(admission: Admission) -> String {
    ok_value(&format!(
        "{{\"admitted\":{},\"dropped\":{}}}",
        admission.admitted(),
        admission.dropped()
    ))
}

fn parse_signal(text: &str) -> Option<Signal> {
    Signal::parse(text)
}

fn parse_control_kind(text: &str) -> Option<ControlKind> {
    match text {
        "collect" => Some(ControlKind::Collect),
        "flush" => Some(ControlKind::Flush),
        "shutdown" => Some(ControlKind::Shutdown),
        _ => None,
    }
}

fn parse_drop_reason(text: &str) -> Option<DropReason> {
    match text {
        "overflow" => Some(DropReason::Overflow),
        "encoding" => Some(DropReason::Encoding),
        "sampledOut" => Some(DropReason::SampledOut),
        "observableWarning" => Some(DropReason::ObservableWarning),
        _ => None,
    }
}

fn need_string<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &'static str) -> Result<String> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, message));
    }
    let text =
        JsString::from_value(value.clone()).map_err(|_| Exception::throw_type(ctx, message))?;
    text.to_string()
        .map_err(|_| Exception::throw_type(ctx, "string contains an unpaired UTF-16 surrogate"))
}

fn need_number<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &'static str) -> Result<f64> {
    if !value.is_number() {
        return Err(Exception::throw_type(ctx, message));
    }
    value
        .as_number()
        .ok_or_else(|| Exception::throw_type(ctx, message))
}

fn need_u64<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &'static str) -> Result<u64> {
    let n = need_number(ctx, value, message)?;
    if !n.is_finite() || n < 0.0 || n.fract() != 0.0 || n > 9_007_199_254_740_991.0 {
        return Err(Exception::throw_type(ctx, message));
    }
    Ok(n as u64)
}

fn need_u32<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &'static str) -> Result<u32> {
    let n = need_u64(ctx, value, message)?;
    u32::try_from(n).map_err(|_| Exception::throw_type(ctx, message))
}

fn string_value<'js>(ctx: &Ctx<'js>, text: &str) -> Result<Value<'js>> {
    Ok(JsString::from_str(ctx.clone(), text)?.into_value())
}

fn args_count(args: &[Value<'_>], expected: usize) -> bool {
    args.len() == expected
}

fn with_state<'js, R>(ctx: &Ctx<'js>, f: impl FnOnce(&super::vael::VaelState) -> R) -> Result<R> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    Ok(f(&state))
}

fn snapshot_env(state: &super::vael::VaelState) -> HashMap<String, String> {
    // Permission gate: OTLP env lookups go through `env:read` in checked
    // mode; denied keys are omitted (fail closed).
    let snap = crate::perm_state::PermSnapshot {
        engine: std::sync::Arc::clone(&state.permissions),
        cwd: state.permission_cwd.clone(),
        fast_path: state.permission_fast_path,
    };
    let allowed = |key: &str| {
        snap.fast_path
            || crate::perm_state::check_env_snapshot(
                &snap,
                vaeljs_module_policy::permissions::EnvVerb::Read,
                key,
                "vael:otel",
                "snapshotEnv",
            )
            .is_ok()
    };
    let mut out = HashMap::new();
    if state.is_worker {
        let store = state.env_store.borrow();
        for key in ENV_KEYS {
            if allowed(key)
                && let Some(value) = store.get_vael(key)
            {
                out.insert((*key).to_owned(), value);
            }
        }
    } else {
        for key in ENV_KEYS {
            if allowed(key)
                && let Some(value) = vaeljs_std::env::process::get(key)
            {
                out.insert((*key).to_owned(), value);
            }
        }
    }
    out
}

fn host_prepare<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 1) {
        return Err(Exception::throw_type(&ctx, "prepare takes one argument"));
    }
    let options_json = need_string(&ctx, &args.0[0], "options must be a JSON string")?;
    let precheck = with_state(&ctx, |state| {
        if !state.otel_allowed {
            return Some(err_code(
                ErrorCode::Policy,
                "OTLP export is disabled by host builtin policy",
            ));
        }
        if state.telemetry_locked {
            return Some(err_telemetry(
                "VAEL_TELEMETRY_PROVIDER_LOCKED",
                "telemetry provider is locked",
            ));
        }
        if state.in_virtual_fs {
            return Some(err_code(
                ErrorCode::Policy,
                "OTLP export is unavailable in virtual-fs mode",
            ));
        }
        if !state.reactor.borrow().allow_host_workers() {
            return Some(err_code(
                ErrorCode::Unavailable,
                "host workers are disabled",
            ));
        }
        None
    })?;
    if let Some(outcome) = precheck {
        return string_value(&ctx, &outcome);
    }
    let env = with_state(&ctx, snapshot_env)?;
    let outcome = with_state(&ctx, |state| {
        let mut otel = state.otel_state.borrow_mut();
        match otel.as_mut() {
            Some(otel) => match otel
                .table
                .prepare(&options_json, |key| env.get(key).cloned())
            {
                Ok(prepared) => prepared_outcome(&prepared),
                Err(err) => err_outcome(&err),
            },
            None => err_code(ErrorCode::Internal, "OTLP state is unavailable"),
        }
    })?;
    string_value(&ctx, &outcome)
}

fn host_activate<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 1) {
        return Err(Exception::throw_type(&ctx, "activate takes one argument"));
    }
    let id = need_u32(&ctx, &args.0[0], "exporter id must be a number")?;
    let outcome = with_state(&ctx, |state| {
        if !state.otel_allowed {
            return err_code(
                ErrorCode::Policy,
                "OTLP export is disabled by host builtin policy",
            );
        }
        let mut otel = state.otel_state.borrow_mut();
        match otel.as_mut() {
            Some(otel) => match otel.table.activate(u64::from(id)) {
                Ok(()) => ok_unit(),
                Err(err) => err_outcome(&err),
            },
            None => err_code(ErrorCode::Internal, "OTLP state is unavailable"),
        }
    })?;
    string_value(&ctx, &outcome)
}

fn host_enqueue<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 4) {
        return Err(Exception::throw_type(&ctx, "enqueue takes four arguments"));
    }
    let id = need_u32(&ctx, &args.0[0], "exporter id must be a number")?;
    let signal_text = need_string(&ctx, &args.0[1], "signal must be a string")?;
    let text = need_string(&ctx, &args.0[2], "record text must be a string")?;
    let collection = need_u16(&ctx, &args.0[3], "collection ticket must be a number")?;
    let Some(signal) = parse_signal(&signal_text) else {
        return string_value(&ctx, &err_code(ErrorCode::Config, "unknown OTLP signal"));
    };
    let outcome = with_state(&ctx, |state| {
        let mut otel = state.otel_state.borrow_mut();
        let Some(otel) = otel.as_mut() else {
            return err_code(ErrorCode::Internal, "OTLP state is unavailable");
        };
        let ticket = if collection == 0 {
            None
        } else {
            match otel.tickets.get(&u64::from(collection)) {
                Some((_, _, ticket)) => Some(*ticket),
                None => return err_code(ErrorCode::Closed, "stale collection ticket"),
            }
        };
        match otel.table.enqueue(u64::from(id), signal, &text, ticket) {
            Ok(admission) => admission_json(admission),
            Err(err) => err_outcome(&err),
        }
    })?;
    string_value(&ctx, &outcome)
}

fn need_u16<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &'static str) -> Result<u16> {
    let n = need_u32(ctx, value, message)?;
    u16::try_from(n).map_err(|_| Exception::throw_type(ctx, message))
}

fn host_note_drop<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 4) {
        return Err(Exception::throw_type(&ctx, "noteDrop takes four arguments"));
    }
    let id = need_u32(&ctx, &args.0[0], "exporter id must be a number")?;
    let signal_text = need_string(&ctx, &args.0[1], "signal must be a string")?;
    let reason_text = need_string(&ctx, &args.0[2], "reason must be a string")?;
    let count = need_u64(&ctx, &args.0[3], "count must be a number")?;
    let Some(signal) = parse_signal(&signal_text) else {
        return string_value(&ctx, &err_code(ErrorCode::Config, "unknown OTLP signal"));
    };
    let Some(reason) = parse_drop_reason(&reason_text) else {
        return string_value(
            &ctx,
            &err_code(ErrorCode::Config, "unknown OTLP drop reason"),
        );
    };
    let outcome = with_state(&ctx, |state| {
        let mut otel = state.otel_state.borrow_mut();
        match otel.as_mut() {
            Some(otel) => match otel.table.note_drop(u64::from(id), signal, reason, count) {
                Ok(()) => ok_unit(),
                Err(err) => err_outcome(&err),
            },
            None => err_code(ErrorCode::Internal, "OTLP state is unavailable"),
        }
    })?;
    string_value(&ctx, &outcome)
}

fn host_begin<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 3) {
        return Err(Exception::throw_type(&ctx, "begin takes three arguments"));
    }
    let id = need_u32(&ctx, &args.0[0], "exporter id must be a number")?;
    let kind_text = need_string(&ctx, &args.0[1], "kind must be a string")?;
    let timeout_ms = need_u32(&ctx, &args.0[2], "timeout must be a number")?;
    let Some(kind) = parse_control_kind(&kind_text) else {
        return string_value(
            &ctx,
            &err_code(ErrorCode::Config, "unknown OTLP control kind"),
        );
    };
    let outcome = with_state(&ctx, |state| {
        let mut otel = state.otel_state.borrow_mut();
        let Some(otel) = otel.as_mut() else {
            return err_code(ErrorCode::Internal, "OTLP state is unavailable");
        };
        match otel.table.begin(u64::from(id), kind, timeout_ms) {
            Ok(ticket) => {
                if otel.next_ticket == 0 || otel.next_ticket == u64::MAX {
                    return err_code(ErrorCode::Internal, "ticket ID space exhausted");
                }
                let token = otel.next_ticket;
                otel.next_ticket += 1;
                otel.tickets.insert(token, (u64::from(id), kind, ticket));
                ok_value(&format!("{{\"ticket\":{token}}}"))
            }
            Err(err) => err_outcome(&err),
        }
    })?;
    string_value(&ctx, &outcome)
}

fn host_remaining<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 1) {
        return Err(Exception::throw_type(&ctx, "remaining takes one argument"));
    }
    let ticket_id = need_u32(&ctx, &args.0[0], "ticket must be a number")?;
    let outcome = with_state(&ctx, |state| {
        let mut otel = state.otel_state.borrow_mut();
        let Some(otel) = otel.as_mut() else {
            return err_code(ErrorCode::Internal, "OTLP state is unavailable");
        };
        let remaining = match otel.tickets.get(&u64::from(ticket_id)) {
            Some((_, _, ticket)) => otel.table.remaining(*ticket),
            None => 0,
        };
        ok_value(&format!("{remaining}"))
    })?;
    string_value(&ctx, &outcome)
}

fn host_seal<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 1) {
        return Err(Exception::throw_type(&ctx, "seal takes one argument"));
    }
    let ticket_id = need_u32(&ctx, &args.0[0], "ticket must be a number")?;
    let outcome = with_state(&ctx, |state| {
        let mut otel = state.otel_state.borrow_mut();
        let Some(otel) = otel.as_mut() else {
            return err_code(ErrorCode::Internal, "OTLP state is unavailable");
        };
        let token = u64::from(ticket_id);
        let Some((_, kind, ticket)) = otel.tickets.get(&token).copied() else {
            return err_code(ErrorCode::Closed, "stale lifecycle ticket");
        };
        let result = otel.table.seal(ticket);
        if kind == ControlKind::Collect && result.is_ok() {
            otel.tickets.remove(&token);
        }
        match result {
            Ok(()) => ok_unit(),
            Err(err) => err_outcome(&err),
        }
    })?;
    string_value(&ctx, &outcome)
}

fn host_release<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 1) {
        return Err(Exception::throw_type(&ctx, "release takes one argument"));
    }
    let ticket_id = need_u32(&ctx, &args.0[0], "ticket must be a number")?;
    let outcome = with_state(&ctx, |state| {
        let mut otel = state.otel_state.borrow_mut();
        let Some(otel) = otel.as_mut() else {
            return err_code(ErrorCode::Internal, "OTLP state is unavailable");
        };
        let token = u64::from(ticket_id);
        let Some((_, _, ticket)) = otel.tickets.remove(&token) else {
            return ok_unit();
        };
        match otel.table.release(ticket) {
            Ok(()) => ok_unit(),
            Err(err) => err_outcome(&err),
        }
    })?;
    string_value(&ctx, &outcome)
}

fn host_poll<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 1) {
        return Err(Exception::throw_type(&ctx, "poll takes one argument"));
    }
    let ticket_id = need_u32(&ctx, &args.0[0], "ticket must be a number")?;
    let outcome = with_state(&ctx, |state| {
        let mut otel = state.otel_state.borrow_mut();
        let Some(otel) = otel.as_mut() else {
            return err_code(ErrorCode::Internal, "OTLP state is unavailable");
        };
        let token = u64::from(ticket_id);
        let Some((_, _, ticket)) = otel.tickets.get(&token).copied() else {
            return ok_value("{\"state\":\"consumed\"}");
        };
        match otel.table.poll(ticket) {
            Poll::Pending => ok_value("{\"state\":\"pending\"}"),
            Poll::Consumed => {
                otel.tickets.remove(&token);
                ok_value("{\"state\":\"consumed\"}")
            }
            Poll::Ready(completion) => {
                otel.tickets.remove(&token);
                let result = match &completion.result {
                    Ok(()) => "{\"ok\":true}".to_owned(),
                    Err(err) => {
                        let mut result =
                            format!("{{\"ok\":false,\"code\":\"{}\"", err.code().as_str());
                        if let Some(signal) = err.signal() {
                            result.push_str(&format!(",\"signal\":\"{}\"", signal.as_str()));
                        }
                        if let Some(status) = err.status() {
                            result.push_str(&format!(",\"status\":{status}"));
                        }
                        if let Some(rejected) = err.rejected() {
                            result.push_str(&format!(",\"rejected\":{rejected}"));
                        }
                        if !err.message().is_empty() {
                            result.push_str(&format!(
                                ",\"message\":\"{}\"",
                                json_escape(err.message())
                            ));
                        }
                        result.push('}');
                        result
                    }
                };
                ok_value(&format!(
                    "{{\"state\":\"ready\",\"result\":{},\"stats\":{}}}",
                    result,
                    stats_json(&completion.stats)
                ))
            }
        }
    })?;
    string_value(&ctx, &outcome)
}

fn host_cancel<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 1) {
        return Err(Exception::throw_type(&ctx, "cancel takes one argument"));
    }
    let id = need_u32(&ctx, &args.0[0], "exporter id must be a number")?;
    let slot = u64::from(id);
    let outcome = with_state(&ctx, |state| {
        let mut otel = state.otel_state.borrow_mut();
        let Some(otel) = otel.as_mut() else {
            return err_code(ErrorCode::Internal, "OTLP state is unavailable");
        };
        let result = otel.table.cancel(slot);
        if result.is_ok() {
            otel.tickets
                .retain(|_, (owner, _kind, _ticket)| *owner != slot);
        }
        match result {
            Ok(()) => ok_unit(),
            Err(err) => err_outcome(&err),
        }
    })?;
    string_value(&ctx, &outcome)
}

fn host_stats<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 1) {
        return Err(Exception::throw_type(&ctx, "stats takes one argument"));
    }
    let id = need_u32(&ctx, &args.0[0], "exporter id must be a number")?;
    let outcome = with_state(&ctx, |state| {
        let mut otel = state.otel_state.borrow_mut();
        let Some(otel) = otel.as_mut() else {
            return err_code(ErrorCode::Internal, "OTLP state is unavailable");
        };
        otel.table.reap_finished();
        match otel.table.stats(u64::from(id)) {
            Ok(stats) => ok_value(&stats_json(&stats)),
            Err(err) => err_outcome(&err),
        }
    })?;
    string_value(&ctx, &outcome)
}

fn host_is_proxy<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 1) {
        return Err(Exception::throw_type(&ctx, "isProxy takes one argument"));
    }
    Ok(Value::new_bool(ctx, args.0[0].is_proxy()))
}

fn host_schedule<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 3) {
        return Err(Exception::throw_type(
            &ctx,
            "schedule takes three arguments",
        ));
    }
    let ms = need_number(&ctx, &args.0[0], "delay must be a number")?;
    let Some(callback) = Function::from_value(args.0[1].clone()).ok() else {
        return string_value(
            &ctx,
            &err_code(ErrorCode::Internal, "timer callback is not callable"),
        );
    };
    let unref = args.0[2].as_bool().unwrap_or(false);
    let reactor = with_state(&ctx, |state| Rc::clone(&state.reactor))?;
    let outcome = match reactor
        .borrow_mut()
        .schedule_timer(&ctx, ms, callback, unref)
    {
        Ok(id) if id.is_finite() && id >= 0.0 && id.fract() == 0.0 => {
            ok_value(&format!("{}", id as u64))
        }
        Ok(_) => err_code(ErrorCode::Internal, "invalid timer handle"),
        Err(_) => err_code(ErrorCode::Unavailable, "timer allocation failed"),
    };
    string_value(&ctx, &outcome)
}

fn host_cancel_timer<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args_count(&args.0, 1) {
        return Err(Exception::throw_type(
            &ctx,
            "cancelTimer takes one argument",
        ));
    }
    let handle = need_number(&ctx, &args.0[0], "timer handle must be a number")?;
    let reactor = with_state(&ctx, |state| Rc::clone(&state.reactor))?;
    let _ = reactor.borrow_mut().cancel_timer(handle);
    string_value(&ctx, &ok_unit())
}

/// Defines the private `otelOps` host functions and `installOtel` factory on the
/// telemetry host bag while QuickJS is alive.
pub(super) fn attach_host<'js>(ctx: &Ctx<'js>, host: &Object<'js>) -> Result<()> {
    let otel_ops = new_null_proto_object(ctx)?;
    define_own_prop(
        ctx,
        &otel_ops,
        "prepare",
        Function::new(ctx.clone(), host_prepare)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "activate",
        Function::new(ctx.clone(), host_activate)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "enqueue",
        Function::new(ctx.clone(), host_enqueue)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "noteDrop",
        Function::new(ctx.clone(), host_note_drop)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "begin",
        Function::new(ctx.clone(), host_begin)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "remaining",
        Function::new(ctx.clone(), host_remaining)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "seal",
        Function::new(ctx.clone(), host_seal)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "release",
        Function::new(ctx.clone(), host_release)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "poll",
        Function::new(ctx.clone(), host_poll)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "cancel",
        Function::new(ctx.clone(), host_cancel)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "stats",
        Function::new(ctx.clone(), host_stats)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "isProxy",
        Function::new(ctx.clone(), host_is_proxy)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "schedule",
        Function::new(ctx.clone(), host_schedule)?,
    )?;
    define_own_prop(
        ctx,
        &otel_ops,
        "cancelTimer",
        Function::new(ctx.clone(), host_cancel_timer)?,
    )?;
    define_own_prop(ctx, host, "otelOps", otel_ops)?;
    let install_otel: Function<'js> =
        ctx.eval(vaeljs_builtins::telemetry::OTEL_INSTALLER_SOURCE)?;
    define_own_prop(ctx, host, "installOtel", install_otel)?;
    Ok(())
}

/// Cancels and joins every OTLP exporter while the QuickJS context is alive,
/// releasing the module persistent root before context teardown.
pub(super) fn shutdown_runtime<'js>(ctx: &Ctx<'js>) {
    if let Some(state) = ctx.userdata::<super::vael::VaelState>() {
        let taken = state.otel_state.borrow_mut().take();
        if let Some(mut otel) = taken {
            otel.shutdown();
        }
        *state.telemetry_otel.borrow_mut() = None;
        #[cfg(feature = "vael-log")]
        {
            *state.telemetry_log.borrow_mut() = None;
        }
        #[cfg(feature = "vael-trace")]
        {
            *state.telemetry_trace.borrow_mut() = None;
        }
        #[cfg(feature = "vael-metrics")]
        {
            *state.telemetry_metrics.borrow_mut() = None;
        }
    }
}
