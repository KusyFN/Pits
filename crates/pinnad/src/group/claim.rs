//! The wake word claim (ADR 0026, "One answer to the wake word"): what a
//! satellite sends the other members when it hears the wake word, how the
//! claim is sealed, which copies and replays a receiver drops, and which
//! claim beats which. Pure: no socket and no clock.
//!
//! A claim is sealed with ChaCha20-Poly1305 under a key derived from the
//! group's key by HKDF-SHA256, so a claim from another group doesn't open and
//! a changed byte doesn't verify. Each claim carries the sender's start bytes
//! (drawn once when pinnad starts) and a counter, so a receiver drops the
//! second copy of a claim and a replay under the same start bytes. Nothing in
//! a claim is a time: clocks may not be synced, and a claim only counts inside
//! the window.

use std::collections::HashMap;
use std::time::Duration;

use pinna_hal::board::Model;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hkdf;
use ring::rand::{SecureRandom, SystemRandom};

use super::seal::{ID_LEN, KEY_LEN, is_id};

// The values below are placeholders. ADR 0026 measures them (the level's
// offset between the models, the busy bonus, and the window: how far apart
// two satellites detect the same word, and how long a claim takes over
// Wi-Fi) before the arbitration ships. They are set here, in one place,
// until that measurement does.

/// How long a member holds the wake sound and its request for the others'
/// claims. Placeholder: 200 ms until the measurement sets it.
pub const WINDOW: Duration = Duration::from_millis(200);
/// The level bonus a busy member gets: Thinking, Speaking or a message
/// playing. Placeholder: 6 dB until the measurement sets it.
pub const BUSY_BONUS_DB: f32 = 6.0;
/// The level offset of the Echo Dot (2nd gen)'s microphones, added to the
/// level it sends. Placeholder: 0 dB until the measurement sets it.
pub const ECHO_DOT_2_OFFSET_DB: f32 = 0.0;
/// The level offset of the Echo (2nd gen)'s microphones. Placeholder: 0 dB.
pub const ECHO_2_OFFSET_DB: f32 = 0.0;
/// The level offset of the Echo Dot (5th gen)'s microphones. Placeholder: 0 dB.
pub const ECHO_DOT_5_OFFSET_DB: f32 = 0.0;
/// The UDP port of the claims, on every member. A developer can move it in
/// `pinnad.toml` so two pinnads run on one host.
pub const PORT: u16 = 6054;

/// Starts the HKDF input of the claims' key, so a key derived for another
/// purpose never seals a claim.
const INFO: &[u8] = b"pinna-claim-v1";
/// Bytes of the sender's start bytes, drawn once when pinnad starts.
pub const START_LEN: usize = 8;
/// Bytes of a claim's MAC in lowercase colon form.
const MAC_LEN: usize = 17;
/// The longest wake word id a claim carries.
const WORD_MAX: usize = u8::MAX as usize;
/// Plaintext: group id, MAC, the word's length byte and the word, level,
/// score, busy, start bytes and counter.
const FIXED_LEN: usize = ID_LEN * 2 + MAC_LEN + 1 + 4 + 4 + 1 + START_LEN + 8;

/// Why a claim wasn't sealed or opened.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("the wake word's id is longer than 255 bytes")]
    WordTooLong,
    #[error("the group's id or the sender's MAC isn't in the form a claim carries")]
    NotAClaim,
    #[error("the random bytes for a claim's nonce couldn't be drawn")]
    Random,
    #[error("the claim's tag doesn't verify under this group's key")]
    Unauthenticated,
    #[error("the claim doesn't have the layout this version reads")]
    Malformed,
}

/// One satellite's claim to answer a wake word.
#[derive(Clone, Debug, PartialEq)]
pub struct Claim {
    /// 32 lowercase hex digits.
    pub group_id: String,
    /// The sender's MAC in lowercase colon form.
    pub mac: String,
    /// The wake word's id, such as `alexa_v0.1`. Claims compete only for the
    /// same word.
    pub word: String,
    /// The speech level of the word before the gain, in dBFS, plus the
    /// sender's model offset.
    pub level: f32,
    pub score: f32,
    /// The sender is busy: Thinking, Speaking, playing a message, or being
    /// calibrated.
    pub busy: bool,
    /// The sender's start bytes: random, drawn when pinnad starts.
    pub start: [u8; START_LEN],
    /// Counts the sender's claims since it started.
    pub counter: u64,
}

