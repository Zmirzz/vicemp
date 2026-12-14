//! The channel end to end in memory: a [`ServerEndpoint`] and [`ClientChannel`]s exchanging
//! datagrams directly, with an echoing stand-in for the server core.

use std::net::SocketAddr;

use vicemp_protocol::secure::{INIT_LEN, REPLY_LEN, SEAL_OVERHEAD, SEALED_HEADER_LEN};
use vicemp_protocol::{MAX_DATAGRAM, MAX_PACKET, Message, Packet, RefuseReason};

use super::*;

fn addr(i: u8) -> SocketAddr {
    format!("10.0.0.{i}:4000").parse().unwrap()
}

/// The stand-in core: echoes every packet back to its sender with a marker byte appended.
fn echo(from: SocketAddr) -> impl FnOnce(&[u8]) -> Out {
    move |p: &[u8]| {
        let mut b = p.to_vec();
        b.push(0xEE);
        vec![(from, b)]
    }
}

fn endpoint() -> ServerEndpoint {
    ServerEndpoint::new(ServerKey::generate().unwrap(), Limits::default())
}

/// Runs the handshake for a client at `from`; returns the confirmed channel.
fn connect(ep: &mut ServerEndpoint, from: SocketAddr, expected: Option<[u8; 32]>, now: u64) -> ClientChannel {
    let mut c = ClientChannel::new(expected);
    let init = c.poll(now).unwrap();
    assert_eq!(init.len(), INIT_LEN);
    let out = ep.receive(from, &init, now, |_| panic!("a handshake never reaches the core"));
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].1.len(), REPLY_LEN);
    assert_eq!(c.receive(&out[0].1), ClientRx::Established);
    // The first sealed datagram confirms the session.
    let d = c.seal(b"hello").unwrap();
    let back = ep.receive(from, &d, now, echo(from));
    assert_eq!(back.len(), 1);
    assert_eq!(c.receive(&back[0].1), ClientRx::Packet(b"hello\xEE".to_vec()));
    c
}

#[test]
fn handshake_seals_both_ways_and_reports_the_server_key() {
    let mut ep = endpoint();
    let key = ep.public_key();
    let mut c = connect(&mut ep, addr(1), None, 1);
    assert_eq!(c.server_key(), Some(key));
    assert_eq!(ep.session_counts(), (1, 0));
    assert_eq!(ep.metrics.confirmed, 1);
    for i in 0..100u32 {
        let msg = i.to_le_bytes();
        let d = c.seal(&msg).unwrap();
        assert_eq!(d.len(), SEAL_OVERHEAD + msg.len());
        assert!(!d.windows(4).any(|w| w == msg) || i == 0, "the payload is not in the clear");
        let back = ep.receive(addr(1), &d, 2, echo(addr(1)));
        let mut want = msg.to_vec();
        want.push(0xEE);
        assert_eq!(c.receive(&back[0].1), ClientRx::Packet(want));
    }
}

#[test]
fn the_largest_packet_fits_in_a_datagram_once_sealed() {
    let mut ep = endpoint();
    let mut c = connect(&mut ep, addr(1), None, 1);
    let d = c.seal(&vec![7u8; MAX_PACKET]).unwrap();
    assert_eq!(d.len(), MAX_DATAGRAM);
    assert!(c.seal(&vec![7u8; MAX_PACKET + 1]).is_none());
}

#[test]
fn a_pinned_key_must_match() {
    let mut ep = endpoint();
    let right = ep.public_key();
    connect(&mut ep, addr(1), Some(right), 1);

    let mut c = ClientChannel::new(Some([7; 32]));
    let init = c.poll(1).unwrap();
    let out = ep.receive(addr(2), &init, 1, |_| unreachable!());
    assert_eq!(c.receive(&out[0].1), ClientRx::Failed);
    assert!(c.failure().unwrap().contains(&key_hex(&right)), "{:?}", c.failure());
    assert!(c.seal(b"x").is_none(), "nothing is sent to an impostor");
    assert!(c.poll(10_000_000).is_none());
}

