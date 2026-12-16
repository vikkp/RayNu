use super::*;

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn lifecycle() {
    let mut v = Vcpu::new(0);
    v.make_runnable();
    v.enter_running();
    v.halt();
    assert_eq!(v.state(), VcpuState::Halted);
}

#[test]
fn tear_down_from_running() {
    let mut v = Vcpu::new(1);
    v.make_runnable();
    v.enter_running();
    assert!(v.tear_down().is_ok());
    assert_eq!(v.state(), VcpuState::TornDown);
    assert!(v.tear_down().is_err());
}

#[test]
fn live_enter_exit_halt_stop_relaunch() {
    let _g = lock();
    reset_live_for_test();
    assert_eq!(live_state(1, 0), None);
    live_enter(1, 0);
    assert_eq!(live_state(1, 0), Some(VcpuState::Running));
    live_exit(1, 0);
    assert_eq!(live_state(1, 0), Some(VcpuState::Halted));
    live_halt(1, 0);
    assert_eq!(live_state(1, 0), Some(VcpuState::Halted));
    live_enter(1, 0);
    assert_eq!(live_state(1, 0), Some(VcpuState::Running));
    live_stop(1, 0);
    assert_eq!(live_state(1, 0), Some(VcpuState::TornDown));
    live_stop(1, 0);
    assert_eq!(live_state(1, 0), Some(VcpuState::TornDown));
    live_enter(1, 0);
    assert_eq!(live_state(1, 0), Some(VcpuState::Running));
    live_stop_slot(1);
    assert_eq!(live_state(1, 0), Some(VcpuState::TornDown));
    live_exit(9, 0);
    assert_eq!(live_state(9, 0), None);
    reset_live_for_test();
}
