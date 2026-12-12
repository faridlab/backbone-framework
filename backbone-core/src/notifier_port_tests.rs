//! The labels are stored in audit rows and read by officers; they must not drift.

use super::PortDelivery;

#[test]
fn the_state_labels_are_the_stored_words() {
    assert_eq!(PortDelivery::Sent.state_label(), "sent");
    assert_eq!(PortDelivery::Unwired.state_label(), "unwired");
}

#[test]
fn only_a_sent_message_counts_as_delivered() {
    assert!(PortDelivery::Sent.is_delivered());
    assert!(!PortDelivery::Unwired.is_delivered());
}

#[test]
fn a_notified_flag_round_trips_through_the_outcome() {
    assert_eq!(PortDelivery::from_notified(true), PortDelivery::Sent);
    assert_eq!(PortDelivery::from(false), PortDelivery::Unwired);
    assert!(bool::from(PortDelivery::Sent));
    assert!(!bool::from(PortDelivery::Unwired));
}
