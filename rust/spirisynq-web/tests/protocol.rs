//! The link and the client session against a fake zenoh peer, in process, which writes exact
//! protocol messages: what a real router seldom does, or does wrong.

use std::time::Duration;

use spirisynq_core::{
    CallOptions, Command, Data, Event, Notice, ObjectOptions, Origin, QueryId, RequestEnd, Sample,
};
use spirisynq_web::client::Client;
use spirisynq_web::encoding;
use spirisynq_web::link::{Closed, LEASE, Link};
use spirisynq_web::runtime::Runtime;
use zenoh_proto::exts::{Attachment, EntityGlobalId, SourceInfo};
use zenoh_proto::fields::{BatchSize, Encoding, Reliability, WhatAmI, WireExpr, ZenohIdProto};
use zenoh_proto::msgs::{
    Declare, DeclareBody, DeclareFinal, DeclareKeyExpr, DeclareSubscriber, DeclareToken, Err,
    FrameHeader, InitAck, InitIdentifier, InitResolution, Interest, InterestFinal, InterestInner,
    InterestMode, KeepAlive, NetworkBody, NetworkBodyRef, OpenAck, Push, PushBody, Put, Query,
    Request, RequestBody, Response, ResponseBody, ResponseFinal, TransportMessageRef,
    UndeclareKeyExpr, UndeclareSubscriber, UndeclareToken,
};
use zenoh_proto::{ZBodyDecode, ZEncode, ZReadable};

mod common;
use common::{battery, v};

const S: Duration = Duration::from_secs(1);

fn peer_zid() -> ZenohIdProto {
    ZenohIdProto::try_from(&[9u8; 16][..]).unwrap()
}

fn zid() -> ZenohIdProto {
    ZenohIdProto::try_from(&[3u8; 16][..]).unwrap()
}

fn encode<E>(write: impl Fn(&mut &mut [u8]) -> Result<(), E>) -> Vec<u8> {
    let mut buffer = vec![0u8; 1 << 20];
    let len = buffer.len();
    let mut rest = buffer.as_mut_slice();
    write(&mut rest).ok().expect("fits");
    let written = len - rest.len();
    buffer.truncate(written);
    buffer
}

fn transport(message: TransportMessageRef<'_>) -> Vec<u8> {
    encode(|w| message.z_encode(w))
}

fn network(body: NetworkBodyRef<'_>) -> Vec<u8> {
    encode(|w| body.z_encode(w))
}

/// A frame of `bodies`, reliable.
fn frame(bodies: &[Vec<u8>]) -> Vec<u8> {
    let header = FrameHeader {
        reliability: Reliability::Reliable,
        sn: 0,
        qos: Default::default(),
    };
    let mut batch = encode(|w| header.z_encode(w));
    for body in bodies {
        batch.extend_from_slice(body);
    }
    batch
}

fn init_ack(batch_size: u16) -> Vec<u8> {
    transport(TransportMessageRef::InitAck(&InitAck {
        version: zenoh_proto::VERSION,
        identifier: InitIdentifier {
            whatami: WhatAmI::Peer,
            zid: peer_zid(),
        },
        resolution: InitResolution {
            batch_size: BatchSize(batch_size),
            ..Default::default()
        },
        cookie: b"cookie",
        ..Default::default()
    }))
}

fn open_ack() -> Vec<u8> {
    transport(TransportMessageRef::OpenAck(&OpenAck {
        lease: LEASE,
        sn: 0,
        ..Default::default()
    }))
}

/// What the client sent, each network message as its `Debug` text, transport messages by name.
fn sent(batches: &[Vec<u8>]) -> Vec<String> {
    let mut out = Vec::new();
    for batch in batches {
        let mut reader = batch.as_slice();
        while reader.can_read() {
            let header = reader.read_u8().unwrap();
            match header & 0x1f {
                0x05 => {
                    FrameHeader::z_body_decode(&mut reader, header).unwrap();
                }
                0x06 => {
                    out.push(format!("Fragment {header:#04x}"));
                    break;
                }
                0x01 => {
                    out.push("Init".into());
                    break;
                }
                0x02 => {
                    out.push("Open".into());
                    break;
                }
                0x03 => {
                    out.push("Close".into());
                    break;
                }
                0x04 => out.push("KeepAlive".into()),
                0x1d => out.push(format!(
                    "{:?}",
                    Push::z_body_decode(&mut reader, header).unwrap()
                )),
                0x1c => out.push(format!(
                    "{:?}",
                    Request::z_body_decode(&mut reader, header).unwrap()
                )),
                0x1b => out.push(format!(
                    "{:?}",
                    Response::z_body_decode(&mut reader, header).unwrap()
                )),
                0x1a => out.push(format!(
                    "{:?}",
                    ResponseFinal::z_body_decode(&mut reader, header).unwrap()
                )),
                0x1e => out.push(format!(
                    "{:?}",
                    Declare::z_body_decode(&mut reader, header).unwrap()
                )),
                0x19 if header & 0x60 == 0 => out.push(format!(
                    "{:?}",
                    InterestFinal::z_body_decode(&mut reader, header).unwrap()
                )),
                0x19 => out.push(format!(
                    "{:?}",
                    Interest::z_body_decode(&mut reader, header).unwrap()
                )),
                other => panic!("unexpected header {other:#04x}"),
            }
        }
    }
    out
}