/// The level offset a model's microphones add to the level it sends. A
/// satellite without a known model adds nothing.
pub fn model_offset(model: Option<Model>) -> f32 {
    match model {
        Some(Model::EchoDot2) => ECHO_DOT_2_OFFSET_DB,
        Some(Model::Echo2) => ECHO_2_OFFSET_DB,
        Some(Model::EchoDot5) => ECHO_DOT_5_OFFSET_DB,
        None => 0.0,
    }
}

/// The claims' key: HKDF-SHA256 over the group's key, with no salt and the
/// info `pinna-claim-v1`.
pub fn claim_key(group_key: &[u8; KEY_LEN]) -> [u8; KEY_LEN] {
    struct Len;
    impl hkdf::KeyType for Len {
        fn len(&self) -> usize {
            KEY_LEN
        }
    }
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &[]).extract(group_key);
    let mut key = [0u8; KEY_LEN];
    // Sized to the output length the HKDF allows: this cannot fail.
    prk.expand(&[INFO], Len)
        .expect("HKDF-SHA256 expands to 32 bytes")
        .fill(&mut key)
        .expect("HKDF-SHA256 fills 32 bytes");
    key
}

/// A claim as one packet: a random nonce, then the ciphertext and its tag.
pub fn seal(group_key: &[u8; KEY_LEN], claim: &Claim) -> Result<Vec<u8>, Error> {
    let mut data = encode(claim)?;
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| Error::Random)?;
    let key = less_safe_key(group_key)?;
    key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut data)
        .map_err(|_| Error::Malformed)?;
    let mut packet = Vec::with_capacity(NONCE_LEN + data.len());
    packet.extend_from_slice(&nonce);
    packet.extend_from_slice(&data);
    Ok(packet)
}

/// The claim in a packet from [`seal`], if it opens under `group_key`.
pub fn open(group_key: &[u8; KEY_LEN], packet: &[u8]) -> Result<Claim, Error> {
    if packet.len() < NONCE_LEN + CHACHA20_POLY1305.tag_len() + FIXED_LEN {
        return Err(Error::Malformed);
    }
    let (nonce, sealed) = packet.split_at(NONCE_LEN);
    let nonce: [u8; NONCE_LEN] = nonce.try_into().map_err(|_| Error::Malformed)?;
    let key = less_safe_key(group_key)?;
    let mut data = sealed.to_vec();
    let plain = key
        .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut data)
        .map_err(|_| Error::Unauthenticated)?;
    decode(plain)
}

fn less_safe_key(group_key: &[u8; KEY_LEN]) -> Result<LessSafeKey, Error> {
    let unbound =
        UnboundKey::new(&CHACHA20_POLY1305, &claim_key(group_key)).map_err(|_| Error::Malformed)?;
    Ok(LessSafeKey::new(unbound))
}

fn encode(claim: &Claim) -> Result<Vec<u8>, Error> {
    if !is_id(&claim.group_id) || !is_mac(&claim.mac) {
        return Err(Error::NotAClaim);
    }
    if claim.word.len() > WORD_MAX {
        return Err(Error::WordTooLong);
    }
    let mut out = Vec::with_capacity(FIXED_LEN + claim.word.len());
    out.extend_from_slice(claim.group_id.as_bytes());
    out.extend_from_slice(claim.mac.as_bytes());
    out.push(claim.word.len() as u8);
    out.extend_from_slice(claim.word.as_bytes());
    out.extend_from_slice(&claim.level.to_le_bytes());
    out.extend_from_slice(&claim.score.to_le_bytes());
    out.push(u8::from(claim.busy));
    out.extend_from_slice(&claim.start);
    out.extend_from_slice(&claim.counter.to_le_bytes());
    Ok(out)
}

