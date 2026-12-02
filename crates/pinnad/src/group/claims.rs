//! The wake word claims on the wire (ADR 0026, "One answer to the wake
//! word"): a UDP socket on port 6054 that runs while the satellite is in a
//! group with *Satellite group* on. A claim is sent twice to every member
//! that can claim, at the addresses the search heard; a claim that opens and
//! isn't a copy or a replay goes to the voice state machine. The pure parts
//! are in `claim` (sealing, the order of claims) and `arbiter` (the decision).
//!
//! The socket is one dual-stack IPv6 socket. A second socket on the same
//! port could not take IPv4 next to IPv6 without `IPV6_V6ONLY`, which the
//! standard library doesn't set; IPv4 targets are sent to their v4-mapped
//! address instead.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use pinna_hal::board::Model;
use ring::rand::{SecureRandom, SystemRandom};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

use super::claim::{self, Claim, Replays, START_LEN};
use super::runtime::Group;
use crate::metrics::Counters;
use crate::voice::Input;

/// The gap between the two copies of a claim (ADR 0026).
const SEND_GAP: Duration = Duration::from_millis(20);
/// How often the socket checks whether the satellite is still in a group.
const POLL: Duration = Duration::from_secs(1);
/// The largest claim packet read: a claim is about 100 bytes.
const PACKET_MAX: usize = 512;

/// What the voice state machine needs of the claims (ADR 0026). A trait, so
/// the voice flow's tests can stand in for the socket.
pub trait Sink: Send + Sync {
    /// The window the detection waits for the others, from the arbiter's
    /// configuration.
    fn window(&self) -> Duration;
    /// Whether this satellite arbitrates: in a group, with *Answer once in
    /// the group* on.
    fn on(&self) -> bool;
    /// Whether another member could send a claim now.
    fn claimers(&self) -> bool;
    /// This satellite's claim for a detection, numbered; `None` when it is in
    /// no group.
    fn claim(&self, word: &str, level: f32, score: f32, busy: bool) -> Option<Claim>;
    /// Send the claim to the members that can claim.
    fn send(&self, claim: Claim);
    /// The name a member answers to, for a log line.
    fn name(&self, mac: &str) -> String;
}

/// This satellite's end of the claims: the claims it makes, and the socket
/// that sends them and takes the others'.
pub struct Claims {
    group: Arc<Group>,
    model: Option<Model>,
    window: Duration,
    start: [u8; START_LEN],
    counter: AtomicU64,
    outgoing: mpsc::UnboundedSender<Claim>,
}

/// Starts the claims for `group` on `port`, and their socket. Claims that
/// open go to `inputs` as [`Input::Claim`]. Fails only when the system
/// can't draw the random start bytes.
pub fn start(
    group: Arc<Group>,
    port: u16,
    model: Option<Model>,
    window: Duration,
    inputs: mpsc::Sender<Input>,
    counters: Counters,
) -> anyhow::Result<Arc<Claims>> {
    use anyhow::Context as _;
    let mut start = [0u8; START_LEN];
    SystemRandom::new()
        .fill(&mut start)
        .ok()
        .context("drawing the random start bytes of the wake word claims")?;
    let (outgoing, sends) = mpsc::unbounded_channel();
    tokio::spawn(run(group.clone(), port, sends, inputs, counters));
    Ok(Arc::new(Claims {
        group,
        model,
        window,
        start,
        counter: AtomicU64::new(0),
        outgoing,
    }))
}

impl Sink for Claims {
    fn window(&self) -> Duration {
        self.window
    }

    fn on(&self) -> bool {
        self.group.arbitrating()
    }

    fn claimers(&self) -> bool {
        self.group.claimers()
    }

    fn claim(&self, word: &str, level: f32, score: f32, busy: bool) -> Option<Claim> {
        let joined = self.group.service().group().joined?;
        Some(Claim {
            group_id: joined.id,
            mac: self.group.own_mac().to_owned(),
            word: word.to_owned(),
            level: level + claim::model_offset(self.model),
            score,
            busy,
            start: self.start,
            counter: self.counter.fetch_add(1, Ordering::Relaxed),
        })
    }