fn drain_link(link: &mut Link) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| link.poll_output()).collect()
}

fn open_link(batch_size: u16) -> Link {
    let mut link = Link::new(zid(), 1, Duration::ZERO);
    assert_eq!(sent(&drain_link(&mut link)), ["Init"]);
    link.receive(&init_ack(batch_size), Duration::ZERO, |_| {
        panic!("no network messages")
    });
    assert_eq!(link.peer(), Some(peer_zid()));
    assert_eq!(sent(&drain_link(&mut link)), ["Open"]);
    link.receive(&open_ack(), Duration::ZERO, |_| {
        panic!("no network messages")
    });
    assert!(link.is_established());
    link
}

/// A runtime connected to the fake peer, with what it sent so far taken.
fn runtime() -> Runtime {
    let mut runtime = Runtime::new([3u8; 16], 1, Duration::ZERO);
    runtime.receive(&init_ack(u16::MAX), Duration::ZERO);
    runtime.receive(&open_ack(), Duration::ZERO);
    assert!(runtime.is_connected());
    drain(&mut runtime);
    runtime
}

fn drain(runtime: &mut Runtime) -> Vec<String> {
    let batches: Vec<Vec<u8>> = std::iter::from_fn(|| runtime.poll_output()).collect();
    sent(&batches)
}

fn notices(runtime: &mut Runtime) -> Vec<Notice> {
    std::iter::from_fn(|| runtime.poll_notice()).collect()
}

/// The entity id this session puts `key_suffix` through. The client asks for subscribers with an
/// interest instead of a zenoh publisher, and names that same id in every put's `SourceInfo`.
fn publisher_id(rendered: &[String], key_suffix: &str) -> Option<u32> {
    let message = rendered.iter().find(|m| {
        m.starts_with("Interest { id: ") && m.contains(&format!("suffix: \"{key_suffix}\""))
    })?;
    let tail = message.strip_prefix("Interest { id: ")?;
    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn push(key: WireExpr<'_>, payload: &[u8], sinfo: Option<SourceInfo>) -> Vec<u8> {
    network(NetworkBodyRef::Push(&Push {
        wire_expr: key,
        payload: PushBody::Put(Put {
            encoding: Encoding {
                id: 9,
                schema: None,
            },
            sinfo,
            payload,
            ..Default::default()
        }),
        ..Default::default()
    }))
}

fn key(suffix: &str) -> WireExpr<'_> {
    WireExpr {
        suffix,
        ..Default::default()
    }
}

// --- the link ---------------------------------------------------------------------------------

#[test]
fn keep_alives_and_the_lease() {
    let mut link = open_link(u16::MAX);
    assert_eq!(link.next_deadline(), LEASE / 4);
    link.tick(LEASE / 8);
    assert!(drain_link(&mut link).is_empty());
    link.tick(LEASE / 4);
    assert_eq!(sent(&drain_link(&mut link)), ["KeepAlive"]);
    // The peer's keep-alive is life too.
    let keepalive = transport(TransportMessageRef::KeepAlive(&KeepAlive));
    link.receive(&keepalive, LEASE / 2, |_| panic!("no network messages"));
    link.tick(LEASE + LEASE / 4);
    assert!(link.closed().is_none());
    assert_eq!(sent(&drain_link(&mut link)), ["KeepAlive"]);
    link.tick(LEASE * 2);
    assert_eq!(link.closed(), Some(&Closed::LeaseExpired));
    link.tick(LEASE * 3);
    link.receive(&keepalive, LEASE * 3, |_| panic!("closed"));
    assert!(drain_link(&mut link).is_empty());
}

#[test]
fn closing_both_ways() {
    let mut link = open_link(u16::MAX);
    link.close(S);
    assert_eq!(sent(&drain_link(&mut link)), ["Close"]);
    assert_eq!(link.closed(), Some(&Closed::Locally));
    link.close(S);
    assert!(drain_link(&mut link).is_empty());

    let mut link = open_link(u16::MAX);
    let close = transport(TransportMessageRef::Close(&Default::default()));
    link.receive(&close, S, |_| panic!("closed"));
    assert_eq!(link.closed(), Some(&Closed::ByPeer));
}