fn decode(plain: &[u8]) -> Result<Claim, Error> {
    let mut at = 0;
    let mut take = |n: usize| -> Result<&[u8], Error> {
        let bytes = plain.get(at..at + n).ok_or(Error::Malformed)?;
        at += n;
        Ok(bytes)
    };
    let group_id = std::str::from_utf8(take(ID_LEN * 2)?)
        .map_err(|_| Error::Malformed)?
        .to_owned();
    let mac = std::str::from_utf8(take(MAC_LEN)?)
        .map_err(|_| Error::Malformed)?
        .to_owned();
    let word_len = usize::from(take(1)?[0]);
    let word = std::str::from_utf8(take(word_len)?)
        .map_err(|_| Error::Malformed)?
        .to_owned();
    let level = f32::from_le_bytes(take(4)?.try_into().map_err(|_| Error::Malformed)?);
    let score = f32::from_le_bytes(take(4)?.try_into().map_err(|_| Error::Malformed)?);
    let busy = match take(1)?[0] {
        0 => false,
        1 => true,
        _ => return Err(Error::Malformed),
    };
    let start: [u8; START_LEN] = take(START_LEN)?.try_into().map_err(|_| Error::Malformed)?;
    let counter = u64::from_le_bytes(take(8)?.try_into().map_err(|_| Error::Malformed)?);
    if at != plain.len() || !is_id(&group_id) || !is_mac(&mac) {
        return Err(Error::Malformed);
    }
    Ok(Claim {
        group_id,
        mac,
        word,
        level,
        score,
        busy,
        start,
        counter,
    })
}

/// Whether `mac` is in lowercase colon form, 17 bytes.
fn is_mac(mac: &str) -> bool {
    mac.len() == MAC_LEN
        && mac.bytes().enumerate().all(|(i, b)| {
            if i % 3 == 2 {
                b == b':'
            } else {
                matches!(b, b'0'..=b'9' | b'a'..=b'f')
            }
        })
}

/// The claims one satellite accepted from each MAC: the last start bytes it
/// saw and the highest counter under them. A copy of an accepted claim, and a
/// claim replayed under the same start bytes, are dropped; new start bytes
/// are taken as a sender that restarted.
#[derive(Debug, Default)]
pub struct Replays {
    seen: HashMap<String, ([u8; START_LEN], u64)>,
}

impl Replays {
    /// Whether `claim` is new, and takes it as seen if so.
    pub fn accept(&mut self, claim: &Claim) -> bool {
        if let Some((start, counter)) = self.seen.get(&claim.mac)
            && *start == claim.start
            && claim.counter <= *counter
        {
            return false;
        }
        self.seen
            .insert(claim.mac.clone(), (claim.start, claim.counter));
        true
    }
}

/// The claim's strength for comparing: its level, with the busy bonus.
fn strength(claim: &Claim) -> f32 {
    claim.level + if claim.busy { BUSY_BONUS_DB } else { 0.0 }
}

