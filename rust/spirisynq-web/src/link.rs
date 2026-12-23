//! A zenoh link, as a client, sans I/O: the handshake, frames and fragments, keep-alives and the
//! lease, over batches the caller carries. On a WebSocket each batch is one binary message; on a
//! stream such as TCP each batch is prefixed with its length (two bytes, little-endian).
//!
//! Built on `zenoh-proto`'s message codec. zenoh-nostd's own transport (`zenoh-sansio`) isn't
//! used: it drops any message larger than a batch and skips fragments, and SpiriSynq sends
//! large messages (a schema with its WASM code, an image).

use std::collections::VecDeque;
use std::time::Duration;

use zenoh_proto::fields::{Reliability, WhatAmI, ZenohIdProto};
use zenoh_proto::msgs::{
    Close, Declare, FrameHeader, InitAck, InitIdentifier, InitResolution, InitSyn, Interest,
    InterestFinal, KeepAlive, NetworkBody, NetworkBodyRef, NetworkMessage, OpenAck, OpenSyn, Push,
    Request, Response, ResponseFinal, TransportMessageRef,
};
use zenoh_proto::{ZBodyDecode, ZDecode, ZEncode, ZLen, ZReadable};

const INIT: u8 = 0x01;
const OPEN: u8 = 0x02;
const CLOSE: u8 = 0x03;
const KEEPALIVE: u8 = 0x04;
const FRAME: u8 = 0x05;
const FRAGMENT: u8 = 0x06;

/// A message header's flags: `A` (an ack) and `R` (reliable) share a bit, as do `M` (more
/// fragments) and the interest mode's high bit.
const FLAG_A: u8 = 0x20;
const FLAG_R: u8 = 0x20;
const FLAG_M: u8 = 0x40;
const FLAG_Z: u8 = 0x80;

/// The largest batch zenoh allows, which a WebSocket carries whole.
pub const MAX_BATCH: usize = u16::MAX as usize;

/// How long the other side waits for a sign of life before it closes the link.
pub const LEASE: Duration = Duration::from_secs(10);

/// Why a link closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closed {
    /// This side closed it.
    Locally,
    /// The other side closed it.
    ByPeer,
    /// Nothing arrived within the other side's lease.
    LeaseExpired,
    /// The other side sent something that isn't zenoh, or not as a client expects it.
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    /// Sent `InitSyn`, waiting for `InitAck`.
    Init,
    /// Sent `OpenSyn`, waiting for `OpenAck`.
    Open,
    Established,
    Closed(Closed),
}

/// The two channels' sequence numbers: reliable and best effort.
fn channel(reliability: Reliability) -> usize {
    match reliability {
        Reliability::Reliable => 0,
        Reliability::BestEffort => 1,
    }
}

/// A zenoh link to a router or peer, as a client.
pub struct Link {
    state: State,
    peer: Option<ZenohIdProto>,
    batch_size: usize,
    /// The other side's lease.
    lease: Duration,
    /// The next sequence number to send, per channel.
    sn: [u32; 2],
    /// The batch being filled, and the channel of the frame it ends with, if any.
    batch: Vec<u8>,
    frame: Option<Reliability>,
    out: VecDeque<Vec<u8>>,
    /// Fragments of a message being reassembled, per channel, with the next sequence number
    /// expected.
    fragments: [Option<(u32, Vec<u8>)>; 2],
    last_sent: Duration,
    last_received: Duration,
}

impl Link {
    /// A link that starts its handshake: its first batch, `InitSyn`, is ready to send. `sn` is
    /// the first sequence number it sends, which zenoh wants random.
    pub fn new(zid: ZenohIdProto, sn: u32, now: Duration) -> Link {
        let mut link = Link {
            state: State::Init,
            peer: None,
            batch_size: MAX_BATCH,
            lease: LEASE,
            sn: [sn, sn],
            batch: Vec::new(),
            frame: None,
            out: VecDeque::new(),
            fragments: [None, None],
            last_sent: now,
            last_received: now,
        };
        let init = InitSyn {
            identifier: InitIdentifier {
                whatami: WhatAmI::Client,
                zid,
            },
            resolution: InitResolution {
                batch_size: zenoh_proto::fields::BatchSize(MAX_BATCH as u16),
                ..Default::default()
            },
            ..Default::default()
        };
        link.transport(TransportMessageRef::InitSyn(&init));
        link
    }