#[test]
fn a_flipped_bit_anywhere_is_dropped() {
    let mut ep = endpoint();
    let mut c = connect(&mut ep, addr(1), None, 1);
    let d = c.seal(b"a packet with some bytes").unwrap();
    let mut core_calls = 0;
    for i in 0..d.len() {
        for bit in 0..8 {
            let mut t = d.clone();
            t[i] ^= 1 << bit;
            let out = ep.receive(addr(1), &t, 2, |_| {
                core_calls += 1;
                Out::new()
            });
            assert!(out.is_empty());
        }
    }
    assert_eq!(core_calls, 0, "no tampered datagram reached the core");
    // The untouched one still opens: tampering did not move the replay window.
    assert_eq!(ep.receive(addr(1), &d, 2, echo(addr(1))).len(), 1);

    // And the client drops tampered datagrams from the server.
    let back = ep.seal(vec![(addr(1), b"from the server".to_vec())]);
    let mut t = back[0].1.clone();
    let last = t.len() - 1;
    t[last] ^= 1;
    assert_eq!(c.receive(&t), ClientRx::None);
    assert_eq!(c.receive(&back[0].1), ClientRx::Packet(b"from the server".to_vec()));
}

#[test]
fn replays_are_dropped_and_reordering_is_not() {
    let mut ep = endpoint();
    let mut c = connect(&mut ep, addr(1), None, 1);
    let ds: Vec<Vec<u8>> = (0..10u8).map(|i| c.seal(&[i]).unwrap()).collect();
    for i in [3usize, 1, 0, 9, 2, 8, 4, 7, 5, 6] {
        assert_eq!(ep.receive(addr(1), &ds[i], 2, echo(addr(1))).len(), 1, "datagram {i} out of order");
    }
    for d in &ds {
        assert!(ep.receive(addr(1), d, 2, echo(addr(1))).is_empty(), "a replay");
    }
    assert_eq!(ep.metrics.replayed, 10);

    // Far behind the newest: too old to tell from a replay, so dropped.
    let old = c.seal(b"old").unwrap();
    for _ in 0..REPLAY_WINDOW + 10 {
        c.seal(b"skip").unwrap();
    }
    let new = c.seal(b"new").unwrap();
    assert_eq!(ep.receive(addr(1), &new, 2, echo(addr(1))).len(), 1);
    assert!(ep.receive(addr(1), &old, 2, echo(addr(1))).is_empty());

    // The client side drops replays too.
    let back = ep.seal(vec![(addr(1), b"once".to_vec())]);
    assert_eq!(c.receive(&back[0].1), ClientRx::Packet(b"once".to_vec()));
    assert_eq!(c.receive(&back[0].1), ClientRx::None);
}

#[test]
fn a_datagram_from_another_address_is_refused() {
    let mut ep = endpoint();
    let mut c = connect(&mut ep, addr(1), None, 1);
    let d = c.seal(b"mine").unwrap();
    assert!(ep.receive(addr(66), &d, 2, |_| panic!("an attacker's copy reaches nothing")).is_empty());
    assert_eq!(ep.metrics.rejected, 1);
    assert_eq!(ep.receive(addr(1), &d, 2, echo(addr(1))).len(), 1, "and it did not burn the counter");
}

#[test]
fn plaintext_of_this_version_never_reaches_the_core() {
    let mut ep = endpoint();
    connect(&mut ep, addr(1), None, 1);
    let hello =
        Packet::new(Message::Hello { client_version: [0, 3, 0], name: "x".into(), game_build: [0; 8], password_proof: [0; 32] })
            .encode()
            .unwrap();
    for from in [addr(1), addr(2)] {
        assert!(ep.receive(from, &hello, 2, |_| panic!("plaintext reached the core")).is_empty());
    }
    let bye = Packet::new(Message::Bye { reason: 1 }).encode().unwrap();
    assert!(ep.receive(addr(1), &bye, 2, |_| panic!("plaintext reached the core")).is_empty());
}

