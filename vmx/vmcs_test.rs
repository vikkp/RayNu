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