#[test]
fn what_isnt_zenoh_closes_the_link() {
    let invalid = |batch: &[u8]| {
        let mut link = open_link(u16::MAX);
        link.receive(batch, S, |_| {});
        match link.closed() {
            Some(Closed::Invalid(why)) => why.clone(),
            other => panic!("{other:?}"),
        }
    };
    assert!(invalid(&open_ack()).contains("OpenAck out of turn"));
    assert!(invalid(&init_ack(100)).contains("InitAck out of turn"));
    let outside = push(key("a"), b"1", None);
    assert!(invalid(&outside).contains("outside a frame"));
    assert!(invalid(&frame(&[vec![0x1f]])).contains("unknown network message"));
    // A message cut short.
    let mut short = frame(&[push(key("a/b"), b"payload", None)]);
    short.truncate(short.len() - 3);
    assert!(!invalid(&short).is_empty());
    let mut short = init_ack(100);
    short.truncate(4);
    let mut link = Link::new(zid(), 1, Duration::ZERO);
    link.receive(&short, S, |_| {});
    assert!(matches!(link.closed(), Some(Closed::Invalid(_))));
}

#[test]
fn small_batches_split_messages_and_fragment_large_ones() {
    let mut link = open_link(200);
    let small = Push {
        wire_expr: key("a/b"),
        payload: PushBody::Put(Put {
            payload: &[1; 50],
            ..Default::default()
        }),
        ..Default::default()
    };
    for _ in 0..5 {
        link.send(Reliability::Reliable, NetworkBodyRef::Push(&small));
    }
    let best_effort = Push {
        wire_expr: key("a/c"),
        ..Default::default()
    };
    link.send(Reliability::BestEffort, NetworkBodyRef::Push(&best_effort));
    let large = Push {
        wire_expr: key("a/d"),
        payload: PushBody::Put(Put {
            payload: &[2; 500],
            ..Default::default()
        }),
        ..Default::default()
    };
    link.send(Reliability::BestEffort, NetworkBodyRef::Push(&large));
    link.flush(S);
    let batches = drain_link(&mut link);
    assert!(
        batches.iter().all(|b| b.len() <= 198),
        "{:?}",
        batches.iter().map(Vec::len).collect::<Vec<_>>()
    );
    let kinds = sent(&batches);
    assert_eq!(kinds.iter().filter(|k| k.contains("a/b")).count(), 5);
    assert_eq!(kinds.iter().filter(|k| k.contains("a/c")).count(), 1);
    // Best effort, with more to come, then the last one.
    assert_eq!(kinds.iter().filter(|k| *k == "Fragment 0x46").count(), 2);
    assert_eq!(kinds.last().unwrap(), "Fragment 0x06");
}

/// A fragment as zenoh writes one: `|Z|M|R|0x06|`, its sequence number, extensions, the bytes.
fn fragment(reliable: bool, more: bool, sn: u8, extensions: &[u8], bytes: &[u8]) -> Vec<u8> {
    let mut f = vec![0x06 | if reliable { 0x20 } else { 0 } | if more { 0x40 } else { 0 }];
    if !extensions.is_empty() {
        f[0] |= 0x80;
    }
    f.push(sn);
    f.extend_from_slice(extensions);
    f.extend_from_slice(bytes);
    f
}

#[test]
fn fragments_are_reassembled_and_gaps_dropped() {
    let mut link = open_link(u16::MAX);
    let message = push(key("big/one"), &[7; 300], None);
    let (a, b) = message.split_at(100);
    let mut got = Vec::new();
    // Extensions of each encoding are skipped: unit, then a zint, then a buffer.
    let extensions = [0x81, 0xa2, 0x05, 0x43, 0x02, 0xaa, 0xbb];
    link.receive(&fragment(false, true, 1, &extensions, a), S, |m| {
        got.push(m.reliability)
    });
    link.receive(&fragment(false, false, 2, &[], b), S, |m| {
        got.push(m.reliability)
    });
    assert_eq!(got, [Reliability::BestEffort]);
    // A gap loses what came before it: the stray tail doesn't decode.
    link.receive(&fragment(true, true, 1, &[], a), S, |_| {
        panic!("incomplete")
    });
    link.receive(&fragment(true, false, 5, &[], b), S, |_| panic!("lost"));
    assert!(matches!(link.closed(), Some(Closed::Invalid(_))));

    let mut link = open_link(u16::MAX);
    link.receive(&fragment(true, true, 1, &[0x61], a), S, |_| {});
    assert!(
        matches!(link.closed(), Some(Closed::Invalid(why)) if why.contains("unknown encoding"))
    );
}

// --- the client session ---------------------------------------------------------------------

#[test]
fn commands_wait_for_the_link() {
    let mut runtime = Runtime::new([3u8; 16], 1, Duration::ZERO);
    let owner = runtime
        .with(Duration::ZERO, |s| {
            s.create_owner("web/battery", battery(), ObjectOptions::default())
        })
        .unwrap();
    // Not connected yet: only the handshake goes out.
    assert_eq!(drain(&mut runtime), ["Init"]);
    runtime.receive(&init_ack(u16::MAX), Duration::ZERO);
    assert_eq!(drain(&mut runtime), ["Open"]);
    runtime.receive(&open_ack(), Duration::ZERO);
    let declared = drain(&mut runtime);
    assert!(
        declared.iter().any(|d| d.contains("DeclareToken")),
        "{declared:?}"
    );
    assert!(
        declared.iter().any(|d| d.contains("DeclareQueryable")),
        "{declared:?}"
    );
    assert_eq!(runtime.core().zid().0, format!("{:?}", zid()));
    runtime.with(S, |s| s.close(owner)).unwrap();
    let undeclared = drain(&mut runtime);
    for kind in [
        "UndeclareToken",
        "UndeclareQueryable",
        "UndeclareSubscriber",
        "InterestFinal",
    ] {
        assert!(
            undeclared.iter().any(|d| d.contains(kind)),
            "{kind} in {undeclared:?}"
        );
    }
}

