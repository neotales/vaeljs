//! Execution stays disabled until signed positive and containment tests pass on
//! a provisioned Linux lane. There is deliberately no process-launch path.

use super::attestation::VerifiedPlan;
use super::{InstallFailure, failure};

pub(crate) fn execute(_plan: VerifiedPlan) -> Result<(), InstallFailure> {
    if cfg!(target_os = "linux") {
        Err(failure(
            "lifecycle sandbox unsupported in this build: a provisioned Linux lane with trusted bubblewrap, a read-only hook root, and delegated cgroup v2 must pass containment tests before execution is enabled; omit --allow-scripts to install without running hooks",
        ))
    } else {
        Err(failure(
            "lifecycle sandbox unsupported on this OS; omit --allow-scripts to install without running hooks",
        ))
    }
}
