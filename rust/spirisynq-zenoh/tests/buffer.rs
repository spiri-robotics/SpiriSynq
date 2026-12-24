use spirisynq_core::Payload;
use spirisynq_zenoh::{Contiguous, ZenohBytes, zenoh::bytes::ZBytes};

#[test]
fn one_slice_stays_shared_after_the_sample_drops() {
    let payload = Payload::from(ZenohBytes(ZBytes::from("hello")));
    let address = payload.bytes().as_ptr();
    let view = Contiguous::from(&payload);
    drop(payload);
    assert_eq!(view.as_ref().as_ptr(), address);
    assert_eq!(view.as_ref(), b"hello");
}

#[test]
fn fragments_and_non_zenoh_payloads_have_stable_storage() {
    let mut writer = ZBytes::writer();
    writer.append(ZBytes::from("first"));
    writer.append(ZBytes::from("second"));
    let bytes = writer.finish();
    assert_eq!(bytes.slices().count(), 2);
    let joined = Contiguous::from(&Payload::from(ZenohBytes(bytes)));
    assert_eq!(joined.as_ref(), b"firstsecond");
    let owned = Contiguous::from(&Payload::from(vec![1, 2]));
    assert_eq!(owned.as_ref(), &[1, 2]);
    let empty = Contiguous::from(&Payload::from(ZenohBytes(ZBytes::new())));
    assert!(empty.as_ref().is_empty());
}