#[test]
fn a_link_that_closes_ends_what_waits_on_it() {
    let mut runtime = Runtime::new([3u8; 16], 1, Duration::ZERO);
    let mirror = runtime
        .with(Duration::ZERO, |s| {
            s.create_mirror("robot/battery", battery(), ObjectOptions::default())
        })
        .unwrap();
    runtime.receive(
        &transport(TransportMessageRef::Close(&Default::default())),
        S,
    );
    assert_eq!(runtime.closed(), Some(&Closed::ByPeer));
    // The mirror's state fetch never went out, and ended.
    let rehydrated = notices(&mut runtime);
    assert!(
        rehydrated.contains(&Notice::Rehydrated {
            object: mirror,
            complete: false
        }),
        "{rehydrated:?}"
    );

    let mut runtime = runtime_with_lease_gets();
    runtime.tick(LEASE * 2);
    assert!(runtime.closed().is_some());
    let ended = notices(&mut runtime);
    assert!(
        ended.iter().any(|n| matches!(
            n,
            Notice::RequestEnded {
                end: RequestEnd::CutShort,
                ..
            }
        )),
        "{ended:?}"
    );
    runtime.close(LEASE * 3);
}

fn runtime_with_lease_gets() -> Runtime {
    let mut runtime = runtime();
    let mirror = runtime
        .with(S, |s| {
            s.create_mirror(
                "robot/battery",
                battery(),
                ObjectOptions {
                    rehydrate: false,
                    ..Default::default()
                },
            )
        })
        .unwrap();
    runtime
        .with(S, |s| {
            s.call(mirror, "set_limit", vec![], CallOptions::default())
        })
        .unwrap();
    drain(&mut runtime);
    runtime
}

#[test]
fn gets_time_out_by_the_clock() {
    let mut runtime = runtime();
    let mirror = runtime
        .with(S, |s| {
            s.create_mirror(
                "robot/battery",
                battery(),
                ObjectOptions {
                    rehydrate: false,
                    ..Default::default()
                },
            )
        })
        .unwrap();
    let options = CallOptions {
        timeout_ms: Some(500),
        parameters: "token=1".into(),
        ..Default::default()
    };
    let request = runtime
        .with(S, |s| s.call(mirror, "set_limit", vec![], options))
        .unwrap();
    let request_sent = drain(&mut runtime);
    assert!(
        request_sent
            .iter()
            .any(|r| r.contains("token=1") && r.contains("@set_limit")),
        "{request_sent:?}"
    );
    assert_eq!(runtime.next_deadline(), S + Duration::from_millis(500));
    runtime.tick(S + Duration::from_millis(500));
    let ended = notices(&mut runtime);
    assert!(
        ended.contains(&Notice::RequestEnded {
            request,
            end: RequestEnd::CutShort
        }),
        "{ended:?}"
    );
}