    /// The other side's session id, once the handshake has got that far.
    pub fn peer(&self) -> Option<ZenohIdProto> {
        self.peer
    }

    pub fn is_established(&self) -> bool {
        self.state == State::Established
    }

    /// Why it closed, if it has.
    pub fn closed(&self) -> Option<&Closed> {
        match &self.state {
            State::Closed(why) => Some(why),
            _ => None,
        }
    }

    /// The next batch to send.
    pub fn poll_output(&mut self) -> Option<Vec<u8>> {
        self.out.pop_front()
    }

    /// When [`Link::tick`] next has something to do.
    pub fn next_deadline(&self) -> Duration {
        (self.last_sent + self.lease / 4).min(self.last_received + self.lease)
    }

    /// Send a keep-alive if nothing has gone out for a while, and close the link if nothing has
    /// come in within the other side's lease.
    pub fn tick(&mut self, now: Duration) {
        if self.closed().is_some() {
            return;
        }
        if now > self.last_received + self.lease {
            self.state = State::Closed(Closed::LeaseExpired);
            self.batch.clear();
            return;
        }
        if self.is_established() && now >= self.last_sent + self.lease / 4 {
            self.transport(TransportMessageRef::KeepAlive(&KeepAlive));
            self.flush(now);
        }
    }

    /// Close the link, telling the other side.
    pub fn close(&mut self, now: Duration) {
        if self.closed().is_some() {
            return;
        }
        self.transport(TransportMessageRef::Close(&Close::default()));
        self.flush(now);
        self.state = State::Closed(Closed::Locally);
    }

    /// Queue the batch being filled to be sent.
    pub fn flush(&mut self, now: Duration) {
        if !self.batch.is_empty() {
            self.out.push_back(std::mem::take(&mut self.batch));
            self.frame = None;
            self.last_sent = now;
        }
    }

    /// Append a transport message to the batch, which it ends any frame in.
    fn transport(&mut self, message: TransportMessageRef<'_>) {
        let bytes = encode(message.z_len(), |w| message.z_encode(w));
        // A transport message goes in a batch after what's waiting: messages are tiny, and
        // the batch was flushed after each send, so it's empty unless a close comes before the
        // flush.
        if !self.batch.is_empty() {
            self.out.push_back(std::mem::take(&mut self.batch));
        }
        self.batch.extend_from_slice(&bytes);
        self.frame = None;
        if matches!(
            message,
            TransportMessageRef::InitSyn(_) | TransportMessageRef::OpenSyn(_)
        ) {
            self.out.push_back(std::mem::take(&mut self.batch));
        }
    }

