//! ViceMP's secure channel, with no I/O and no clock of its own.
//!
//! Every datagram between a client and a server, except the frozen plaintext frames (Query, Info
//! and the cross-version Refuse), travels sealed: encrypted and authenticated with keys from a
//! `Noise_NX_25519_ChaChaPoly_BLAKE2s` handshake ([`NOISE_PARAMS`]). The server proves its
//! identity with a long-lived static key; the client has none (ViceMP has no accounts) and checks
//! the server's key against one it pinned or remembered. Byte layout:
//! `vicemp_protocol::secure`; specification: `docs/protocol/wire.md`, "Secure channel".
//!
//! The layer sits under the plaintext session logic and changes nothing in it:
//! [`ServerEndpoint`] wraps `vicemp_server::Server::handle`/`tick`, and [`ClientChannel`] wraps
//! the client's session (`vicemp_client_core::SecureSession`). Both work on datagrams in and
//! datagrams out, so the server binary, the client plugin, the bot and the simulated network of
//! the integration tests all run this same code.
//!
//! Why NX: the client knows nothing about the server before its first join (it may trust on
//! first use), so a pattern that needs the server's key in advance (NK, IK) cannot be used for
//! that join; NX sends the server's static key, encrypted, in the second of only two messages
//! (one round trip), and the client checks it before it sends anything else. Clients have no
//! long-term identity to prove, so XX's third message would add a round trip for nothing.

mod client;
mod keys;
mod replay;
mod server;

pub use client::{ClientChannel, ClientRx, INIT_RESEND_US};
pub use keys::{ServerKey, key_hex, parse_key_hex};
pub use replay::{REPLAY_WINDOW, ReplayWindow};
pub use server::{Limits, SecureMetrics, ServerEndpoint};

use std::net::SocketAddr;

/// The Noise protocol every ViceMP session uses.
pub const NOISE_PARAMS: &str = "Noise_NX_25519_ChaChaPoly_BLAKE2s";

/// Datagrams to send: destination and bytes.
pub type Out = Vec<(SocketAddr, Vec<u8>)>;

fn params() -> snow::params::NoiseParams {
    NOISE_PARAMS.parse().expect("a valid Noise protocol name")
}

/// The Noise prologue: both sides mix it into the handshake, so a handshake for another protocol
/// version or attempt (`token`) fails instead of producing keys.
fn prologue(token: u32) -> [u8; 12] {
    let mut p = [0u8; 12];
    p[..6].copy_from_slice(b"ViceMP");
    p[6..8].copy_from_slice(&vicemp_protocol::PROTOCOL_VERSION.to_le_bytes());
    p[8..].copy_from_slice(&token.to_le_bytes());
    p
}

/// A random non-zero `u32` from the operating system; `None` when it has no randomness to give
/// (then no handshake can be made safely either).
fn random_u32() -> Option<u32> {
    (0..8).find_map(|_| getrandom::u32().ok().filter(|v| *v != 0))
}

/// Seals `plain` as a Sealed datagram with `nonce`.
fn seal(transport: &snow::StatelessTransportState, index: u32, nonce: u64, plain: &[u8]) -> Option<Vec<u8>> {
    use vicemp_protocol::secure::{SEALED_HEADER_LEN, SealedHeader, TAG_LEN};
    if plain.len() > vicemp_protocol::MAX_PACKET || nonce == u64::MAX {
        return None;
    }
    let mut out = vec![0u8; SEALED_HEADER_LEN + plain.len() + TAG_LEN];
    out[..SEALED_HEADER_LEN].copy_from_slice(&SealedHeader { index, nonce }.encode());
    let n = transport.write_message(nonce, plain, &mut out[SEALED_HEADER_LEN..]).ok()?;
    out.truncate(SEALED_HEADER_LEN + n);
    Some(out)
}

/// Opens a Sealed datagram's ciphertext with `nonce`; `None` if it was not sealed with these keys
/// or was changed on the way.
fn open(transport: &snow::StatelessTransportState, nonce: u64, ct: &[u8]) -> Option<Vec<u8>> {
    let mut plain = vec![0u8; ct.len()];
    let n = transport.read_message(nonce, ct, &mut plain).ok()?;
    plain.truncate(n);
    Some(plain)
}

#[cfg(test)]
mod tests;
