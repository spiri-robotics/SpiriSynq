//! A zenoh client session, sans I/O: it carries out the core's [`Command`]s as zenoh messages on
//! a [`Link`], and turns the messages that arrive into the core's [`Event`]s.
//!
//! As a zenoh session does, it also delivers locally: its own puts reach its own subscribers,
//! its own gets its own queryables, its own tokens its own liveliness subscribers, and its own
//! subscribers count towards its publishers' matching status.
//!
//! - **Subscribers, queryables, tokens** are declared to the router (`Declare`).
//! - **Matching status** comes from an interest in subscribers on the publisher's key, current
//!   and future: the router declares the subscribers it knows of to us.
//! - **Liveliness subscribers** are an interest in tokens, current and future, likewise.
//! - **Puts** carry `SourceInfo` (this session and the publisher), so the core recognises its
//!   own samples and an owner's; **replies** carry the replying queryable.
//! - **Gets** accept replies on any key with zenoh's `_anyke` parameter, as main zenoh writes it,
//!   since a queryable checks for it before replying on another key. A get ends when the router
//!   says no more replies come, every local queryable has finished, or its timeout passes.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::time::Duration;

use spirisynq_core::{
    Command, EntityId, Event, Payload, Qos, QueryId, RequestId, Sample, Source, Zid,
};
use zenoh_proto::exts::{
    Attachment, EntityGlobalId, QueryTarget, QueryableInfo, SourceInfo, Value,
};
use zenoh_proto::fields::{ConsolidationMode, Encoding, Reliability, WireExpr, ZenohIdProto};
use zenoh_proto::keyexpr;
use zenoh_proto::msgs::{
    Declare, DeclareBody, DeclareFinal, DeclareQueryable, DeclareSubscriber, DeclareToken, Err,
    Interest, InterestFinal, InterestInner, InterestMode, InterestOptions, NetworkBody,
    NetworkBodyRef, NetworkMessage, Push, PushBody, Put, Query, Reply, Request, RequestBody,
    Response, ResponseBody, ResponseFinal, UndeclareQueryable, UndeclareSubscriber, UndeclareToken,
};

use crate::encoding;
use crate::link::{Closed, Link};

/// The interest option bits zenoh-proto doesn't name: a key expression restricts the interest,
/// and it's named by a suffix.
const RESTRICTED: u8 = 1 << 4;
const NAMED: u8 = 1 << 5;

/// `a` and `b` intersect, as key expressions. A key that isn't one intersects nothing.
fn intersects(a: &str, b: &str) -> bool {
    match (keyexpr::new(a), keyexpr::new(b)) {
        (Ok(a), Ok(b)) => a.intersects(b),
        _ => false,
    }
}

/// A zenoh session id as main zenoh writes it, which the core compares.
pub fn zid_text(zid: &ZenohIdProto) -> String {
    format!("{zid:?}")
}

struct Publisher {
    key: String,
    qos: Qos,
    /// Our id for it on the wire: its `SourceInfo` entity, and its interest in subscribers.
    wire: u32,
    sn: u32,
    matched: bool,
}

struct LivelinessSubscriber {
    key: String,
    wire: u32,
    /// Keys of the tokens reported alive to it, so each is reported once.
    alive: BTreeSet<String>,
}

struct Get {
    request: RequestId,
    key: String,
    any_reply_keys: bool,
    deadline: Option<Duration>,
    /// The router said no more replies come (or there's no router to ask).
    remote_done: bool,
    /// Local queryables still answering.
    local: usize,
}

enum Incoming {
    /// From the network: the router's request id, and our queryable's wire id.
    Remote { rid: u32, queryable: u32 },
    /// From one of our own gets, by its wire id.
    Local { get: u32, queryable: EntityId },
}

/// What to send, once the link is free to take it.
enum Out {
    Declare(u32, String, Kind),
    Undeclare(u32, String, Kind),
    Interest {
        id: u32,
        options: u8,
        key: String,
    },
    InterestFinal(u32),
    DeclareFinal(u32),
    Put {
        key: String,
        qos: Qos,
        source: u32,
        sn: u32,
        sample: Sample,
    },
    Request {
        rid: u32,
        key: String,
        parameters: String,
        payload: Option<Sample>,
        timeout: Option<Duration>,
    },
    Reply {
        rid: u32,
        key: String,
        queryable: u32,
        sample: Sample,
    },
    ReplyErr {
        rid: u32,
        queryable: u32,
        sample: Sample,
    },
    ResponseFinal(u32),
}

