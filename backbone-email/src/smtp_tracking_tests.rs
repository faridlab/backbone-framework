use super::{SmtpEmailTracking, SmtpTrackingLog};
use crate::EmailStatus;

fn outcome(status: EmailStatus) -> SmtpEmailTracking {
    SmtpEmailTracking {
        status,
        delivered_at: None,
        error: None,
        opened_at: None,
        clicked_at: Vec::new(),
    }
}

#[test]
fn only_the_last_mails_are_remembered() {
    let mut log = SmtpTrackingLog::new(3);
    for n in 0..100 {
        log.insert(format!("mail-{n}"), outcome(EmailStatus::Sent));
    }
    assert_eq!((log.entries.len(), log.order.len()), (3, 3));
    assert!(log.get("mail-96").is_none());
    assert!(log.get("mail-97").is_some() && log.get("mail-99").is_some());
}

#[test]
fn a_mail_sent_again_takes_one_place_and_keeps_its_last_outcome() {
    let mut log = SmtpTrackingLog::new(2);
    log.insert("other".into(), outcome(EmailStatus::Sent));
    for _ in 0..5 {
        log.insert("again".into(), outcome(EmailStatus::Failed));
    }
    log.insert("again".into(), outcome(EmailStatus::Sent));
    assert_eq!(log.order.len(), 2);
    assert!(log.get("other").is_some());
    assert_eq!(log.get("again").map(|o| o.status), Some(EmailStatus::Sent));
}
