use std::collections::BTreeMap;

use deno_core::{op2, v8};
use serde::Serialize;

type Counters = BTreeMap<&'static str, usize>;

macro_rules! counters {
    ($stats:ident, $($name:ident),+ $(,)?) => {
        [$( (stringify!($name), $stats.$name()), )+].into_iter().collect::<Counters>()
    };
}

#[op2]
#[serde]
pub(super) fn op_node_v8_heap(isolate: &mut v8::Isolate) -> Counters {
    let stats = isolate.get_heap_statistics();
    let mut result = counters!(
        stats,
        total_heap_size,
        total_heap_size_executable,
        total_physical_size,
        total_available_size,
        total_global_handles_size,
        used_global_handles_size,
        used_heap_size,
        heap_size_limit,
        malloced_memory,
        external_memory,
        peak_malloced_memory,
        number_of_native_contexts,
        number_of_detached_contexts,
    );
    result.insert("does_zap_garbage", usize::from(stats.does_zap_garbage()));
    result
}

#[derive(Serialize)]
pub(super) struct Space {
    space_name: &'static str,
    #[serde(flatten)]
    counters: Counters,
}

#[op2]
#[serde]
pub(super) fn op_node_v8_spaces(isolate: &mut v8::Isolate) -> Vec<Space> {
    (0..isolate.number_of_heap_spaces())
        .filter_map(|index| {
            let stats = isolate.get_heap_space_statistics(index)?;
            Some(Space {
                space_name: stats.space_name().to_str().ok()?,
                counters: counters!(
                    stats,
                    space_size,
                    space_used_size,
                    space_available_size,
                    physical_space_size,
                ),
            })
        })
        .collect()
}

#[op2]
#[serde]
pub(super) fn op_node_v8_code(isolate: &mut v8::Isolate) -> Counters {
    isolate
        .get_heap_code_and_metadata_statistics()
        .map(|stats| {
            counters!(
                stats,
                code_and_metadata_size,
                bytecode_and_metadata_size,
                external_script_source_size,
                cpu_profiler_metadata_size,
            )
        })
        .unwrap_or_default()
}
