//! V8 host ops for the opt-in `vael:otel` OTLP/HTTP exporter.
//!
//! The shared JavaScript module validates its own options and record copies;
//! these synchronous private ops forward bounded JSON text to the single
//! engine-neutral [`vaeljs_std::otel::ExporterTable`] bridge and return fixed
//! safe outcomes. Timers are wrapped around V8's `coreCreateTimer` in the
//! lazy factory, not here. No resolved endpoint, header, credential or payload
//! crosses back to JavaScript.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use deno_core::{OpState, op2, v8};
use vaeljs_std::otel::model::Signal;
use vaeljs_std::otel::{
    Admission, ControlKind, DropReason, ErrorCode, ExporterState, ExporterTable, OtelError, Poll,
    Prepared, SignalStats, Stats, Ticket,
};

/// Allowlisted OTLP environment keys mirrored from `vaeljs_std::otel::config`.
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

/// Per-isolate exporter table and opaque ticket map.
pub(crate) struct OtelState {
    table: ExporterTable,
    tickets: HashMap<u64, (u64, ControlKind, Ticket)>,
    next_ticket: u64,
    allowed: bool,
}

impl OtelState {
    pub(crate) fn new(allowed: bool) -> Self {
        Self {
            table: ExporterTable::new(),
            tickets: HashMap::new(),
            next_ticket: 1,
            allowed,
        }
    }

