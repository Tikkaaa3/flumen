//! A lock for tests that would skew each other if they ran beside each
//! other: the backup tests share one process-wide job slot and do heavy disk
//! work, and the keystroke commit timing test must measure without it.

use std::sync::{Mutex, MutexGuard};

static EXCLUSIVE: Mutex<()> = Mutex::new(());

pub(crate) fn exclusive() -> MutexGuard<'static, ()> {
    EXCLUSIVE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