#[derive(Clone, Copy)]
enum Kind {
    Subscriber,
    Queryable,
    Token,
}

/// A zenoh client session over a [`Link`].
pub struct Client {
    link: Link,
    zid: ZenohIdProto,
    /// Commands that came before the link was up.
    waiting: Vec<Command>,
    out: Vec<Out>,
    events: VecDeque<Event>,
    next_wire: u32,
    next_query: u64,
    publishers: HashMap<EntityId, Publisher>,
    /// Our own subscribers, queryables and tokens: wire id and key.
    subscribers: BTreeMap<EntityId, (u32, String)>,
    queryables: BTreeMap<EntityId, (u32, String)>,
    tokens: BTreeMap<EntityId, (u32, String)>,
    liveliness: BTreeMap<EntityId, LivelinessSubscriber>,
    /// What the router has declared to us, by its ids.
    remote_subscribers: HashMap<u32, String>,
    remote_tokens: HashMap<u32, String>,
    keyexprs: HashMap<u16, String>,
    gets: HashMap<u32, Get>,
    incoming: HashMap<QueryId, Incoming>,
    /// Requests from the network, by the router's id: how many of our queryables still answer.
    requests: HashMap<u32, usize>,
    /// Whether the link's closing has been passed on.
    ended: bool,
}

impl Client {
    /// A client session starting its handshake with id `zid`. `sn` is the link's first sequence
    /// number, which zenoh wants random.
    pub fn new(zid: ZenohIdProto, sn: u32, now: Duration) -> Client {
        Client {
            link: Link::new(zid, sn, now),
            zid,
            waiting: Vec::new(),
            out: Vec::new(),
            events: VecDeque::new(),
            next_wire: 0,
            next_query: 0,
            publishers: HashMap::new(),
            subscribers: BTreeMap::new(),
            queryables: BTreeMap::new(),
            tokens: BTreeMap::new(),
            liveliness: BTreeMap::new(),
            remote_subscribers: HashMap::new(),
            remote_tokens: HashMap::new(),
            keyexprs: HashMap::new(),
            gets: HashMap::new(),
            incoming: HashMap::new(),
            requests: HashMap::new(),
            ended: false,
        }
    }

    /// This session's id, as the core writes it.
    pub fn zid(&self) -> Zid {
        Zid(zid_text(&self.zid))
    }

    pub fn is_connected(&self) -> bool {
        self.link.is_established()
    }

    /// Why the link closed, if it has.
    pub fn closed(&self) -> Option<&Closed> {
        self.link.closed()
    }

    /// The next batch to send.
    pub fn poll_output(&mut self) -> Option<Vec<u8>> {
        self.link.poll_output()
    }

    /// The next event for the core.
    pub fn poll_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// When [`Client::tick`] next has something to do.
    pub fn next_deadline(&self) -> Duration {
        let gets = self.gets.values().filter_map(|g| g.deadline);
        gets.fold(self.link.next_deadline(), Duration::min)
    }

    /// Carry out a command from the core. What it sends goes out with [`Client::send`].
    pub fn execute(&mut self, command: Command, now: Duration) {
        if !self.link.is_established() && self.link.closed().is_none() {
            self.waiting.push(command);
            return;
        }
        self.command(command, now);
    }

    /// Read a batch that arrived.
    pub fn receive(&mut self, batch: &[u8], now: Duration) {
        let was_up = self.link.is_established();
        let mut messages = Vec::new();
        self.link
            .receive(batch, now, |m| messages.push(Message::from(m)));
        for message in messages {
            self.message(message, now);
        }
        if !was_up && self.link.is_established() {
            for command in std::mem::take(&mut self.waiting) {
                self.command(command, now);
            }
        }
        self.end_if_closed();
    }

    /// Keep the link alive, and end gets whose time is up.
    pub fn tick(&mut self, now: Duration) {
        self.link.tick(now);
        let expired: Vec<u32> = self
            .gets
            .iter()
            .filter(|(_, g)| g.deadline.is_some_and(|d| d <= now))
            .map(|(rid, _)| *rid)
            .collect();
        for rid in expired {
            self.end_get(rid);
        }
        self.end_if_closed();
    }

    /// Close the link.
    pub fn close(&mut self, now: Duration) {
        self.link.close(now);
        self.end_if_closed();
    }