#[test]
fn router_declarations_by_scope_and_interest() {
    let mut runtime = runtime();
    let mirror = runtime
        .with(S, |s| {
            s.create_mirror(
                "robot/battery",
                battery(),
                ObjectOptions {
                    rehydrate: false,
                    ..Default::default()
                },
            )
        })
        .unwrap();
    notices(&mut runtime);
    // The router names a key expression, then declares the owner's token by it.
    let declare = |id, body| {
        network(NetworkBodyRef::Declare(&Declare {
            id,
            body,
            ..Default::default()
        }))
    };
    let scoped = WireExpr {
        scope: 5,
        suffix: "/sr_alive/abc",
        mapping: Default::default(),
    };
    runtime.receive(
        &frame(&[
            declare(
                None,
                DeclareBody::DeclareKeyExpr(DeclareKeyExpr {
                    id: 5,
                    wire_expr: key("robot/battery"),
                }),
            ),
            declare(
                Some(1),
                DeclareBody::DeclareToken(DeclareToken {
                    id: 40,
                    wire_expr: scoped,
                }),
            ),
            declare(Some(1), DeclareBody::DeclareFinal(DeclareFinal {})),
        ]),
        S,
    );
    assert!(notices(&mut runtime).contains(&Notice::Alive {
        object: mirror,
        alive: true
    }));
    // The same token again changes nothing; it goes once its last declaration goes.
    let scoped = WireExpr {
        scope: 5,
        suffix: "/sr_alive/abc",
        mapping: Default::default(),
    };
    runtime.receive(
        &frame(&[
            declare(
                None,
                DeclareBody::DeclareToken(DeclareToken {
                    id: 41,
                    wire_expr: scoped,
                }),
            ),
            declare(
                None,
                DeclareBody::UndeclareKeyExpr(UndeclareKeyExpr { id: 5 }),
            ),
            declare(
                None,
                DeclareBody::UndeclareToken(UndeclareToken {
                    id: 40,
                    wire_expr: None,
                }),
            ),
        ]),
        S,
    );
    assert!(notices(&mut runtime).is_empty());
    let gone = WireExpr {
        scope: 0,
        suffix: "robot/battery/sr_alive/abc",
        mapping: Default::default(),
    };
    runtime.receive(
        &frame(&[
            declare(
                None,
                DeclareBody::UndeclareToken(UndeclareToken {
                    id: 99,
                    wire_expr: Some(gone),
                }),
            ),
            declare(
                None,
                DeclareBody::UndeclareToken(UndeclareToken {
                    id: 41,
                    wire_expr: None,
                }),
            ),
            // A scope it never named, and a subscriber it never declared.
            declare(
                None,
                DeclareBody::DeclareToken(DeclareToken {
                    id: 42,
                    wire_expr: WireExpr {
                        scope: 6,
                        ..Default::default()
                    },
                }),
            ),
            declare(
                None,
                DeclareBody::DeclareSubscriber(DeclareSubscriber {
                    id: 43,
                    wire_expr: WireExpr {
                        scope: 6,
                        ..Default::default()
                    },
                }),
            ),
            declare(
                None,
                DeclareBody::UndeclareSubscriber(UndeclareSubscriber {
                    id: 44,
                    wire_expr: None,
                }),
            ),
            declare(
                None,
                DeclareBody::DeclareKeyExpr(DeclareKeyExpr {
                    id: 7,
                    wire_expr: WireExpr {
                        scope: 6,
                        ..Default::default()
                    },
                }),
            ),
            declare(
                None,
                DeclareBody::UndeclareToken(UndeclareToken {
                    id: 45,
                    wire_expr: Some(WireExpr {
                        scope: 6,
                        ..Default::default()
                    }),
                }),
            ),
        ]),
        S,
    );
    assert_eq!(
        notices(&mut runtime),
        [Notice::Alive {
            object: mirror,
            alive: false
        }]
    );
}

#[test]
fn the_router_asking_what_we_declare() {
    let mut runtime = runtime();
    let interest = |mode| {
        network(NetworkBodyRef::Interest(&Interest {
            id: 8,
            mode,
            inner: InterestInner {
                options: 0x02,
                wire_expr: None,
            },
            ..Default::default()
        }))
    };
    let fin = network(NetworkBodyRef::InterestFinal(&InterestFinal {
        id: 8,
        ..Default::default()
    }));
    runtime.receive(
        &frame(&[
            interest(InterestMode::CurrentFuture),
            interest(InterestMode::Future),
            fin,
        ]),
        S,
    );
    let answered = drain(&mut runtime);
    assert_eq!(answered.len(), 1, "{answered:?}");
    assert!(
        answered[0].contains("id: Some(8)") && answered[0].contains("DeclareFinal"),
        "{answered:?}"
    );
}

