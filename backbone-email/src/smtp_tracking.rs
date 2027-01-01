//! The outcome of the last mails of one SMTP service, kept in memory.

use crate::EmailStatus;
use chrono::{DateTime, Utc};
use std::collections::{HashMap, VecDeque};

/// How many mails a service remembers. Older ones are forgotten, so a service that runs for months
/// does not grow.
pub(crate) const TRACKED_MAILS: usize = 10_000;

#[derive(Debug, Clone)]
pub(crate) struct SmtpEmailTracking {
    pub(crate) status: EmailStatus,
    pub(crate) delivered_at: Option<DateTime<Utc>>,
    pub(crate) error: Option<String>,
    pub(crate) opened_at: Option<DateTime<Utc>>,
    pub(crate) clicked_at: Vec<DateTime<Utc>>,
}

/// At most `capacity` outcomes by message id; a new one pushes out the one first sent longest ago.
#[derive(Debug)]
pub(crate) struct SmtpTrackingLog {
    capacity: usize,
    entries: HashMap<String, SmtpEmailTracking>,
    order: VecDeque<String>,
}

impl SmtpTrackingLog {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Keep an outcome. A message sent again replaces its earlier outcome.
    pub(crate) fn insert(&mut self, message_id: String, outcome: SmtpEmailTracking) {
        if self.entries.insert(message_id.clone(), outcome).is_some() {
            return;
        }
        self.order.push_back(message_id);
        if self.order.len() > self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
    }

    pub(crate) fn get(&self, message_id: &str) -> Option<&SmtpEmailTracking> {
        self.entries.get(message_id)
    }

    pub(crate) fn get_mut(&mut self, message_id: &str) -> Option<&mut SmtpEmailTracking> {
        self.entries.get_mut(message_id)
    }
}

#[cfg(test)]
#[path = "smtp_tracking_tests.rs"]
mod tests;