    /// Once the link has closed, nothing more comes: end every get, and run the commands that
    /// waited for it, so the core learns gets ended.
    fn end_if_closed(&mut self) {
        if self.link.closed().is_none() || self.ended {
            return;
        }
        self.ended = true;
        for command in std::mem::take(&mut self.waiting) {
            self.command(command, Duration::ZERO);
        }
        self.out.clear();
        let rids: Vec<u32> = self.gets.keys().copied().collect();
        for rid in rids {
            self.end_get(rid);
        }
    }

    fn wire_id(&mut self) -> u32 {
        self.next_wire += 1;
        self.next_wire
    }

    fn source(&self, id: Option<&Origin>, local: impl Fn(u32) -> Option<EntityId>) -> Source {
        match id {
            None => Source::Unknown,
            Some((zid, eid)) if *zid == self.zid => {
                local(*eid).map_or(Source::Unknown, Source::Local)
            }
            Some((zid, _)) => Source::Remote(Zid(zid_text(zid))),
        }
    }

    // --- the core's commands ----------------------------------------------------------------

    fn command(&mut self, command: Command, now: Duration) {
        let online = self.link.is_established();
        match command {
            Command::DeclarePublisher { id, key, qos } => {
                let wire = self.wire_id();
                let options = InterestOptions::SUBSCRIBERS.options | RESTRICTED | NAMED;
                self.out.push(Out::Interest {
                    id: wire,
                    options,
                    key: key.clone(),
                });
                self.publishers.insert(
                    id,
                    Publisher {
                        key,
                        qos,
                        wire,
                        sn: 0,
                        matched: false,
                    },
                );
                self.update_matching();
            }
            Command::DeclareSubscriber { id, key } => {
                let wire = self.wire_id();
                self.out
                    .push(Out::Declare(wire, key.clone(), Kind::Subscriber));
                self.subscribers.insert(id, (wire, key));
                self.update_matching();
            }
            Command::DeclareQueryable { id, key } => {
                let wire = self.wire_id();
                self.out
                    .push(Out::Declare(wire, key.clone(), Kind::Queryable));
                self.queryables.insert(id, (wire, key));
            }
            Command::DeclareToken { id, key } => {
                let wire = self.wire_id();
                self.out.push(Out::Declare(wire, key.clone(), Kind::Token));
                self.tokens.insert(id, (wire, key.clone()));
                self.token_alive(&key, None);
            }
            Command::DeclareLivelinessSubscriber { id, key } => {
                let wire = self.wire_id();
                let options = InterestOptions::TOKENS.options | RESTRICTED | NAMED;
                self.out.push(Out::Interest {
                    id: wire,
                    options,
                    key: key.clone(),
                });
                let mut subscriber = LivelinessSubscriber {
                    key,
                    wire,
                    alive: BTreeSet::new(),
                };
                for (_, token) in self.tokens.values() {
                    if intersects(token, &subscriber.key) && subscriber.alive.insert(token.clone())
                    {
                        self.events.push_back(Event::Liveliness {
                            subscriber: id,
                            key: token.clone(),
                            alive: true,
                        });
                    }
                }
                self.liveliness.insert(id, subscriber);
            }
            Command::Undeclare { id } => self.undeclare(id),
            Command::Put {
                publisher,
                sample,
                qos,
            } => {
                let Some(p) = self.publishers.get_mut(&publisher) else { return };
                p.sn = p.sn.wrapping_add(1);
                let (key, sn, wire) = (p.key.clone(), p.sn, p.wire);
                let qos = qos.unwrap_or(p.qos);
                for (subscriber, (_, sub_key)) in &self.subscribers {
                    if intersects(sub_key, &key) {
                        self.events.push_back(Event::Sample {
                            subscriber: *subscriber,
                            key: key.clone(),
                            sample: sample.clone(),
                            source: Source::Local(publisher),
                        });
                    }
                }
                if online {
                    self.out.push(Out::Put {
                        key,
                        qos,
                        source: wire,
                        sn,
                        sample,
                    });
                }
            }
            Command::Get {
                id,
                key,
                parameters,
                payload,
                any_reply_keys,
                timeout_ms,
            } => {
                let rid = self.wire_id();
                // zenoh's marker for "reply on any key" goes after the parameters, with a `;` when
                // there are any. Every get the core sends with the marker names what it wants, so a
                // bare marker doesn't come through here; the assert keeps that honest.
                debug_assert!(!(any_reply_keys && parameters.is_empty()));
                let marker = if any_reply_keys { ";_anyke" } else { "" };
                let parameters = format!("{parameters}{marker}");
                let deadline = timeout_ms.map(|ms| now + Duration::from_millis(ms));
                let local: Vec<EntityId> = self
                    .queryables
                    .iter()
                    .filter(|(_, (_, q))| intersects(q, &key))
                    .map(|(id, _)| *id)
                    .collect();
                self.gets.insert(
                    rid,
                    Get {
                        request: id,
                        key: key.clone(),
                        any_reply_keys,
                        deadline,
                        remote_done: !online,
                        local: local.len(),
                    },
                );
                for queryable in local {
                    let query = self.query_id();
                    self.incoming.insert(
                        query,
                        Incoming::Local {
                            get: rid,
                            queryable,
                        },
                    );
                    self.events.push_back(Event::Query {
                        queryable,
                        query,
                        key: key.clone(),
                        parameters: parameters.clone(),
                        payload: payload.clone(),
                    });
                }
                if online {
                    let timeout = timeout_ms.map(Duration::from_millis);
                    self.out.push(Out::Request {
                        rid,
                        key,
                        parameters,
                        payload,
                        timeout,
                    });
                }
                self.end_get_if_done(rid);
            }
            Command::Reply { query, key, sample } => match self.incoming.get(&query) {
                Some(Incoming::Remote { rid, queryable }) => {
                    let (rid, queryable) = (*rid, *queryable);
                    self.out.push(Out::Reply {
                        rid,
                        key,
                        queryable,
                        sample,
                    });
                }
                Some(Incoming::Local { get, queryable }) => {
                    let (get, queryable) = (*get, *queryable);
                    let Some(g) = self.gets.get(&get) else { return };
                    if g.any_reply_keys || intersects(&key, &g.key) {
                        self.events.push_back(Event::Reply {
                            request: g.request,
                            key,
                            result: Ok(sample),
                            replier: Source::Local(queryable),
                        });
                    }
                }
                None => {}
            },
            Command::ReplyErr { query, sample } => match self.incoming.get(&query) {
                Some(Incoming::Remote { rid, queryable }) => {
                    let (rid, queryable) = (*rid, *queryable);
                    self.out.push(Out::ReplyErr {
                        rid,
                        queryable,
                        sample,
                    });
                }
                Some(Incoming::Local { get, queryable }) => {
                    let (get, queryable) = (*get, *queryable);
                    let Some(g) = self.gets.get(&get) else { return };
                    self.events.push_back(Event::Reply {
                        request: g.request,
                        key: String::new(),
                        result: Err(sample),
                        replier: Source::Local(queryable),
                    });
                }
                None => {}
            },
            Command::Finish { query } => match self.incoming.remove(&query) {
                Some(Incoming::Remote { rid, .. }) => {
                    let left = self.requests.entry(rid).or_insert(1);
                    *left -= 1;
                    if *left == 0 {
                        self.requests.remove(&rid);
                        self.out.push(Out::ResponseFinal(rid));
                    }
                }
                Some(Incoming::Local { get, .. }) => {
                    if let Some(g) = self.gets.get_mut(&get) {
                        g.local -= 1;
                        self.end_get_if_done(get);
                    }
                }
                None => {}
            },
        }
    }