#[test]
fn samples_requests_and_replies_from_the_router() {
    let mut runtime = runtime();
    let options = ObjectOptions {
        rehydrate: false,
        ..Default::default()
    };
    let mirror = runtime
        .with(S, |s| s.create_mirror("robot/battery", battery(), options))
        .unwrap();
    notices(&mut runtime);
    drain(&mut runtime);
    // A put is applied whoever sent it, and no SourceInfo is no reason to drop one: a plain zenoh
    // client writes the same key. A put on a key this session follows nothing goes nowhere.
    runtime.receive(
        &frame(&[
            push(key("robot/battery/voltage"), b"1.0", None),
            push(key("not//a/key"), b"1", None),
        ]),
        S,
    );
    assert_eq!(
        notices(&mut runtime),
        [Notice::Incoming {
            object: mirror,
            path: "voltage".into(),
            data: Data::Value(v("1.0")),
            origin: Origin::Write,
        }]
    );

    // The router sending back what this session put on the field's own publisher is that write
    // coming round again: the mirror doesn't take it a second time.
    runtime
        .with(S, |s| s.set_field(mirror, "voltage", v("2.0")))
        .unwrap();
    let out = drain(&mut runtime);
    let eid = publisher_id(&out, "robot/battery/voltage")
        .expect("a mirror puts through a publisher of its own");
    let own = SourceInfo {
        id: EntityGlobalId { zid: zid(), eid },
        sn: 1,
    };
    runtime.receive(
        &frame(&[push(key("robot/battery/voltage"), b"3.0", Some(own))]),
        S,
    );
    assert!(notices(&mut runtime).is_empty());

    // A request no queryable here answers is finished at once.
    let request = |suffix| {
        network(NetworkBodyRef::Request(&Request {
            id: 77,
            wire_expr: key(suffix),
            payload: RequestBody::Query(Query {
                parameters: "x=1",
                ..Default::default()
            }),
            ..Default::default()
        }))
    };
    runtime.receive(&frame(&[request("nobody/here")]), S);
    let finals = drain(&mut runtime);
    assert!(
        finals.len() == 1 && finals[0].contains("ResponseFinal { rid: 77"),
        "{finals:?}"
    );

    // Replies: an error from a queryable, an error that is zenoh's own timeout, and an answer
    // naming this session as the replier.
    let call = runtime
        .with(S, |s| {
            s.call(mirror, "set_limit", vec![], CallOptions::default())
        })
        .unwrap();
    let rid = drain(&mut runtime)
        .iter()
        .find_map(|r| {
            r.strip_prefix("Request { id: ")
                .map(|rest| rest.split(',').next().unwrap().parse::<u32>().unwrap())
        })
        .unwrap();
    let response = |respid: Option<EntityGlobalId>, payload: ResponseBody<'static>| {
        network(NetworkBodyRef::Response(&Response {
            rid,
            wire_expr: key("robot/battery/@set_limit"),
            respid,
            payload,
            ..Default::default()
        }))
    };
    let error = |text: &'static [u8]| {
        ResponseBody::Err(Err {
            encoding: Encoding {
                id: 9,
                schema: None,
            },
            payload: text,
            ..Default::default()
        })
    };
    let theirs = EntityGlobalId {
        zid: peer_zid(),
        eid: 3,
    };
    let ours = EntityGlobalId {
        zid: zid(),
        eid: 999,
    };
    let unasked = network(NetworkBodyRef::Response(&Response {
        rid: 12345,
        ..Default::default()
    }));
    runtime.receive(
        &frame(&[
            response(None, error(b"Timeout")),
            response(Some(theirs), error(b"{type: KeyError, message: nope}")),
            unasked,
            response(
                Some(ours),
                ResponseBody::Reply(zenoh_proto::msgs::Reply {
                    consolidation: Default::default(),
                    payload: PushBody::Put(Put {
                        encoding: Encoding {
                            id: 9,
                            schema: None,
                        },
                        payload: b"5",
                        ..Default::default()
                    }),
                }),
            ),
            network(NetworkBodyRef::ResponseFinal(&ResponseFinal {
                rid,
                ..Default::default()
            })),
            network(NetworkBodyRef::ResponseFinal(&ResponseFinal {
                rid: 12345,
                ..Default::default()
            })),
        ]),
        S,
    );
    let replies = notices(&mut runtime);
    let failed = spirisynq_core::ReplyError::Remote {
        kind: "KeyError".into(),
        message: "nope".into(),
    };
    assert!(
        replies.contains(&Notice::Reply {
            request: call,
            result: Err(failed)
        }),
        "{replies:?}"
    );
    assert!(
        replies.contains(&Notice::RequestEnded {
            request: call,
            end: RequestEnd::Failed
        }),
        "{replies:?}"
    );
}