    fn send(&self, claim: Claim) {
        let _ = self.outgoing.send(claim);
    }

    fn name(&self, mac: &str) -> String {
        self.group.member_name(mac)
    }
}

/// The socket's loop: bound while the satellite arbitrates, sending what
/// [`Sink::send`] queued and taking what the others send.
async fn run(
    group: Arc<Group>,
    port: u16,
    mut sends: mpsc::UnboundedReceiver<Claim>,
    inputs: mpsc::Sender<Input>,
    counters: Counters,
) {
    let mut replays = Replays::default();
    loop {
        if !group.arbitrating() {
            // Claims queued while the group is off are stale: drop them.
            while sends.try_recv().is_ok() {}
            tokio::time::sleep(POLL).await;
            continue;
        }
        let socket = match UdpSocket::bind((Ipv6Addr::UNSPECIFIED, port)).await {
            Ok(socket) => socket,
            Err(e) => {
                tracing::warn!("satellite group: the wake word claims can't use port {port}: {e}");
                tokio::time::sleep(POLL).await;
                continue;
            }
        };
        tracing::info!("satellite group: taking the wake word claims on port {port}");
        let mut buf = [0u8; PACKET_MAX];
        let mut tick = tokio::time::interval(POLL);
        loop {
            tokio::select! {
                received = socket.recv_from(&mut buf) => match received {
                    Ok((n, _)) => {
                        received_claim(&group, &buf[..n], &mut replays, &inputs, &counters).await;
                    }
                    Err(e) => tracing::debug!("satellite group: claim received: {e}"),
                },
                Some(claim) = sends.recv() => {
                    send_claim(&group, port, &socket, &claim, &counters).await;
                }
                _ = tick.tick() => {
                    if !group.arbitrating() {
                        break;
                    }
                }
            }
        }
        tracing::info!("satellite group: the wake word claims stopped");
    }
}

/// A packet from the socket: opened under the group's key, and passed on
/// unless it is a copy or a replay.
async fn received_claim(
    group: &Group,
    packet: &[u8],
    replays: &mut Replays,
    inputs: &mpsc::Sender<Input>,
    counters: &Counters,
) {
    let Some(joined) = group.service().group().joined else {
        return;
    };
    let claim = match claim::open(joined.key.bytes(), packet) {
        Ok(claim) if claim.group_id == joined.id => claim,
        Ok(_) => return,
        Err(e) => {
            tracing::debug!("satellite group: a wake word claim was dropped: {e}");
            return;
        }
    };
    if !replays.accept(&claim) {
        return;
    }
    counters.claims_received.inc();
    let _ = inputs.send(Input::Claim(claim)).await;
}

/// Send `claim` to every member that can claim: twice, with a gap, so one
/// lost packet doesn't cost the arbitration.
async fn send_claim(
    group: &Group,
    port: u16,
    socket: &UdpSocket,
    claim: &Claim,
    counters: &Counters,
) {
    let Some(joined) = group.service().group().joined else {
        return;
    };
    if claim.group_id != joined.id {
        return;
    }
    let packet = match claim::seal(joined.key.bytes(), claim) {
        Ok(packet) => packet,
        Err(e) => {
            tracing::warn!("satellite group: a wake word claim wasn't sealed: {e}");
            return;
        }
    };
    let targets: Vec<SocketAddr> = group.claim_targets(port).into_iter().map(mapped).collect();
    counters.claims_sent.inc();
    for copy in 0..2 {
        if copy == 1 {
            tokio::time::sleep(SEND_GAP).await;
        }
        for target in &targets {
            if let Err(e) = socket.send_to(&packet, target).await {
                tracing::debug!("satellite group: a claim to {target} wasn't sent: {e}");
            }
        }
    }
}

