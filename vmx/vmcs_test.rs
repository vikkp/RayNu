use super::*;

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn new_region_not_launched() {
    let mut r = VmcsRegion::new(1);
    assert!(!r.is_launched());
    assert_eq!(r.handle().id, 1);
    r.mark_launched();
    assert!(r.is_launched());
}

#[test]
fn live_bind_launch_clear_relaunch() {
    let _g = lock();
    reset_live_for_test();
    assert!(matches!(
        VmcsRegion::bind(0x1001, 1, 0x10, 0x20),
        Err(VmcsError::Misaligned)
    ));
    assert!(matches!(
        VmcsRegion::bind(0x2000, 0, 0x10, 0x20),
        Err(VmcsError::BadRevision)
    ));
    assert!(matches!(
        VmcsRegion::bind(0x2000, 1 << 31, 0x10, 0x20),
        Err(VmcsError::BadRevision)
    ));
    assert!(matches!(
        VmcsRegion::bind(0x2000, 1, 0, 0x20),
        Err(VmcsError::BadHost)
    ));
    live_bind(0, 0, 0x2000, 0x1a, 0x1000, 0x2000).unwrap();
    assert!(!live_is_launched(0, 0));
    assert_eq!(live_bound_phys(0, 0), Some(0x2000));
    live_on_launch(0, 0).unwrap();
    assert!(live_is_launched(0, 0));
    live_on_launch(0, 0).unwrap();
    live_on_vmclear(0, 0);
    assert!(!live_is_launched(0, 0));
    assert_eq!(live_bound_phys(0, 0), Some(0x2000));
    live_on_launch(0, 0).unwrap();
    assert!(live_is_launched(0, 0));
    live_drop_slot(0);
    assert_eq!(live_on_launch(0, 0), Err(VmcsError::NotBound));
    assert_eq!(
        live_bind(4, 0, 0x3000, 1, 1, 1),
        Err(VmcsError::BadIndex)
    );
    reset_live_for_test();
}

#[test]
fn live_set_host_rsp_tracks_the_bound_region() {
    let _g = lock();
    reset_live_for_test();
    assert_eq!(live_set_host_rsp(0, 0, 0x1000), Err(VmcsError::NotBound));
    assert_eq!(live_set_host_rsp(0, 0, 0), Err(VmcsError::BadHost));
    assert_eq!(live_set_host_rsp(4, 0, 0x1000), Err(VmcsError::BadIndex));
    live_bind(0, 1, 0x3000, 0x1a, 0x1000, 0x2000).unwrap();
    live_set_host_rsp(0, 1, 0x9000).unwrap();
    assert_eq!(live_host_rsp_for_test(0, 1), Some(0x9000));
    reset_live_for_test();
}

/// Live `Lock` around bind, launch, clear, and drop. Symbolic inputs cover
/// the alignment, revision, host, and index refusals. A second slot stays
/// bound when the first is dropped.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(20)]
fn kani_vmcs_live_bind_launch_clear_drop() {
    reset_live_for_test();
    let slot: usize = kani::any();
    let vcpu: usize = kani::any();
    let phys: u64 = kani::any();
    let revision: u32 = kani::any();
    let host_rip: u64 = kani::any();
    let host_rsp: u64 = kani::any();
    let bound = live_bind(slot, vcpu, phys, revision, host_rip, host_rsp);
    if phys == 0 || phys & 0xfff != 0 {
        assert_eq!(bound, Err(VmcsError::Misaligned));
    } else if revision == 0 || revision & (1 << 31) != 0 {
        assert_eq!(bound, Err(VmcsError::BadRevision));
    } else if host_rip == 0 || host_rsp == 0 {
        assert_eq!(bound, Err(VmcsError::BadHost));
    } else if slot >= 4 || vcpu >= 4 {
        assert_eq!(bound, Err(VmcsError::BadIndex));
    } else {
        assert!(bound.is_ok());
        assert!(!live_is_launched(slot, vcpu));
        assert_eq!(live_bound_phys(slot, vcpu), Some(phys));
        assert!(live_on_launch(slot, vcpu).is_ok());
        assert!(live_is_launched(slot, vcpu));
        live_on_vmclear(slot, vcpu);
        assert!(!live_is_launched(slot, vcpu));
        assert_eq!(live_bound_phys(slot, vcpu), Some(phys));
        assert!(live_on_launch(slot, vcpu).is_ok());
        assert!(live_is_launched(slot, vcpu));
    }

    reset_live_for_test();
    live_bind(0, 0, 0x2000, 1, 0x10, 0x20).unwrap();
    live_bind(1, 0, 0x3000, 1, 0x11, 0x21).unwrap();
    live_on_launch(0, 0).unwrap();
    live_on_launch(1, 0).unwrap();
    live_drop_slot(0);
    assert_eq!(live_on_launch(0, 0), Err(VmcsError::NotBound));
    assert!(!live_is_launched(0, 0));
    assert!(live_is_launched(1, 0));
    assert_eq!(live_bound_phys(1, 0), Some(0x3000));
    live_on_vmclear(4, 0);
    assert!(live_is_launched(1, 0));
}

/// `live_set_host_rsp` refuses a zero stack, a missing bind, and a bad index.
/// A valid update keeps `phys` and the launched bit.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(20)]
fn kani_vmcs_live_set_host_rsp() {
    reset_live_for_test();
    let slot: usize = kani::any();
    let vcpu: usize = kani::any();
    let host_rsp: u64 = kani::any();
    let updated = live_set_host_rsp(slot, vcpu, host_rsp);
    if host_rsp == 0 {
        assert_eq!(updated, Err(VmcsError::BadHost));
    } else if slot >= 4 || vcpu >= 4 {
        assert_eq!(updated, Err(VmcsError::BadIndex));
    } else {
        assert_eq!(updated, Err(VmcsError::NotBound));
    }

    reset_live_for_test();
    live_bind(0, 1, 0x4000, 0x1a, 0x1000, 0x2000).unwrap();
    live_on_launch(0, 1).unwrap();
    assert!(live_is_launched(0, 1));
    let next: u64 = kani::any();
    kani::assume(next != 0);
    live_set_host_rsp(0, 1, next).unwrap();
    assert_eq!(live_host_rsp_for_test(0, 1), Some(next));
    assert_eq!(live_bound_phys(0, 1), Some(0x4000));
    assert!(live_is_launched(0, 1));
    assert_eq!(live_set_host_rsp(0, 1, 0), Err(VmcsError::BadHost));
    assert_eq!(live_host_rsp_for_test(0, 1), Some(next));
}