#[test]
fn local_calls_that_fail_and_reliable_fields() {
    let mut runtime = runtime();
    let reliable = spirisynq_core::FieldOptions {
        qos: spirisynq_core::Qos {
            reliable: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let options = ObjectOptions {
        fields: vec![("voltage".into(), reliable)],
        ..Default::default()
    };
    let owner = runtime
        .with(S, |s| s.create_owner("web/battery", battery(), options))
        .unwrap();
    let mirror = runtime
        .with(S, |s| {
            s.create_mirror("web/battery", battery(), ObjectOptions::default())
        })
        .unwrap();
    runtime
        .with(S, |s| s.set_field(owner, "voltage", v("1.5")))
        .unwrap();
    let puts = drain(&mut runtime);
    assert!(
        puts.iter()
            .any(|p| p.contains("voltage") && p.contains("Push")),
        "{puts:?}"
    );
    notices(&mut runtime);
    let request = runtime
        .with(S, |s| {
            s.call(mirror, "set_limit", vec![], CallOptions::default())
        })
        .unwrap();
    let call = notices(&mut runtime)
        .into_iter()
        .find_map(|n| match n {
            Notice::Call(call) => Some(call),
            _ => None,
        })
        .unwrap();
    runtime
        .with(S, |s| s.reply_error(call.query, "ValueError", "no"))
        .unwrap();
    let replies = notices(&mut runtime);
    let failed = spirisynq_core::ReplyError::Remote {
        kind: "ValueError".into(),
        message: "no".into(),
    };
    assert!(
        replies.contains(&Notice::Reply {
            request,
            result: Err(failed)
        }),
        "{replies:?}"
    );
    // An answer to a call that has ended goes nowhere.
    let request = runtime
        .with(S, |s| {
            s.call(
                mirror,
                "set_limit",
                vec![],
                CallOptions {
                    timeout_ms: Some(1),
                    ..Default::default()
                },
            )
        })
        .unwrap();
    let call = notices(&mut runtime)
        .into_iter()
        .find_map(|n| match n {
            Notice::Call(call) => Some(call),
            _ => None,
        })
        .unwrap();
    runtime.tick(S * 2);
    assert!(notices(&mut runtime).contains(&Notice::RequestEnded {
        request,
        end: RequestEnd::CutShort
    }));
    runtime
        .with(S * 2, |s| {
            s.reply(call.query, &v("1"))?;
            s.reply_error(call.query, "E", "late")
        })
        .unwrap();
    assert!(notices(&mut runtime).is_empty());
    let _ = Data::Value(v("1"));
}

#[test]
fn queries_it_doesnt_know_are_ignored() {
    let mut client = Client::new(zid(), 1, Duration::ZERO);
    client.receive(&init_ack(u16::MAX), Duration::ZERO);
    client.receive(&open_ack(), Duration::ZERO);
    while client.poll_output().is_some() {}
    for command in [
        Command::Reply {
            query: QueryId(1),
            key: "a".into(),
            sample: Sample::new(vec![], ""),
        },
        Command::ReplyErr {
            query: QueryId(1),
            sample: Sample::new(vec![], ""),
        },
        Command::Finish { query: QueryId(1) },
    ] {
        client.execute(command, S);
    }
    client.send(S);
    assert!(std::iter::from_fn(|| client.poll_output()).all(|b| b.is_empty()));
    assert!(client.poll_event().is_none());
    assert!(client.closed().is_none());
    let _: Option<Event> = None;
    let _ = Attachment { buffer: &[] };
}

#[test]
fn encodings_as_main_zenoh_writes_them() {
    for text in [
        "",
        "application/yaml",
        "text/plain;utf-8",
        "my/encoding",
        "my/encoding;v1",
    ] {
        let wire = encoding::to_wire(text);
        let back = encoding::from_wire(&wire.as_encoding());
        let expected = if text.is_empty() { "zenoh/bytes" } else { text };
        assert_eq!(back, expected);
    }
    assert_eq!(
        encoding::from_wire(&Encoding {
            id: 0xFFFF,
            schema: None
        }),
        ""
    );
    assert_eq!(
        encoding::from_wire(&Encoding {
            id: 999,
            schema: None
        }),
        "unknown(999)"
    );
    assert_eq!(
        encoding::from_wire(&Encoding {
            id: 999,
            schema: Some(b"x")
        }),
        "unknown(999);x"
    );
}

#[test]
fn on_demand_fields_and_mirrors_closing() {
    let mut runtime = runtime();
    let options = ObjectOptions {
        rehydrate: false,
        ..Default::default()
    };
    let mirror = runtime
        .with(S, |s| s.create_mirror("robot/battery", battery(), options))
        .unwrap();
    drain(&mut runtime);
    runtime.with(S, |s| s.subscribe(mirror, "@video")).unwrap();
    let fetch = drain(&mut runtime);
    assert!(
        fetch
            .iter()
            .any(|f| f.contains(";_anyke") && f.contains("field=")),
        "{fetch:?}"
    );
    runtime.with(S, |s| s.close(mirror)).unwrap();
    let closed = drain(&mut runtime);
    assert!(
        closed.iter().any(|c| c.contains("InterestFinal")),
        "{closed:?}"
    );
}

#[test]
fn a_close_after_unsent_messages_keeps_their_order() {
    let mut link = open_link(u16::MAX);
    let message = Push {
        wire_expr: key("a/b"),
        ..Default::default()
    };
    link.send(Reliability::Reliable, NetworkBodyRef::Push(&message));
    link.close(S);
    let sent = sent(&drain_link(&mut link));
    assert!(
        sent.len() == 2 && sent[0].contains("a/b") && sent[1] == "Close",
        "{sent:?}"
    );
}

#[test]
fn sequence_numbers_past_one_byte() {
    let mut link = Link::new(zid(), 300, Duration::ZERO);
    drain_link(&mut link);
    link.receive(&init_ack(200), Duration::ZERO, |_| {});
    drain_link(&mut link);
    link.receive(&open_ack(), Duration::ZERO, |_| {});
    let large = Push {
        wire_expr: key("a/d"),
        payload: PushBody::Put(Put {
            payload: &[2; 500],
            ..Default::default()
        }),
        ..Default::default()
    };
    link.send(Reliability::Reliable, NetworkBodyRef::Push(&large));
    let fragments = drain_link(&mut link);
    // The sequence number is a zint: 300 takes two bytes.
    assert_eq!(&fragments[0][..3], &[0x66, 0xac, 0x02]);
}

#[test]
fn attachments_and_this_sessions_own_entities() {
    let mut runtime = runtime();
    let raw = spirisynq_core::FieldOptions {
        raw: true,
        ..Default::default()
    };
    let options = ObjectOptions {
        fields: vec![("image".into(), raw)],
        raw_methods: vec!["set_limit".into()],
        ..Default::default()
    };
    let owner = runtime
        .with(S, |s| s.create_owner("web/battery", battery(), options))
        .unwrap();
    runtime
        .with(S, |s| {
            s.create_owner("web/other", battery(), ObjectOptions::default())
        })
        .unwrap();
    let no_fetch = ObjectOptions {
        rehydrate: false,
        ..Default::default()
    };
    let mirror = runtime
        .with(S, |s| s.create_mirror("far/battery", battery(), no_fetch))
        .unwrap();
    drain(&mut runtime);
    notices(&mut runtime);
    let with_attachment = |bytes: &[u8]| Sample {
        payload: bytes.to_vec().into(),
        encoding: "image/png".into(),
        attachment: Some(b"meta".to_vec().into()),
    };

    // Out: a put, a call and a reply, each with an attachment.
    runtime
        .with(S, |s| s.send_raw(owner, "image", with_attachment(b"png")))
        .unwrap();
    let call = runtime
        .with(S, |s| {
            s.call_raw(
                mirror,
                "set_limit",
                &[],
                Some(with_attachment(b"args")),
                CallOptions::default(),
            )
        })
        .unwrap();
    let out = drain(&mut runtime);
    assert_eq!(
        out.iter()
            .filter(|o| o.contains("[109, 101, 116, 97]"))
            .count(),
        2,
        "{out:?}"
    );
    let rid: u32 = out
        .iter()
        .find_map(|r| {
            r.strip_prefix("Request { id: ")
                .map(|rest| rest.split(',').next().unwrap().parse().unwrap())
        })
        .unwrap();
    let request = network(NetworkBodyRef::Request(&Request {
        id: 31,
        wire_expr: key("web/battery/@set_limit"),
        payload: RequestBody::Query(Query {
            body: Some(zenoh_proto::exts::Value {
                encoding: Encoding {
                    id: 9,
                    schema: None,
                },
                payload: b"{}",
            }),
            attachment: Some(Attachment { buffer: b"meta" }),
            ..Default::default()
        }),
        ..Default::default()
    }));
    runtime.receive(&frame(&[request]), S);
    let incoming = notices(&mut runtime)
        .into_iter()
        .find_map(|n| match n {
            Notice::Call(call) => Some(call),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        incoming
            .payload
            .unwrap()
            .attachment
            .unwrap()
            .bytes()
            .as_ref(),
        b"meta"
    );
    runtime
        .with(S, |s| {
            s.reply_raw(incoming.query, with_attachment(b"answer"))?;
            s.finish(incoming.query)
        })
        .unwrap();
    let out = drain(&mut runtime);
    assert!(
        out.iter()
            .any(|o| o.contains("rid: 31") && o.contains("[109, 101, 116, 97]")),
        "{out:?}"
    );

    // In: this session's own publisher and queryable, named back by the router.
    let ours = || EntityGlobalId { zid: zid(), eid: 1 };
    let echo = push(
        key("web/battery/voltage"),
        b"1.0",
        Some(SourceInfo { id: ours(), sn: 1 }),
    );
    let answer = network(NetworkBodyRef::Response(&Response {
        rid,
        wire_expr: key("far/battery/@set_limit"),
        respid: Some(ours()),
        payload: ResponseBody::Reply(zenoh_proto::msgs::Reply {
            consolidation: Default::default(),
            payload: PushBody::Put(Put {
                encoding: Encoding {
                    id: 9,
                    schema: None,
                },
                payload: b"5",
                ..Default::default()
            }),
        }),
        ..Default::default()
    }));
    runtime.receive(&frame(&[echo, answer]), S);
    let replies = notices(&mut runtime);
    assert!(
        replies
            .iter()
            .any(|n| matches!(n, Notice::Reply { request, .. } if *request == call)),
        "{replies:?}"
    );

    // The router names this session's own token too: it stays alive until both are gone.
    let mine = format!("web/battery/sr_alive/{:?}", zid());
    let declare = |body| {
        network(NetworkBodyRef::Declare(&Declare {
            id: None,
            body,
            ..Default::default()
        }))
    };
    runtime.receive(
        &frame(&[declare(DeclareBody::DeclareToken(DeclareToken {
            id: 50,
            wire_expr: key(&mine),
        }))]),
        S,
    );
    runtime.with(S, |s| s.close(owner)).unwrap();
    runtime.receive(
        &frame(&[declare(DeclareBody::UndeclareToken(UndeclareToken {
            id: 50,
            wire_expr: None,
        }))]),
        S,
    );
    drain(&mut runtime);
}

#[test]
fn fragments_that_end_short() {
    let mut link = open_link(u16::MAX);
    link.receive(&fragment(true, false, 1, &[], &[]), S, |_| {
        panic!("nothing in it")
    });
    assert!(matches!(link.closed(), Some(Closed::Invalid(_))));
    let mut link = open_link(u16::MAX);
    link.receive(&[0x86, 0x01], S, |_| panic!("no extension"));
    assert!(matches!(link.closed(), Some(Closed::Invalid(_))));
    let mut link = open_link(u16::MAX);
    link.receive(&[0x86, 0x01, 0x41, 0x09, 0x01], S, |_| {
        panic!("short extension")
    });
    assert!(matches!(link.closed(), Some(Closed::Invalid(_))));
}

#[allow(dead_code)]
fn unused(_: NetworkBody<'_>) {}