    fn query_id(&mut self) -> QueryId {
        self.next_query += 1;
        QueryId(self.next_query)
    }

    fn undeclare(&mut self, id: EntityId) {
        if let Some(p) = self.publishers.remove(&id) {
            self.out.push(Out::InterestFinal(p.wire));
        } else if let Some((wire, key)) = self.subscribers.remove(&id) {
            self.out.push(Out::Undeclare(wire, key, Kind::Subscriber));
            self.update_matching();
        } else if let Some((wire, key)) = self.queryables.remove(&id) {
            self.out.push(Out::Undeclare(wire, key, Kind::Queryable));
        } else if let Some((wire, key)) = self.tokens.remove(&id) {
            self.out
                .push(Out::Undeclare(wire, key.clone(), Kind::Token));
            let still = self.tokens.values().any(|(_, k)| *k == key)
                || self.remote_tokens.values().any(|k| *k == key);
            if !still {
                self.token_gone(&key);
            }
        } else if let Some(s) = self.liveliness.remove(&id) {
            self.out.push(Out::InterestFinal(s.wire));
        }
    }

    /// Report a token alive to the liveliness subscribers it matches that haven't seen it: all
    /// of them, or only the one whose interest the router is answering.
    fn token_alive(&mut self, key: &str, interest: Option<u32>) {
        for (id, s) in &mut self.liveliness {
            let asked = interest.is_none_or(|i| i == s.wire);
            if asked && intersects(key, &s.key) && s.alive.insert(key.to_string()) {
                self.events.push_back(Event::Liveliness {
                    subscriber: *id,
                    key: key.to_string(),
                    alive: true,
                });
            }
        }
    }

