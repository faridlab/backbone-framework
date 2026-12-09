//! A panic while the log buffer lock is held must not make every later log call panic.

use super::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

#[test]
fn a_poisoned_log_buffer_keeps_buffering() {
    let buffer = LogBuffer::new(LoggingConfig::default());
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _guard = buffer.buffer.lock();
        panic!("simulated panic while the log buffer lock is held");
    }));
    assert!(result.is_err());
    assert!(buffer.buffer.is_poisoned());

    buffer.push(create_log_entry(
        "INFO",
        "test",
        "after the panic",
        "svc",
        "test",
    ));
    assert_eq!(buffer.len(), 1);
    assert_eq!(buffer.drain().len(), 1);
}
