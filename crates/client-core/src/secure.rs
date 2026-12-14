//! [`SecureSession`]: a [`ClientSession`] over the secure channel (`vicemp-secure`). This is what
//! the client plugin, the bot and the simulated clients of the integration tests run: datagrams in
//! and out are sealed, while the session underneath still works on plaintext packets.

use std::ops::{Deref, DerefMut};

use vicemp_game_api::GameApi;
use vicemp_secure::{ClientChannel, ClientRx, key_hex};

use crate::{ClientConfig, ClientSession};

pub struct SecureSession {
    session: ClientSession,
    channel: ClientChannel,
    /// What the session wanted to send before the channel was up (its newest Hello), sent as soon
    /// as it is.
    held: Vec<Vec<u8>>,
}

impl SecureSession {
    /// `server_key`: the key the server must prove it holds (pinned by the player, or remembered
    /// from an earlier join); `None` takes whatever key the server has, and [`Self::server_key`]
    /// tells which, for the caller to remember.
    pub fn new(cfg: ClientConfig, server_key: Option<[u8; 32]>) -> Self {
        let mut s = Self { session: ClientSession::new(cfg), channel: ClientChannel::new(server_key), held: Vec::new() };
        s.check_channel();
        s
    }

    /// The key the server proved it holds, once the secure channel is up.
    pub fn server_key(&self) -> Option<[u8; 32]> {
        self.channel.server_key()
    }

    pub fn channel(&self) -> &ClientChannel {
        &self.channel
    }

    /// Takes one datagram from the server.
    pub fn handle(&mut self, bytes: &[u8], now_us: u64) {
        match self.channel.receive(bytes) {
            ClientRx::Packet(p) => self.session.handle(&p, now_us),
            // The frozen Refuse from a server on another protocol version: the session reads it.
            ClientRx::Refuse(p) => self.session.handle(&p, now_us),
            ClientRx::Established => {
                let key = self.channel.server_key().map(|k| key_hex(&k)).unwrap_or_default();
                let how = if self.channel.expected_key().is_some() { "the expected key" } else { "a key not checked" };
                self.session.log.push(format!("secure channel up; server key {key} ({how})"));
            }
            ClientRx::Failed => self.check_channel(),
            ClientRx::None => {}
        }
    }

    /// One step of the session (see [`ClientSession::poll`]); returns sealed datagrams. Until the
    /// channel is up it returns the handshake, and the session's own datagrams wait.
    pub fn poll<G: GameApi>(&mut self, now_us: u64, game: &mut G) -> Vec<Vec<u8>> {
        let mut plain = self.session.poll(now_us, game);
        if !self.channel.is_established() {
            if !plain.is_empty() {
                self.held = plain;
            }
            return self.channel.poll(now_us).into_iter().collect();
        }
        if plain.is_empty() {
            plain = std::mem::take(&mut self.held);
        } else {
            self.held.clear();
        }
        plain.iter().filter_map(|p| self.channel.seal(p)).collect()
    }

    /// A sealed parting Bye for when the client shuts down.
    pub fn bye(&mut self) -> Option<Vec<u8>> {
        let bye = self.session.bye()?;
        self.channel.seal(&bye)
    }

    fn check_channel(&mut self) {
        if let Some(why) = self.channel.failure() {
            self.session.abort(format!("secure channel: {why}"));
        }
    }
}

/// The session's own state (phase, players, entities, chat) reads through.
impl Deref for SecureSession {
    type Target = ClientSession;
    fn deref(&self) -> &ClientSession {
        &self.session
    }
}

impl DerefMut for SecureSession {
    fn deref_mut(&mut self) -> &mut ClientSession {
        &mut self.session
    }
}
