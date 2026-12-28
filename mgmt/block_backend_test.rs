use super::{BlockBackend, BlockErr, DiskExtent, PercBlockBackend};
use crate::mgmt::disk_store::{DISK_FLAG_GUEST_DISK, DISK_FLAG_SNAPSHOT, DISK_FLAG_TEMPLATE};
use crate::mgmt::megaraid::{
    perc_async_test_arm, perc_async_test_complete, perc_async_test_disarm, perc_async_test_set_extent,
    PERC_IMAGE_BYTES,
};

#[test]
fn disk_extent_flags_and_range() {
    let guest = DiskExtent {
        spare_off: PERC_IMAGE_BYTES,
        disk_bytes: 4096,
        flags: DISK_FLAG_GUEST_DISK,
    };
    let template = DiskExtent {
        flags: DISK_FLAG_TEMPLATE,
        ..guest
    };
    let snap = DiskExtent {
        flags: DISK_FLAG_SNAPSHOT,
        ..guest
    };
    assert!(guest.allows_write());
    assert!(!template.allows_write());
    assert!(!snap.allows_write());
    assert!(guest.validate_range(0, 512));
    assert!(guest.validate_range(3584, 512));
    assert!(!guest.validate_range(4096, 512));
    assert!(!guest.validate_range(0, 0));
}

#[test]
fn perc_backend_dispatches_and_honors_readonly() {
    perc_async_test_disarm();
    perc_async_test_arm();
    perc_async_test_set_extent(PERC_IMAGE_BYTES, 4096);
    let mut be = PercBlockBackend::new();
    let guest = DiskExtent {
        spare_off: PERC_IMAGE_BYTES,
        disk_bytes: 4096,
        flags: DISK_FLAG_GUEST_DISK,
    };
    let token = be.submit_read(guest, 512, 512).expect("read");
    perc_async_test_complete(token.perc.slot, true);
    assert_eq!(be.poll(token), super::BlockPoll::Done { ok: true });
    assert!(be.finish_and_release(token, None));

    let ro = DiskExtent {
        flags: DISK_FLAG_TEMPLATE,
        ..guest
    };
    assert_eq!(
        be.submit_write(ro, 512, &[1u8; 512]),
        Err(BlockErr::ReadOnly)
    );
    assert_eq!(be.submit_read(guest, 4096, 512), Err(BlockErr::BadRange));
    perc_async_test_disarm();
}
