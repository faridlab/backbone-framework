//! The vocabulary of a host-installed notification port.
//!
//! A module that must tell someone something (an intake received, a cart abandoned, a session
//! closed) does not own a mail or push transport. It declares a port, a trait the host implements
//! over its own channel, and ships an *unwired* default for hosts that install nothing. The posture
//! every such port shares is that the port never decides the fate of the write: an unwired or
//! failing port degrades the notice, not the data. The unwired default logs a warning and reports
//! that nothing was delivered, and the caller records that fact (`notified = false`, or a visible
//! `unwired` state) instead of dropping the notice silently or refusing the write.
//!
//! [`PortDelivery`] is the outcome a port reports to its caller under that posture. Each module
//! keeps its own trait and message types, which carry domain meaning; only the outcome is shared.

/// What a notification port did with one message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PortDelivery {
    /// A wired adapter accepted the message for delivery.
    Sent,
    /// No adapter is installed. The attempt is recorded and the state stays visibly `unwired`.
    Unwired,
}

impl PortDelivery {
    /// The label a delivery-state column or audit row carries: `"sent"` or `"unwired"`.
    #[must_use]
    pub const fn state_label(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Unwired => "unwired",
        }
    }

    /// Whether a wired adapter accepted the message.
    #[must_use]
    pub const fn is_delivered(self) -> bool {
        matches!(self, Self::Sent)
    }

    /// The outcome for a port that answers with a plain `notified` flag.
    #[must_use]
    pub const fn from_notified(notified: bool) -> Self {
        if notified {
            Self::Sent
        } else {
            Self::Unwired
        }
    }
}

impl From<bool> for PortDelivery {
    fn from(notified: bool) -> Self {
        Self::from_notified(notified)
    }
}

impl From<PortDelivery> for bool {
    /// The `notified` flag a row records: true only for [`PortDelivery::Sent`].
    fn from(delivery: PortDelivery) -> Self {
        delivery.is_delivered()
    }
}

#[cfg(test)]
#[path = "notifier_port_tests.rs"]
mod tests;