    fn token_gone(&mut self, key: &str) {
        for (id, s) in &mut self.liveliness {
            if s.alive.remove(key) {
                self.events.push_back(Event::Liveliness {
                    subscriber: *id,
                    key: key.to_string(),
                    alive: false,
                });
            }
        }
    }

    /// Report each publisher whose matching status changed.
    fn update_matching(&mut self) {
        for (id, p) in &mut self.publishers {
            let matched = self
                .subscribers
                .values()
                .any(|(_, k)| intersects(k, &p.key))
                || self
                    .remote_subscribers
                    .values()
                    .any(|k| intersects(k, &p.key));
            if matched != p.matched {
                p.matched = matched;
                self.events.push_back(Event::Matching {
                    publisher: *id,
                    matched,
                });
            }
        }
    }

    fn end_get_if_done(&mut self, rid: u32) {
        if self
            .gets
            .get(&rid)
            .is_some_and(|g| g.remote_done && g.local == 0)
        {
            self.end_get(rid);
        }
    }

    fn end_get(&mut self, rid: u32) {
        let g = self.gets.remove(&rid).expect("a get under way");
        self.incoming
            .retain(|_, i| !matches!(i, Incoming::Local { get, .. } if *get == rid));
        self.events
            .push_back(Event::RequestDone { request: g.request });
    }

    // --- the network's messages -------------------------------------------------------------

    fn key(&self, expr: &WireOwned) -> Option<String> {
        match expr.scope {
            0 => Some(expr.suffix.clone()),
            scope => self
                .keyexprs
                .get(&scope)
                .map(|prefix| format!("{prefix}{}", expr.suffix)),
        }
    }

    fn message(&mut self, message: Message, now: Duration) {
        let _ = now;
        match message {
            Message::Push {
                key,
                sample,
                source,
            } => {
                let Some(key) = self.key(&key) else { return };
                let source = self.source(source.as_ref(), |eid| {
                    self.publishers
                        .iter()
                        .find(|(_, p)| p.wire == eid)
                        .map(|(id, _)| *id)
                });
                for (subscriber, (_, sub_key)) in &self.subscribers {
                    if intersects(sub_key, &key) {
                        self.events.push_back(Event::Sample {
                            subscriber: *subscriber,
                            key: key.clone(),
                            sample: sample.clone(),
                            source: source.clone(),
                        });
                    }
                }
            }
            Message::Request {
                rid,
                key,
                parameters,
                payload,
            } => {
                let Some(key) = self.key(&key) else { return };
                let matching: Vec<(EntityId, u32)> = self
                    .queryables
                    .iter()
                    .filter(|(_, (_, q))| intersects(q, &key))
                    .map(|(id, (wire, _))| (*id, *wire))
                    .collect();
                if matching.is_empty() {
                    self.out.push(Out::ResponseFinal(rid));
                    return;
                }
                self.requests.insert(rid, matching.len());
                for (queryable, wire) in matching {
                    let query = self.query_id();
                    self.incoming.insert(
                        query,
                        Incoming::Remote {
                            rid,
                            queryable: wire,
                        },
                    );
                    self.events.push_back(Event::Query {
                        queryable,
                        query,
                        key: key.clone(),
                        parameters: parameters.clone(),
                        payload: payload.clone(),
                    });
                }
            }
            Message::Response {
                rid,
                key,
                result,
                replier,
            } => {
                let Some(g) = self.gets.get(&rid) else { return };
                let request = g.request;
                let from_zenoh = replier.as_ref().is_none_or(|(_, eid)| *eid == 0);
                if let Err(e) = &result
                    && from_zenoh
                    && *e.payload.bytes() == *b"Timeout"
                {
                    return;
                }
                let replier = self.source(replier.as_ref(), |eid| {
                    self.queryables
                        .iter()
                        .find(|(_, (w, _))| *w == eid)
                        .map(|(id, _)| *id)
                });
                let key = match &result {
                    Ok(_) => self.key(&key).unwrap_or_default(),
                    Err(_) => String::new(),
                };
                self.events.push_back(Event::Reply {
                    request,
                    key,
                    result,
                    replier,
                });
            }
            Message::ResponseFinal(rid) => {
                if let Some(g) = self.gets.get_mut(&rid) {
                    g.remote_done = true;
                    self.end_get_if_done(rid);
                }
            }
            Message::Declare {
                interest,
                declaration,
            } => self.declaration(interest, declaration),
            Message::Interest { id, current } => {
                // The router asking what we declare: it already has every declaration, as we
                // make them all unasked. A current interest still wants its end marked.
                if current {
                    self.out.push(Out::DeclareFinal(id));
                }
            }
            Message::Other => {}
        }
    }