    /// Append a network message to the batch, in a frame of its channel, or as fragments if it
    /// is larger than a batch. Call [`Link::flush`] once there's nothing more to send for now.
    pub fn send(&mut self, reliability: Reliability, body: NetworkBodyRef<'_>) {
        debug_assert!(self.is_established(), "send only on an established link");
        let bytes = encode(body.z_len(), |w| body.z_encode(w));
        let channel = channel(reliability);
        let header = frame_header(reliability, self.sn[channel]);
        if self.frame == Some(reliability) && self.batch.len() + bytes.len() <= self.batch_size {
            self.batch.extend_from_slice(&bytes);
            return;
        }
        if header.len() + bytes.len() <= self.batch_size {
            if self.batch.len() + header.len() + bytes.len() > self.batch_size {
                self.out.push_back(std::mem::take(&mut self.batch));
            }
            self.batch.extend_from_slice(&header);
            self.batch.extend_from_slice(&bytes);
            self.sn[channel] = self.sn[channel].wrapping_add(1);
            self.frame = Some(reliability);
            return;
        }
        // Too large for a batch: each fragment fills one of its own.
        if !self.batch.is_empty() {
            self.out.push_back(std::mem::take(&mut self.batch));
        }
        self.frame = None;
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            let mut fragment = vec![
                FRAGMENT
                    | if reliability == Reliability::Reliable {
                        FLAG_R
                    } else {
                        0
                    },
            ];
            write_zint(&mut fragment, self.sn[channel]);
            self.sn[channel] = self.sn[channel].wrapping_add(1);
            let take = rest.len().min(self.batch_size - fragment.len());
            if take < rest.len() {
                fragment[0] |= FLAG_M;
            }
            fragment.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            self.out.push_back(fragment);
        }
    }

    /// Read a batch that arrived, handing each network message in it to `deliver`.
    pub fn receive(
        &mut self,
        batch: &[u8],
        now: Duration,
        mut deliver: impl FnMut(NetworkMessage<'_>),
    ) {
        if self.closed().is_some() {
            return;
        }
        self.last_received = now;
        if let Err(why) = self.read(batch, now, &mut deliver) {
            self.state = State::Closed(Closed::Invalid(why));
        }
    }

    fn read(
        &mut self,
        batch: &[u8],
        now: Duration,
        deliver: &mut impl FnMut(NetworkMessage<'_>),
    ) -> Result<(), String> {
        let mut reader = batch;
        let mut frame: Option<Reliability> = None;
        while reader.can_read() {
            let header = reader.read_u8().map_err(fail)?;
            let id = header & 0x1f;
            match id {
                FRAME => {
                    let h = FrameHeader::z_body_decode(&mut reader, header).map_err(fail)?;
                    frame = Some(h.reliability);
                }
                FRAGMENT => {
                    let reliability = match header & FLAG_R {
                        0 => Reliability::BestEffort,
                        _ => Reliability::Reliable,
                    };
                    let sn = u32::z_decode(&mut reader).map_err(fail)?;
                    if header & FLAG_Z != 0 {
                        skip_extensions(&mut reader)?;
                    }
                    let chunk = reader.read_slice(reader.remaining()).map_err(fail)?;
                    let more = header & FLAG_M != 0;
                    self.fragment(reliability, sn, chunk, more, deliver)?;
                    frame = None;
                }
                INIT if header & FLAG_A != 0 => {
                    let ack = InitAck::z_body_decode(&mut reader, header).map_err(fail)?;
                    self.init_ack(&ack, now)?;
                    frame = None;
                }
                OPEN if header & FLAG_A != 0 => {
                    let ack = OpenAck::z_body_decode(&mut reader, header).map_err(fail)?;
                    if self.state != State::Open {
                        return Err("an OpenAck out of turn".into());
                    }
                    self.lease = ack.lease;
                    self.state = State::Established;
                    frame = None;
                }
                CLOSE => {
                    self.state = State::Closed(Closed::ByPeer);
                    return Ok(());
                }
                KEEPALIVE => {
                    KeepAlive::z_body_decode(&mut reader, header).map_err(fail)?;
                    frame = None;
                }
                _ => {
                    let Some(reliability) = frame else {
                        return Err(format!(
                            "a message with header {header:#04x} outside a frame"
                        ));
                    };
                    let body = network_body(&mut reader, header)?;
                    deliver(NetworkMessage {
                        reliability,
                        qos: Default::default(),
                        body,
                    });
                }
            }
        }
        Ok(())
    }

    fn init_ack(&mut self, ack: &InitAck<'_>, now: Duration) -> Result<(), String> {
        if self.state != State::Init {
            return Err("an InitAck out of turn".into());
        }
        self.peer = Some(ack.identifier.zid);
        // On a stream, zenoh counts a batch's two-byte length within the batch size.
        self.batch_size = (ack.resolution.batch_size.0 as usize).min(MAX_BATCH) - 2;
        let open = OpenSyn {
            lease: LEASE,
            sn: self.sn[0],
            cookie: ack.cookie,
            ..Default::default()
        };
        self.state = State::Open;
        self.transport(TransportMessageRef::OpenSyn(&open));
        self.last_sent = now;
        Ok(())
    }

    fn fragment(
        &mut self,
        reliability: Reliability,
        sn: u32,
        chunk: &[u8],
        more: bool,
        deliver: &mut impl FnMut(NetworkMessage<'_>),
    ) -> Result<(), String> {
        let slot = &mut self.fragments[channel(reliability)];
        match slot {
            Some((expected, bytes)) if *expected == sn => {
                bytes.extend_from_slice(chunk);
                *expected = sn.wrapping_add(1);
            }
            // A first fragment, or one after a gap: what came before it is lost.
            _ => *slot = Some((sn.wrapping_add(1), chunk.to_vec())),
        }
        if more {
            return Ok(());
        }
        let (_, bytes) = slot.take().expect("just filled");
        let mut reader = bytes.as_slice();
        let header = reader.read_u8().map_err(fail)?;
        let body = network_body(&mut reader, header)?;
        deliver(NetworkMessage {
            reliability,
            qos: Default::default(),
            body,
        });
        Ok(())
    }
}

fn fail(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn frame_header(reliability: Reliability, sn: u32) -> Vec<u8> {
    let header = FrameHeader {
        reliability,
        sn,
        qos: Default::default(),
    };
    encode(header.z_len(), |w| header.z_encode(w))
}

/// What `write` encodes. zenoh-proto's lengths aren't always exact, so the buffer starts a
/// little larger than `hint` and grows until it fits.
fn encode<E>(hint: usize, write: impl Fn(&mut &mut [u8]) -> Result<(), E>) -> Vec<u8> {
    let mut buffer = vec![0; hint + 16];
    loop {
        let len = buffer.len();
        let mut rest = buffer.as_mut_slice();
        if write(&mut rest).is_ok() {
            let written = len - rest.len();
            buffer.truncate(written);
            return buffer;
        }
        buffer = vec![0; buffer.len() * 2];
    }
}

/// A network message's body, after its header.
fn network_body<'a>(reader: &mut &'a [u8], header: u8) -> Result<NetworkBody<'a>, String> {
    let id = header & 0x1f;
    Ok(match id {
        x if x == Push::ID => NetworkBody::Push(Push::z_body_decode(reader, header).map_err(fail)?),
        x if x == Request::ID => {
            NetworkBody::Request(Request::z_body_decode(reader, header).map_err(fail)?)
        }
        x if x == Response::ID => {
            NetworkBody::Response(Response::z_body_decode(reader, header).map_err(fail)?)
        }
        x if x == ResponseFinal::ID => {
            NetworkBody::ResponseFinal(ResponseFinal::z_body_decode(reader, header).map_err(fail)?)
        }
        x if x == Interest::ID && header & 0x60 == 0 => {
            NetworkBody::InterestFinal(InterestFinal::z_body_decode(reader, header).map_err(fail)?)
        }
        x if x == Interest::ID => {
            NetworkBody::Interest(Interest::z_body_decode(reader, header).map_err(fail)?)
        }
        x if x == Declare::ID => {
            NetworkBody::Declare(Declare::z_body_decode(reader, header).map_err(fail)?)
        }
        _ => return Err(format!("an unknown network message, header {header:#04x}")),
    })
}

/// Skip a message's extensions: each is a header byte (`Z|ENC:2|M|ID:4`), then nothing, a
/// zint, or a length-prefixed buffer.
fn skip_extensions(reader: &mut &[u8]) -> Result<(), String> {
    loop {
        let header = reader.read_u8().map_err(fail)?;
        match header & 0x60 {
            0x00 => {}
            0x20 => {
                u64::z_decode(reader).map_err(fail)?;
            }
            0x40 => {
                let len = usize::z_decode(reader).map_err(fail)?;
                reader.read_slice(len).map_err(fail)?;
            }
            _ => {
                return Err(format!(
                    "an extension of unknown encoding, header {header:#04x}"
                ));
            }
        }
        if header & FLAG_Z == 0 {
            return Ok(());
        }
    }
}

/// A zint: LEB128, as zenoh writes integers.
fn write_zint(out: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

#[cfg(test)]
mod tests {
    #[test]
    fn encode_grows_its_buffer_until_the_message_fits() {
        let bytes = super::encode(
            0,
            |w: &mut &mut [u8]| {
                if w.len() < 100 { Err(()) } else { Ok(()) }
            },
        );
        assert!(bytes.is_empty());
    }
}