#[test]
fn queries_and_other_versions_pass_in_the_clear() {
    let mut ep = endpoint();
    let q = Packet::new(Message::Query { token: 4 }).encode().unwrap();
    let mut seen = Vec::new();
    let info = Packet::new(Message::Info(vicemp_protocol::ServerInfo { token: 4, ..Default::default() })).encode().unwrap();
    let out = ep.receive(addr(9), &q, 1, |b| {
        seen.push(b.to_vec());
        vec![(addr(9), info.clone())]
    });
    assert_eq!(seen, std::slice::from_ref(&q));
    assert_eq!(out, vec![(addr(9), info)], "the Info goes unsealed");

    let mut old = Packet::new(Message::Events).encode().unwrap();
    old[4] = 2; // protocol 2
    let refuse = Packet::new(Message::Refuse { reason: RefuseReason::ProtocolMismatch, text: "v3".into() }).encode().unwrap();
    let out = ep.receive(addr(9), &old, 1, |_| vec![(addr(9), refuse.clone())]);
    assert_eq!(out, vec![(addr(9), refuse)], "the frozen Refuse goes unsealed");

    // Nothing else is ever sent in the clear.
    let welcome = Packet::new(Message::Events).encode().unwrap();
    assert!(ep.seal(vec![(addr(9), welcome)]).is_empty());
    assert_eq!(ep.metrics.unsealed_dropped, 1);
    let bad_pw = Packet::new(Message::Refuse { reason: RefuseReason::BadPassword, text: "no".into() }).encode().unwrap();
    assert!(ep.seal(vec![(addr(9), bad_pw)]).is_empty());
}

#[test]
fn a_client_reads_only_the_cross_version_refuse_in_the_clear() {
    let mut c = ClientChannel::new(None);
    let mut refuse =
        Packet::new(Message::Refuse { reason: RefuseReason::ProtocolMismatch, text: "upgrade".into() }).encode().unwrap();
    refuse[4] = 9;
    assert_eq!(c.receive(&refuse), ClientRx::Refuse(refuse.clone()));
    let same_version =
        Packet::new(Message::Refuse { reason: RefuseReason::ProtocolMismatch, text: "forged".into() }).encode().unwrap();
    assert_eq!(c.receive(&same_version), ClientRx::None);
    let mut other_reason = Packet::new(Message::Refuse { reason: RefuseReason::Banned, text: "forged".into() }).encode().unwrap();
    other_reason[4] = 9;
    assert_eq!(c.receive(&other_reason), ClientRx::None);
}

#[test]
fn a_lost_reply_is_resent_unchanged_and_the_keys_agree() {
    let mut ep = endpoint();
    let mut c = ClientChannel::new(None);
    let init = c.poll(0).unwrap();
    let first = ep.receive(addr(1), &init, 0, |_| unreachable!());
    // The reply is lost; the client resends the same init.
    assert!(c.poll(100_000).is_none(), "not before the resend time");
    let again = c.poll(INIT_RESEND_US).unwrap();
    assert_eq!(again, init);
    let second = ep.receive(addr(1), &again, INIT_RESEND_US, |_| unreachable!());
    assert_eq!(first, second);
    assert_eq!(ep.metrics.handshake_resends, 1);
    assert_eq!(ep.session_counts(), (0, 1));
    assert_eq!(c.receive(&second[0].1), ClientRx::Established);
    assert_eq!(c.receive(&first[0].1), ClientRx::None, "a late duplicate reply is ignored");
    let d = c.seal(b"ok").unwrap();
    assert_eq!(ep.receive(addr(1), &d, INIT_RESEND_US, echo(addr(1))).len(), 1);
}

#[test]
fn a_forged_reply_does_not_spoil_the_handshake() {
    let mut ep = endpoint();
    let mut c = ClientChannel::new(None);
    let init = c.poll(0).unwrap();
    let real = ep.receive(addr(1), &init, 0, |_| unreachable!());
    // Same token and index, other Noise bytes: an attacker who saw the init.
    let mut forged = real[0].1.clone();
    forged[40] ^= 0xFF;
    assert_eq!(c.receive(&forged), ClientRx::None);
    // Another token: not for this attempt.
    let mut stray = real[0].1.clone();
    stray[8] ^= 1;
    assert_eq!(c.receive(&stray), ClientRx::None);
    assert_eq!(c.receive(&real[0].1), ClientRx::Established);
}