    fn declaration(&mut self, interest: Option<u32>, declaration: Declaration) {
        match declaration {
            Declaration::KeyExpr(id, expr) => {
                if let Some(key) = self.key(&expr) {
                    self.keyexprs.insert(id, key);
                }
            }
            Declaration::UndeclareKeyExpr(id) => {
                self.keyexprs.remove(&id);
            }
            Declaration::Subscriber(id, expr) => {
                if let Some(key) = self.key(&expr) {
                    self.remote_subscribers.insert(id, key);
                    self.update_matching();
                }
            }
            Declaration::UndeclareSubscriber(id) => {
                if self.remote_subscribers.remove(&id).is_some() {
                    self.update_matching();
                }
            }
            Declaration::Token(id, expr) => {
                if let Some(key) = self.key(&expr) {
                    self.remote_tokens.insert(id, key.clone());
                    self.token_alive(&key, interest);
                }
            }
            Declaration::UndeclareToken(id, expr) => {
                let key = self
                    .remote_tokens
                    .remove(&id)
                    .or_else(|| expr.and_then(|e| self.key(&e)));
                if let Some(key) = key {
                    let still = self.remote_tokens.values().any(|k| *k == key)
                        || self.tokens.values().any(|(_, k)| *k == key);
                    if !still {
                        self.token_gone(&key);
                    }
                }
            }
            Declaration::Other => {}
        }
    }

    // --- sending ----------------------------------------------------------------------------

    /// Put what the commands and messages since the last call want sent into batches.
    pub fn send(&mut self, now: Duration) {
        if !self.link.is_established() {
            return;
        }
        for out in std::mem::take(&mut self.out) {
            self.send_one(out);
        }
        self.link.flush(now);
    }

    fn declare(&mut self, body: DeclareBody<'_>, interest: Option<u32>) {
        let declare = Declare {
            id: interest,
            body,
            ..Default::default()
        };
        self.link
            .send(Reliability::Reliable, NetworkBodyRef::Declare(&declare));
    }

