//! Invite handshake tests — localhost only, no traffic leaves the machine.

use std::time::Duration;

use rdaw_net::{connect, Host, HostOptions, Ticket, ALPN};

const TIMEOUT: Duration = Duration::from_secs(20);

fn local() -> HostOptions {
    HostOptions { local_only: true }
}

/// Polls `f` until true or ~5 s pass — peer registration is asynchronous.
async fn until(f: impl Fn() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("condition not met within 5s");
}

#[tokio::test]
async fn join_by_ticket_connects() {
    tokio::time::timeout(TIMEOUT, async {
        let host = Host::bind(local()).await.unwrap();
        let ticket = host.create_invite("proj-a");

        // Ticket round-trips through its paste text unchanged.
        let text = ticket.to_string();
        assert!(text.starts_with("rdaw1"));
        let parsed = Ticket::parse(&text).unwrap();
        assert_eq!(parsed, ticket);

        let guest = Host::bind(local()).await.unwrap();
        let conn = guest.connect(&parsed).await.unwrap();
        assert_eq!(conn.peer().node_id, host.endpoint_id());

        let host_ref = &host;
        let guest_id = guest.endpoint_id();
        until(|| host_ref.peers().iter().any(|p| p.node_id == guest_id)).await;
    })
    .await
    .expect("test timed out");
}

#[tokio::test]
async fn revoked_ticket_is_rejected() {
    tokio::time::timeout(TIMEOUT, async {
        let host = Host::bind(local()).await.unwrap();
        let ticket = host.create_invite("proj-a");
        let guest = Host::bind(local()).await.unwrap();

        let conn = guest.connect(&ticket).await.unwrap();
        until(|| !host.peers().is_empty()).await;

        host.revoke_invites().expect("revoke");

        // The already-joined peer is dropped.
        tokio::time::timeout(Duration::from_secs(5), conn.closed())
            .await
            .expect("revoked peer was not dropped");
        until(|| host.peers().is_empty()).await;

        // The old ticket is dead.
        let err = guest.connect(&ticket).await.unwrap_err();
        assert_eq!(err.code, "invite_revoked");
        assert!(err.message.contains("fresh invite"), "{}", err.message);

        // A new ticket works.
        let new_ticket = host.create_invite("proj-a");
        let conn2 = guest.connect(&new_ticket).await.unwrap();
        let host_ref = &host;
        let guest_id = guest.endpoint_id();
        until(|| host_ref.peers().iter().any(|p| p.node_id == guest_id)).await;
        conn2.close();
    })
    .await
    .expect("test timed out");
}

#[tokio::test]
async fn garbage_ticket_is_actionable() {
    // Random text: names the expected shape.
    let err = Ticket::parse("hello world").unwrap_err();
    assert_eq!(err.code, "invalid_ticket");
    assert!(err.message.contains("rdaw1"), "{}", err.message);
    assert!(err.message.contains("create_invite"), "{}", err.message);

    // Right prefix, truncated body.
    let err = Ticket::parse("rdaw1AAA").unwrap_err();
    assert_eq!(err.code, "invalid_ticket");
    assert!(err.message.contains("create_invite"), "{}", err.message);

    // A real ticket, truncated, does not parse.
    let host = Host::bind(local()).await.unwrap();
    let ticket = host.create_invite("proj-a");
    let text = ticket.to_string();
    let truncated = &text[..text.len() / 2];
    let err = Ticket::parse(truncated).unwrap_err();
    assert_eq!(err.code, "invalid_ticket");
    assert!(err.message.contains("create_invite"), "{}", err.message);
}

#[tokio::test]
async fn wrong_alpn_or_garbage_hello_is_dropped_without_crash() {
    tokio::time::timeout(TIMEOUT, async {
        let host = Host::bind(local()).await.unwrap();
        let ticket = host.create_invite("proj-a");

        // A raw endpoint that only speaks a different ALPN.
        let wrong = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .unwrap()
            .alpns(vec![b"rdaw/other/1".to_vec()])
            .bind()
            .await
            .unwrap();
        let rejected = tokio::time::timeout(
            Duration::from_secs(5),
            wrong.connect(host.addr(), b"rdaw/other/1"),
        )
        .await;
        assert!(
            matches!(rejected, Ok(Err(_)) | Err(_)),
            "wrong ALPN should not connect"
        );

        // A raw endpoint with the right ALPN that sends a garbage hello.
        let raw = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .unwrap()
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let conn = raw.connect(host.addr(), ALPN).await.unwrap();
        let (mut send, _recv) = conn.open_bi().await.unwrap();
        // Valid frame envelope, garbage payload.
        send.write_all(&3u32.to_le_bytes()).await.unwrap();
        send.write_all(&[0xde, 0xad, 0xbe]).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), conn.closed())
            .await
            .expect("garbage-hello connection was not dropped");

        // An oversized frame header is dropped too.
        let conn = raw.connect(host.addr(), ALPN).await.unwrap();
        let (mut send, _recv) = conn.open_bi().await.unwrap();
        send.write_all(&u32::MAX.to_le_bytes()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), conn.closed())
            .await
            .expect("oversized-frame connection was not dropped");

        // The host is healthy and still admits a good ticket.
        assert!(host.peers().is_empty());
        let guest = Host::bind(local()).await.unwrap();
        let conn = guest.connect(&ticket).await.unwrap();
        assert_eq!(conn.peer().node_id, host.endpoint_id());

        // The free connect() path also works for a locally-reachable addr.
        let conn2 = connect(&ticket).await.unwrap();
        assert_eq!(conn2.peer().node_id, host.endpoint_id());
    })
    .await
    .expect("test timed out");
}