/// An IPv4 address as the dual-stack socket names it.
fn mapped(addr: SocketAddr) -> SocketAddr {
    match addr.ip() {
        IpAddr::V4(v4) => SocketAddr::new(IpAddr::V6(v4.to_ipv6_mapped()), addr.port()),
        IpAddr::V6(_) => addr,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::group::arbiter::{Arbiter, Step};
    use std::time::Instant;

    const KEY: [u8; 32] = [3; 32];
    const ID: &str = "00112233445566778899aabbccddeeff";
    const WORD: &str = "alexa_v0.1";

    fn claim(mac: &str, level: f32, start: u8) -> Claim {
        Claim {
            group_id: ID.into(),
            mac: mac.into(),
            word: WORD.into(),
            level,
            score: 0.9,
            busy: false,
            start: [start; START_LEN],
            counter: 0,
        }
    }

    /// Two satellites over real loopback UDP: each seals its claim, sends it
    /// to the other, and the other opens it, drops copies, and decides with
    /// its arbiter. The louder one answers, the other stands down.
    #[tokio::test]
    async fn two_arbiters_exchange_sealed_claims_over_loopback() {
        let a_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let b_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let a_addr = a_sock.local_addr().unwrap();
        let b_addr = b_sock.local_addr().unwrap();

        let a_claim = claim("aa:bb:cc:dd:ee:01", -30.0, 1);
        let b_claim = claim("aa:bb:cc:dd:ee:02", -20.0, 2);
        let now = Instant::now();

        let mut a = Arbiter::new(claim::WINDOW);
        let mut b = Arbiter::new(claim::WINDOW);
        assert_eq!(a.detect(now, a_claim.clone(), true), Step::Wait);
        assert_eq!(b.detect(now, b_claim.clone(), true), Step::Wait);

        // Each sends its copy twice, as `send_claim` does.
        let a_packet = claim::seal(&KEY, &a_claim).unwrap();
        let b_packet = claim::seal(&KEY, &b_claim).unwrap();
        for _ in 0..2 {
            a_sock.send_to(&a_packet, b_addr).await.unwrap();
            b_sock.send_to(&b_packet, a_addr).await.unwrap();
        }

        let mut replays_a = Replays::default();
        let mut replays_b = Replays::default();
        let mut buf = [0u8; PACKET_MAX];
        let mut got_at_a = Vec::new();
        let mut got_at_b = Vec::new();
        for _ in 0..2 {
            let (n, _) = a_sock.recv_from(&mut buf).await.unwrap();
            let claim = claim::open(&KEY, &buf[..n]).unwrap();
            if replays_a.accept(&claim) {
                got_at_a.push(claim);
            }
            let (n, _) = b_sock.recv_from(&mut buf).await.unwrap();
            let claim = claim::open(&KEY, &buf[..n]).unwrap();
            if replays_b.accept(&claim) {
                got_at_b.push(claim);
            }
        }
        // Each copy pair left one claim accepted.
        assert_eq!(got_at_a, vec![b_claim.clone()]);
        assert_eq!(got_at_b, vec![a_claim.clone()]);

        let later = now + Duration::from_millis(30);
        assert_eq!(
            a.claim(later, got_at_a.remove(0)),
            Some(Step::StandDown {
                by: "aa:bb:cc:dd:ee:02".into()
            })
        );
        assert_eq!(b.claim(later, got_at_b.remove(0)), None);
        assert_eq!(b.expire(), Some(Step::Answer));
    }

    #[test]
    fn an_ipv4_target_is_sent_to_its_mapped_address() {
        let v4: SocketAddr = "192.0.2.7:6054".parse().unwrap();
        assert_eq!(mapped(v4).to_string(), "[::ffff:192.0.2.7]:6054");
        let v6: SocketAddr = "[2001:db8::7]:6054".parse().unwrap();
        assert_eq!(mapped(v6), v6);
    }
}
