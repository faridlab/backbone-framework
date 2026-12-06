//! A send to an SMTP server that has stopped must report failure, never success.
//!
//! The server here is a small in-process fake that speaks just enough SMTP for one message. The
//! service pools connections, so the first send leaves a live connection parked; the fake then
//! stops (listener closed, open connections cut) and the next send must be an error.

use backbone_email::{
    EmailAddress, EmailError, EmailMessage, EmailService, EmailStatus, SmtpConfig, SmtpEmailService,
};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// A fake SMTP server that accepts every message and can be stopped.
struct FakeSmtp {
    port: u16,
    stop: Arc<AtomicBool>,
    open: Arc<Mutex<Vec<TcpStream>>>,
    accept_loop: Option<JoinHandle<()>>,
}

impl FakeSmtp {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the fake server");
        listener.set_nonblocking(true).expect("non-blocking accept");
        let port = listener.local_addr().expect("local address").port();
        let stop = Arc::new(AtomicBool::new(false));
        let open: Arc<Mutex<Vec<TcpStream>>> = Arc::new(Mutex::new(Vec::new()));

        let accept_loop = {
            let (stop, open) = (Arc::clone(&stop), Arc::clone(&open));
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            stream.set_nonblocking(false).expect("blocking connection");
                            if let Ok(keep) = stream.try_clone() {
                                open.lock().expect("open list").push(keep);
                            }
                            thread::spawn(move || serve(stream));
                        }
                        Err(_) => thread::sleep(Duration::from_millis(10)),
                    }
                }
                // The listener is dropped here: new connections are refused.
            })
        };
        Self {
            port,
            stop,
            open,
            accept_loop: Some(accept_loop),
        }
    }

    /// Stop the server: refuse new connections and cut the open ones.
    fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.accept_loop.take() {
            handle.join().expect("accept loop ends");
        }
        for stream in self.open.lock().expect("open list").drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

/// Answer one SMTP conversation with 250/354/221 replies.
fn serve(stream: TcpStream) {
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    let mut input = BufReader::new(stream);
    if out.write_all(b"220 fake ESMTP\r\n").is_err() {
        return;
    }
    let mut in_data = false;
    let mut line = String::new();
    loop {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let reply: &[u8] = if in_data {
            if line == ".\r\n" {
                in_data = false;
                b"250 queued\r\n"
            } else {
                continue;
            }
        } else {
            let verb = line
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_uppercase();
            match verb.as_str() {
                "EHLO" => b"250-fake\r\n250 8BITMIME\r\n",
                "DATA" => {
                    in_data = true;
                    b"354 go ahead\r\n"
                }
                "QUIT" => {
                    let _ = out.write_all(b"221 bye\r\n");
                    return;
                }
                _ => b"250 ok\r\n",
            }
        };
        if out.write_all(reply).is_err() {
            return;
        }
    }
}

fn service_for(port: u16) -> SmtpEmailService {
    SmtpEmailService::new(SmtpConfig {
        host: "127.0.0.1".to_string(),
        port,
        username: None,
        password: None,
        use_tls: false,
        use_ssl: false,
        timeout: 5,
        hello_name: None,
    })
    .expect("build the SMTP service")
}

fn message() -> EmailMessage {
    EmailMessage::builder()
        .from(EmailAddress::new("noreply@example.test"))
        .to("someone@example.test")
        .subject("probe")
        .text("probe body")
        .build()
}

/// True when the outcome of a send says the mail was delivered.
fn reported_sent(
    outcome: &backbone_email::EmailResult<backbone_email::EmailDeliveryReport>,
) -> bool {
    matches!(outcome, Ok(report) if report.status == EmailStatus::Sent)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_to_a_live_server_is_reported_sent() {
    let mut server = FakeSmtp::start();
    let service = service_for(server.port);
    let outcome = service.send(message()).await;
    server.stop();
    assert!(
        reported_sent(&outcome),
        "a live server accepts the mail: {outcome:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_after_the_server_stopped_is_an_error() {
    let mut server = FakeSmtp::start();
    let service = service_for(server.port);

    // The first send succeeds and leaves a live connection parked in the pool.
    let first = service.send(message()).await;
    assert!(
        reported_sent(&first),
        "the first send reaches the live server: {first:?}"
    );

    server.stop();

    // A caller that only checks `Ok` versus `Err` (and ignores the report's status) must see the
    // failure.
    let second = service.send(message()).await;
    assert!(
        matches!(second, Err(EmailError::SmtpSend(_))),
        "a stopped server cannot have accepted the mail, yet the send returned: {second:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_failed_send_is_still_tracked_as_failed() {
    let mut server = FakeSmtp::start();
    let service = service_for(server.port);
    server.stop();

    let message = message();
    let id = message.id.clone();
    assert!(service.send(message).await.is_err());

    let tracked = service
        .get_delivery_status(&id)
        .await
        .expect("status lookup")
        .expect("the failed message is tracked");
    assert_eq!(tracked.status, EmailStatus::Failed);
    assert!(tracked.error.is_some(), "the failure names its cause");
    assert_eq!(service.get_stats().await.expect("stats").total_failed, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_batch_keeps_one_failed_report_per_recipient() {
    let mut server = FakeSmtp::start();
    let service = service_for(server.port);
    server.stop();

    let reports = service
        .send_template(
            "welcome",
            vec!["a@example.test".to_string(), "b@example.test".to_string()],
            HashMap::new(),
        )
        .await
        .expect("a batch reports per recipient instead of stopping at the first failure");
    assert_eq!(reports.len(), 2);
    assert!(reports.iter().all(|r| r.status == EmailStatus::Failed));
}
