//! A panic while the maintenance details lock is held must not take the gate down with it.

use super::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

#[test]
fn a_poisoned_details_lock_still_serves_and_updates() {
    let state = MaintenanceState::from_config(&MaintenanceConfig::default());
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _guard = state.details.write();
        panic!("simulated panic while the details lock is held");
    }));
    assert!(result.is_err());
    assert!(state.details.is_poisoned());

    let before = state.snapshot();
    assert!(!before.enabled);

    let after = state.apply_update(MaintenanceUpdate {
        enabled: Some(true),
        message: Some("back soon".to_string()),
        retry_after_seconds: None,
        severity: None,
        estimated_end_at: None,
    });
    assert!(after.enabled);
    assert_eq!(after.message, "back soon");
    assert!(after.started_at.is_some());
}