    pub(crate) fn cancel_all(&self) {
        let _ = self.table.close_all();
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

fn bool_text(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

fn prepared_outcome(prepared: &Prepared) -> String {
    let threshold = match prepared.sampler_threshold {
        Some(value) => format!("\"{value}\""),
        None => "null".to_owned(),
    };
    let value = format!(
        "{{\"id\":{},\"enabled\":{},\"level\":\"{}\",\"metricIntervalMs\":{},\"sampler\":\"{}\",\"samplerThreshold\":{}}}",
        prepared.id,
        bool_text(prepared.enabled),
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

fn snapshot_env(state: &OpState) -> HashMap<String, String> {
    // Permission gate: OTLP env lookups go through `env:read` in checked
    // mode; denied keys are omitted (fail closed), as is everything when
    // no permission state is installed.
    let perm = state
        .try_borrow::<crate::perm_state::PermissionRuntimeState>()
        .map(|p| {
            (
                std::sync::Arc::clone(&p.engine),
                p.is_unrestricted_fast_path(),
            )
        });
    let allowed = |key: &str| match &perm {
        Some((_, true)) => true,
        Some((engine, false)) => crate::perm_state::check_env(
            engine,
            vaeljs_module_policy::permissions::EnvVerb::Read,
            key,
            "vael:otel",
            "snapshotEnv",
        )
        .is_ok(),
        None => false,
    };
    let mut out = HashMap::new();
    if let Some(store) = state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        let store = store.clone();
        for key in ENV_KEYS {
            if allowed(key)
                && let Some(value) = store.vael_get(key)
            {
                out.insert((*key).to_owned(), value);
            }
        }
        return out;
    }
    for key in ENV_KEYS {
        if allowed(key)
            && let Some(value) = vaeljs_std::env::process::get(key)
        {
            out.insert((*key).to_owned(), value);
        }
    }
    out
}

#[op2]
#[string]
pub fn op_vael_otel_prepare(state: Rc<RefCell<OpState>>, #[string] options_json: String) -> String {
    {
        let borrowed = state.borrow();
        if borrowed
            .try_borrow::<crate::builtins::TelemetryHostState>()
            .is_some_and(|host| host.locked)
        {
            return err_code(ErrorCode::Config, "telemetry provider is locked")
                .replace("VAEL_OTEL_CONFIG", "VAEL_TELEMETRY_PROVIDER_LOCKED");
        }
    }
    let env = snapshot_env(&state.borrow());
    let mut borrowed = state.borrow_mut();
    let Some(otel) = borrowed.try_borrow_mut::<OtelState>() else {
        return err_code(ErrorCode::Internal, "OTLP state is unavailable");
    };
    if !otel.allowed {
        return err_code(
            ErrorCode::Policy,
            "OTLP export is disabled by host builtin policy",
        );
    }
    match otel
        .table
        .prepare(&options_json, |key| env.get(key).cloned())
    {
        Ok(prepared) => prepared_outcome(&prepared),
        Err(err) => err_outcome(&err),
    }
}

#[op2]
#[string]
pub fn op_vael_otel_activate(state: Rc<RefCell<OpState>>, #[smi] id: u32) -> String {
    let mut borrowed = state.borrow_mut();
    let Some(otel) = borrowed.try_borrow_mut::<OtelState>() else {
        return err_code(ErrorCode::Internal, "OTLP state is unavailable");
    };
    if !otel.allowed {
        return err_code(
            ErrorCode::Policy,
            "OTLP export is disabled by host builtin policy",
        );
    }
    match otel.table.activate(u64::from(id)) {
        Ok(()) => ok_unit(),
        Err(err) => err_outcome(&err),
    }
}

#[op2]
#[string]
pub fn op_vael_otel_enqueue(
    state: Rc<RefCell<OpState>>,
    #[smi] id: u32,
    #[string] signal_text: String,
    #[string] text: String,
    #[smi] collection: u32,
) -> String {
    let Some(signal) = parse_signal(&signal_text) else {
        return err_code(ErrorCode::Config, "unknown OTLP signal");
    };
    let mut borrowed = state.borrow_mut();
    let Some(otel) = borrowed.try_borrow_mut::<OtelState>() else {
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
}

#[op2]
#[string]
pub fn op_vael_otel_note_drop(
    state: Rc<RefCell<OpState>>,
    #[smi] id: u32,
    #[string] signal_text: String,
    #[string] reason_text: String,
    count: f64,
) -> String {
    let Some(signal) = parse_signal(&signal_text) else {
        return err_code(ErrorCode::Config, "unknown OTLP signal");
    };
    let Some(reason) = parse_drop_reason(&reason_text) else {
        return err_code(ErrorCode::Config, "unknown OTLP drop reason");
    };
    if !count.is_finite() || count < 0.0 {
        return err_code(ErrorCode::Config, "invalid drop count");
    }
    let mut borrowed = state.borrow_mut();
    let Some(otel) = borrowed.try_borrow_mut::<OtelState>() else {
        return err_code(ErrorCode::Internal, "OTLP state is unavailable");
    };
    match otel
        .table
        .note_drop(u64::from(id), signal, reason, count as u64)
    {
        Ok(()) => ok_unit(),
        Err(err) => err_outcome(&err),
    }
}

#[op2]
#[string]
pub fn op_vael_otel_begin(
    state: Rc<RefCell<OpState>>,
    #[smi] id: u32,
    #[string] kind_text: String,
    #[smi] timeout_ms: u32,
) -> String {
    let Some(kind) = parse_control_kind(&kind_text) else {
        return err_code(ErrorCode::Config, "unknown OTLP control kind");
    };
    let mut borrowed = state.borrow_mut();
    let Some(otel) = borrowed.try_borrow_mut::<OtelState>() else {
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
}

#[op2]
#[string]
pub fn op_vael_otel_remaining(state: Rc<RefCell<OpState>>, #[smi] ticket_id: u32) -> String {
    let mut borrowed = state.borrow_mut();
    let Some(otel) = borrowed.try_borrow_mut::<OtelState>() else {
        return err_code(ErrorCode::Internal, "OTLP state is unavailable");
    };
    let remaining = match otel.tickets.get(&u64::from(ticket_id)) {
        Some((_, _, ticket)) => otel.table.remaining(*ticket),
        None => 0,
    };
    ok_value(&format!("{remaining}"))
}

#[op2]
#[string]
pub fn op_vael_otel_seal(state: Rc<RefCell<OpState>>, #[smi] ticket_id: u32) -> String {
    let mut borrowed = state.borrow_mut();
    let Some(otel) = borrowed.try_borrow_mut::<OtelState>() else {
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
}

#[op2]
#[string]
pub fn op_vael_otel_release(state: Rc<RefCell<OpState>>, #[smi] ticket_id: u32) -> String {
    let mut borrowed = state.borrow_mut();
    let Some(otel) = borrowed.try_borrow_mut::<OtelState>() else {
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
}

#[op2]
#[string]
pub fn op_vael_otel_poll(state: Rc<RefCell<OpState>>, #[smi] ticket_id: u32) -> String {
    let mut borrowed = state.borrow_mut();
    let Some(otel) = borrowed.try_borrow_mut::<OtelState>() else {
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
                    let mut result = format!("{{\"ok\":false,\"code\":\"{}\"", err.code().as_str());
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
                        result
                            .push_str(&format!(",\"message\":\"{}\"", json_escape(err.message())));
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
}

#[op2]
#[string]
pub fn op_vael_otel_cancel(state: Rc<RefCell<OpState>>, #[smi] id: u32) -> String {
    let slot = u64::from(id);
    let mut borrowed = state.borrow_mut();
    let Some(otel) = borrowed.try_borrow_mut::<OtelState>() else {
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
}

#[op2]
#[string]
pub fn op_vael_otel_stats(state: Rc<RefCell<OpState>>, #[smi] id: u32) -> String {
    let mut borrowed = state.borrow_mut();
    let Some(otel) = borrowed.try_borrow_mut::<OtelState>() else {
        return err_code(ErrorCode::Internal, "OTLP state is unavailable");
    };
    otel.table.reap_finished();
    match otel.table.stats(u64::from(id)) {
        Ok(stats) => ok_value(&stats_json(&stats)),
        Err(err) => err_outcome(&err),
    }
}

#[op2(fast)]
pub fn op_vael_otel_is_proxy(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_proxy()
}

/// Closes every OTLP exporter for this isolate before the isolate drops.
pub(crate) fn shutdown_state(js: &mut deno_core::JsRuntime) {
    let state = js.op_state();
    let mut borrowed = state.borrow_mut();
    if let Some(otel) = borrowed.try_borrow::<OtelState>() {
        otel.cancel_all();
    }
    if let Some(otel) = borrowed.try_borrow_mut::<OtelState>() {
        otel.tickets.clear();
    }
}

deno_core::extension!(
    vaeljs_otel,
    ops = [
        op_vael_otel_prepare,
        op_vael_otel_activate,
        op_vael_otel_enqueue,
        op_vael_otel_note_drop,
        op_vael_otel_begin,
        op_vael_otel_remaining,
        op_vael_otel_seal,
        op_vael_otel_release,
        op_vael_otel_poll,
        op_vael_otel_cancel,
        op_vael_otel_stats,
        op_vael_otel_is_proxy
    ],
    docs = "Private host ops for the opt-in vael:otel OTLP/HTTP exporter."
);