    fn send_one(&mut self, out: Out) {
        let zid = self.zid;
        match out {
            Out::Declare(id, key, kind) => {
                let wire_expr = wire(&key);
                let body = match kind {
                    Kind::Subscriber => {
                        DeclareBody::DeclareSubscriber(DeclareSubscriber { id, wire_expr })
                    }
                    Kind::Queryable => DeclareBody::DeclareQueryable(DeclareQueryable {
                        id,
                        wire_expr,
                        qinfo: QueryableInfo {
                            complete: false,
                            distance: 0,
                        },
                    }),
                    Kind::Token => DeclareBody::DeclareToken(DeclareToken { id, wire_expr }),
                };
                self.declare(body, None);
            }
            Out::Undeclare(id, key, kind) => {
                let wire_expr = Some(wire(&key));
                let body = match kind {
                    Kind::Subscriber => {
                        DeclareBody::UndeclareSubscriber(UndeclareSubscriber { id, wire_expr })
                    }
                    Kind::Queryable => {
                        DeclareBody::UndeclareQueryable(UndeclareQueryable { id, wire_expr })
                    }
                    Kind::Token => DeclareBody::UndeclareToken(UndeclareToken { id, wire_expr }),
                };
                self.declare(body, None);
            }
            Out::DeclareFinal(interest) => {
                self.declare(DeclareBody::DeclareFinal(DeclareFinal {}), Some(interest));
            }
            Out::Interest { id, options, key } => {
                let interest = Interest {
                    id,
                    mode: InterestMode::CurrentFuture,
                    inner: InterestInner {
                        options,
                        wire_expr: Some(wire(&key)),
                    },
                    ..Default::default()
                };
                self.link
                    .send(Reliability::Reliable, NetworkBodyRef::Interest(&interest));
            }
            Out::InterestFinal(id) => {
                let fin = InterestFinal {
                    id,
                    ..Default::default()
                };
                self.link
                    .send(Reliability::Reliable, NetworkBodyRef::InterestFinal(&fin));
            }
            Out::Put {
                key,
                qos,
                source,
                sn,
                sample,
            } => {
                let payload = sample.payload.bytes();
                let attachment = sample.attachment.as_ref().map(Payload::bytes);
                let schema;
                let push = Push {
                    wire_expr: wire(&key),
                    payload: PushBody::Put(Put {
                        encoding: {
                            schema = encoding::to_wire(&sample.encoding);
                            schema.as_encoding()
                        },
                        sinfo: Some(SourceInfo {
                            id: EntityGlobalId { zid, eid: source },
                            sn,
                        }),
                        attachment: attachment.as_deref().map(|buffer| Attachment { buffer }),
                        payload: &payload,
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                let reliability = match qos.reliable {
                    true => Reliability::Reliable,
                    false => Reliability::BestEffort,
                };
                self.link.send(reliability, NetworkBodyRef::Push(&push));
            }
            Out::Request {
                rid,
                key,
                parameters,
                payload,
                timeout,
            } => {
                let bytes = payload.as_ref().map(|s| s.payload.bytes());
                let attachment = payload
                    .as_ref()
                    .and_then(|s| s.attachment.as_ref().map(Payload::bytes));
                let schema = payload.as_ref().map(|s| encoding::to_wire(&s.encoding));
                let request = Request {
                    id: rid,
                    wire_expr: wire(&key),
                    target: QueryTarget::All,
                    timeout,
                    payload: RequestBody::Query(Query {
                        consolidation: ConsolidationMode::None,
                        parameters: &parameters,
                        body: bytes.as_deref().map(|payload| Value {
                            encoding: schema.as_ref().expect("with the payload").as_encoding(),
                            payload,
                        }),
                        attachment: attachment.as_deref().map(|buffer| Attachment { buffer }),
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                self.link
                    .send(Reliability::Reliable, NetworkBodyRef::Request(&request));
            }
            Out::Reply {
                rid,
                key,
                queryable,
                sample,
            } => {
                let payload = sample.payload.bytes();
                let attachment = sample.attachment.as_ref().map(Payload::bytes);
                let schema = encoding::to_wire(&sample.encoding);
                let response = Response {
                    rid,
                    wire_expr: wire(&key),
                    respid: Some(EntityGlobalId {
                        zid,
                        eid: queryable,
                    }),
                    payload: ResponseBody::Reply(Reply {
                        consolidation: ConsolidationMode::None,
                        payload: PushBody::Put(Put {
                            encoding: schema.as_encoding(),
                            attachment: attachment.as_deref().map(|buffer| Attachment { buffer }),
                            payload: &payload,
                            ..Default::default()
                        }),
                    }),
                    ..Default::default()
                };
                self.link
                    .send(Reliability::Reliable, NetworkBodyRef::Response(&response));
            }
            Out::ReplyErr {
                rid,
                queryable,
                sample,
            } => {
                let payload = sample.payload.bytes();
                let schema = encoding::to_wire(&sample.encoding);
                let response = Response {
                    rid,
                    respid: Some(EntityGlobalId {
                        zid,
                        eid: queryable,
                    }),
                    payload: ResponseBody::Err(Err {
                        encoding: schema.as_encoding(),
                        payload: &payload,
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                self.link
                    .send(Reliability::Reliable, NetworkBodyRef::Response(&response));
            }
            Out::ResponseFinal(rid) => {
                let fin = ResponseFinal {
                    rid,
                    ..Default::default()
                };
                self.link
                    .send(Reliability::Reliable, NetworkBodyRef::ResponseFinal(&fin));
            }
        }
    }
}

fn wire(key: &str) -> WireExpr<'_> {
    WireExpr {
        suffix: key,
        ..Default::default()
    }
}

// --- messages, owned ----------------------------------------------------------------------

/// A wire expression, owned.
struct WireOwned {
    scope: u16,
    suffix: String,
}

impl From<&WireExpr<'_>> for WireOwned {
    fn from(w: &WireExpr<'_>) -> Self {
        WireOwned {
            scope: w.scope,
            suffix: w.suffix.to_string(),
        }
    }
}

enum Declaration {
    KeyExpr(u16, WireOwned),
    UndeclareKeyExpr(u16),
    Subscriber(u32, WireOwned),
    UndeclareSubscriber(u32),
    Token(u32, WireOwned),
    UndeclareToken(u32, Option<WireOwned>),
    Other,
}

/// A session and one of its entities.
type Origin = (ZenohIdProto, u32);

/// What arrived, copied out of the batch, so the client can act on it while the link sends.
enum Message {
    Push {
        key: WireOwned,
        sample: Sample,
        source: Option<Origin>,
    },
    Request {
        rid: u32,
        key: WireOwned,
        parameters: String,
        payload: Option<Sample>,
    },
    Response {
        rid: u32,
        key: WireOwned,
        result: Result<Sample, Sample>,
        replier: Option<Origin>,
    },
    ResponseFinal(u32),
    Declare {
        interest: Option<u32>,
        declaration: Declaration,
    },
    Interest {
        id: u32,
        current: bool,
    },
    Other,
}

fn sample(encoding: &Encoding<'_>, payload: &[u8], attachment: Option<&Attachment<'_>>) -> Sample {
    Sample {
        payload: payload.to_vec().into(),
        encoding: encoding::from_wire(encoding),
        attachment: attachment.map(|a| a.buffer.to_vec().into()),
    }
}

impl From<NetworkMessage<'_>> for Message {
    fn from(message: NetworkMessage<'_>) -> Self {
        match message.body {
            NetworkBody::Push(p) => {
                let PushBody::Put(put) = &p.payload;
                Message::Push {
                    key: (&p.wire_expr).into(),
                    sample: sample(&put.encoding, put.payload, put.attachment.as_ref()),
                    source: put.sinfo.as_ref().map(|s| (s.id.zid, s.id.eid)),
                }
            }
            NetworkBody::Request(r) => {
                let RequestBody::Query(q) = &r.payload;
                Message::Request {
                    rid: r.id,
                    key: (&r.wire_expr).into(),
                    parameters: q.parameters.to_string(),
                    payload: q
                        .body
                        .as_ref()
                        .map(|v| sample(&v.encoding, v.payload, q.attachment.as_ref())),
                }
            }
            NetworkBody::Response(r) => {
                let result = match &r.payload {
                    ResponseBody::Reply(reply) => {
                        let PushBody::Put(put) = &reply.payload;
                        Ok(sample(&put.encoding, put.payload, put.attachment.as_ref()))
                    }
                    ResponseBody::Err(e) => Err(sample(&e.encoding, e.payload, None)),
                };
                Message::Response {
                    rid: r.rid,
                    key: (&r.wire_expr).into(),
                    result,
                    replier: r.respid.as_ref().map(|id| (id.zid, id.eid)),
                }
            }
            NetworkBody::ResponseFinal(f) => Message::ResponseFinal(f.rid),
            NetworkBody::Declare(d) => Message::Declare {
                interest: d.id,
                declaration: match &d.body {
                    DeclareBody::DeclareKeyExpr(k) => {
                        Declaration::KeyExpr(k.id, (&k.wire_expr).into())
                    }
                    DeclareBody::UndeclareKeyExpr(k) => Declaration::UndeclareKeyExpr(k.id),
                    DeclareBody::DeclareSubscriber(s) => {
                        Declaration::Subscriber(s.id, (&s.wire_expr).into())
                    }
                    DeclareBody::UndeclareSubscriber(s) => Declaration::UndeclareSubscriber(s.id),
                    DeclareBody::DeclareToken(t) => Declaration::Token(t.id, (&t.wire_expr).into()),
                    DeclareBody::UndeclareToken(t) => {
                        Declaration::UndeclareToken(t.id, t.wire_expr.as_ref().map(Into::into))
                    }
                    _ => Declaration::Other,
                },
            },
            NetworkBody::Interest(i) => Message::Interest {
                id: i.id,
                current: matches!(i.mode, InterestMode::Current | InterestMode::CurrentFuture),
            },
            NetworkBody::InterestFinal(_) => Message::Other,
        }
    }
}