#[test]
fn a_new_handshake_from_the_same_address_replaces_the_session_only_once_confirmed() {
    let limits = Limits { max_sessions: 1, ..Limits::default() };
    let mut ep = ServerEndpoint::new(ServerKey::generate().unwrap(), limits);
    let mut old = connect(&mut ep, addr(1), None, 1);
    // Someone sends a handshake with this address as its source (spoofed, or the client restarted).
    let mut new = ClientChannel::new(None);
    let reply = ep.receive(addr(1), &new.poll(2).unwrap(), 2, |_| unreachable!());
    assert_eq!(ep.session_counts(), (1, 1));
    // Until the new one is confirmed, the old session works.
    let d = old.seal(b"still here").unwrap();
    assert_eq!(ep.receive(addr(1), &d, 3, echo(addr(1))).len(), 1);
    // A spoofer never sees the reply and never confirms; the stale handshake expires.
    ep.expire(3 + Limits::default().unconfirmed_timeout_us + 1);
    assert_eq!(ep.session_counts(), (1, 0));

    // A real restart confirms, and the old session is gone.
    let mut new2 = ClientChannel::new(None);
    let now = 10_000_000;
    let r2 = ep.receive(addr(1), &new2.poll(now).unwrap(), now, |_| unreachable!());
    assert_eq!(new2.receive(&r2[0].1), ClientRx::Established);
    let d = new2.seal(b"restarted").unwrap();
    assert_eq!(ep.receive(addr(1), &d, now, echo(addr(1))).len(), 1);
    assert_eq!(ep.session_counts(), (1, 0));
    let d = old.seal(b"old").unwrap();
    assert!(ep.receive(addr(1), &d, now, echo(addr(1))).is_empty(), "the old session is closed");
    drop((new, reply));
}

#[test]
fn spoofed_handshakes_are_rate_limited_bounded_and_never_amplified() {
    let limits = Limits { handshakes_per_second: 100, max_unconfirmed: 64, ..Limits::default() };
    let mut ep = ServerEndpoint::new(ServerKey::generate().unwrap(), limits);
    let mut answered = 0;
    let mut sent_bytes = 0;
    let mut got_bytes = 0;
    for i in 0..5000u32 {
        let from: SocketAddr = format!("10.{}.{}.{}:{}", i % 7, (i / 7) % 250, i % 250, 1000 + i % 60000).parse().unwrap();
        let init = ClientChannel::new(None).poll(0).unwrap();
        let now = u64::from(i) * 1000; // 5000 handshakes over 5 s
        sent_bytes += init.len();
        let out = ep.receive(from, &init, now, |_| unreachable!());
        for (to, b) in &out {
            assert_eq!(*to, from);
            assert!(b.len() <= init.len(), "reply {} > request {}", b.len(), init.len());
            got_bytes += b.len();
        }
        answered += out.len();
        let (_, unconfirmed) = ep.session_counts();
        assert!(unconfirmed <= 64);
    }
    assert!((450..=650).contains(&answered), "about 100 a second over 5 s: {answered}");
    assert!(ep.metrics.handshakes_limited > 4000);
    assert!(got_bytes < sent_bytes);
    ep.expire(10_000_000 + limits.unconfirmed_timeout_us);
    assert_eq!(ep.session_counts(), (0, 0));
}

#[test]
fn the_session_table_is_bounded() {
    let limits = Limits { max_sessions: 3, ..Limits::default() };
    let mut ep = ServerEndpoint::new(ServerKey::generate().unwrap(), limits);
    for i in 1..=3 {
        connect(&mut ep, addr(i), None, 1);
    }
    let mut c = ClientChannel::new(None);
    assert!(ep.receive(addr(4), &c.poll(2).unwrap(), 2, |_| unreachable!()).is_empty(), "full");
    // Silent sessions expire, and then there is room.
    ep.expire(2 + limits.idle_timeout_us + 1);
    assert_eq!(ep.session_counts(), (0, 0));
    assert_eq!(ep.receive(addr(4), &c.poll(INIT_RESEND_US + 2).unwrap(), INIT_RESEND_US + 2, |_| unreachable!()).len(), 1);
}

#[test]
fn garbage_never_panics() {
    let mut ep = endpoint();
    let mut c = connect(&mut ep, addr(1), None, 1);
    let mut seed = 99u64;
    for i in 0..20_000u64 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let len = (seed >> 33) as usize % 1300;
        let mut b: Vec<u8> = (0..len).map(|j| (seed.rotate_left(j as u32 % 64) >> 5) as u8).collect();
        if i % 2 == 0 && b.len() >= SEALED_HEADER_LEN {
            b[..4].copy_from_slice(b"VMP1");
            b[4..6].copy_from_slice(&vicemp_protocol::PROTOCOL_VERSION.to_le_bytes());
            b[6] = 13 + (i % 3) as u8;
            b[7] = 0;
        }
        let _ = ep.receive(addr((i % 3) as u8 + 1), &b, 5, |_| Out::new());
        let _ = c.receive(&b);
    }
}