/// Whether `a` beats `b` for the same wake word: louder (busy members get
/// the bonus), then the higher score, then the higher MAC. The MACs are in
/// lowercase colon form, so comparing them as text compares their bytes.
pub fn beats(a: &Claim, b: &Claim) -> bool {
    match strength(a).total_cmp(&strength(b)) {
        std::cmp::Ordering::Equal => {}
        order => return order.is_gt(),
    }
    match a.score.total_cmp(&b.score) {
        std::cmp::Ordering::Equal => a.mac > b.mac,
        order => order.is_gt(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; KEY_LEN] = [7; KEY_LEN];
    const ID: &str = "00112233445566778899aabbccddeeff";

    fn claim(mac: &str, level: f32) -> Claim {
        Claim {
            group_id: ID.into(),
            mac: mac.into(),
            word: "alexa_v0.1".into(),
            level,
            score: 0.8,
            busy: false,
            start: [1, 2, 3, 4, 5, 6, 7, 8],
            counter: 1,
        }
    }

    #[test]
    fn a_claim_opens_under_its_group_key() {
        let c = claim("aa:bb:cc:dd:ee:01", -30.5);
        let packet = seal(&KEY, &c).unwrap();
        assert_eq!(open(&KEY, &packet).unwrap(), c);
    }

    #[test]
    fn a_claim_from_another_group_does_not_open() {
        let packet = seal(&KEY, &claim("aa:bb:cc:dd:ee:01", -30.0)).unwrap();
        let other = [8; KEY_LEN];
        assert_eq!(open(&other, &packet), Err(Error::Unauthenticated));
    }

    #[test]
    fn a_tampered_byte_does_not_open() {
        let packet = seal(&KEY, &claim("aa:bb:cc:dd:ee:01", -30.0)).unwrap();
        for i in 0..packet.len() {
            let mut bad = packet.clone();
            bad[i] ^= 0x01;
            assert!(open(&KEY, &bad).is_err(), "byte {i}");
        }
        assert!(open(&KEY, &packet[..packet.len() - 1]).is_err());
    }

    #[test]
    fn each_packet_has_its_own_nonce() {
        let c = claim("aa:bb:cc:dd:ee:01", -30.0);
        assert_ne!(seal(&KEY, &c).unwrap(), seal(&KEY, &c).unwrap());
    }

    #[test]
    fn the_key_is_derived_for_claims_only() {
        // Not the group key itself, and not a key for another info string.
        assert_ne!(claim_key(&KEY), KEY);
        assert_ne!(claim_key(&KEY), claim_key(&[8; KEY_LEN]));
    }

    #[test]
    fn a_word_longer_than_a_byte_length_is_refused() {
        let mut c = claim("aa:bb:cc:dd:ee:01", -30.0);
        c.word = "w".repeat(WORD_MAX + 1);
        assert_eq!(seal(&KEY, &c), Err(Error::WordTooLong));
    }

    #[test]
    fn a_second_copy_is_dropped() {
        let mut replays = Replays::default();
        let c = claim("aa:bb:cc:dd:ee:01", -30.0);
        assert!(replays.accept(&c));
        assert!(!replays.accept(&c));
    }

    #[test]
    fn a_replay_under_the_same_start_bytes_is_dropped() {
        let mut replays = Replays::default();
        let mut newer = claim("aa:bb:cc:dd:ee:01", -30.0);
        newer.counter = 5;
        assert!(replays.accept(&newer));
        let mut older = newer.clone();
        older.counter = 4;
        assert!(!replays.accept(&older));
    }

    #[test]
    fn new_start_bytes_are_accepted_from_the_start() {
        let mut replays = Replays::default();
        let mut first = claim("aa:bb:cc:dd:ee:01", -30.0);
        first.counter = 9;
        assert!(replays.accept(&first));
        let mut restarted = first.clone();
        restarted.start = [9; START_LEN];
        restarted.counter = 0;
        assert!(replays.accept(&restarted));
    }

    #[test]
    fn a_louder_claim_beats_a_quieter_one() {
        let loud = claim("aa:bb:cc:dd:ee:01", -20.0);
        let quiet = claim("aa:bb:cc:dd:ee:09", -30.0);
        assert!(beats(&loud, &quiet));
        assert!(!beats(&quiet, &loud));
    }

    #[test]
    fn the_busy_bonus_counts_towards_the_level() {
        let far_busy = Claim {
            busy: true,
            ..claim("aa:bb:cc:dd:ee:01", -30.0)
        };
        let near_idle = claim("aa:bb:cc:dd:ee:09", -25.0);
        // 6 dB of bonus lifts -30 to -24, above -25.
        assert!(beats(&far_busy, &near_idle));
        let nearer_busy = Claim {
            busy: true,
            ..claim("aa:bb:cc:dd:ee:01", -20.0)
        };
        assert!(!beats(&near_idle, &nearer_busy));
    }

    #[test]
    fn a_tie_goes_to_the_higher_score_then_the_higher_mac() {
        let a = claim("aa:bb:cc:dd:ee:01", -30.0);
        let higher_score = Claim {
            score: 0.9,
            ..claim("aa:bb:cc:dd:ee:01", -30.0)
        };
        assert!(beats(&higher_score, &a));
        let higher_mac = claim("aa:bb:cc:dd:ee:02", -30.0);
        assert!(beats(&higher_mac, &a));
        assert!(!beats(&a, &higher_mac));
    }

    #[test]
    fn the_model_offset_is_added_by_the_sender() {
        assert_eq!(model_offset(None), 0.0);
        assert_eq!(model_offset(Some(Model::EchoDot2)), ECHO_DOT_2_OFFSET_DB);
    }
}
