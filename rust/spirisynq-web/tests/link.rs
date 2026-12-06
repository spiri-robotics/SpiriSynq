//! The link against a real zenoh peer.

mod common;

use common::{Wire, peer};
use spirisynq_web::link::Link;
use zenoh_proto::fields::ZenohIdProto;

#[test]
fn the_handshake_completes() {
    let (session, address) = peer();
    let mut wire = Wire::connect(&address);
    let zid = ZenohIdProto::try_from(&[7u8; 16][..]).unwrap();
    let mut link = Link::new(zid, 42, wire.now());
    for _ in 0..200 {
        while let Some(batch) = link.poll_output() {
            wire.send(&batch);
        }
        for batch in wire.receive() {
            link.receive(&batch, wire.now(), |_| {});
        }
        if link.is_established() {
            break;
        }
    }
    assert!(link.is_established(), "{:?}", link.closed());
    assert_eq!(
        format!("{:?}", link.peer().unwrap()),
        session.zid().to_string()
    );
}
