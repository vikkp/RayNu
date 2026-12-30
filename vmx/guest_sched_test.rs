//! Host tests for the guest scheduler policy (ADR-022).

use super::*;
use crate::guest::slot;

const Q: u64 = 4_000_000;
const STARVE: u64 = 20_000_000;

fn off() -> Other {
    Other::default()
}

fn busy() -> Other {
    Other {
        on: true,
        halted: false,
        work: false,
        waited_tsc: 0,
        paused: false,
    }
}

fn halted(work: bool, waited_tsc: u64) -> Other {
    Other {
        on: true,
        halted: true,
        work,
        waited_tsc,
        paused: false,
    }
}

#[test]
fn core0_has_no_runnable_unit_when_its_guest_is_paused() {
    // Slot 0 paused on core 0, slot 1 running on core 1: core 0 must idle.
    let assigned = |u: usize| {
        if slot::unit_slot(u) == 1 && slot::unit_vcpu(u) == 0 {
            1
        } else {
            0
        }
    };
    let runnable = |u: usize| {
        let s = slot::unit_slot(u);
        let v = slot::unit_vcpu(u);
        v == 0 && s <= 1 && s != 0
    };
    assert!(!any_runnable_on_core(0, assigned, runnable));
    assert!(any_runnable_on_core(1, assigned, runnable));
    assert_eq!(find_runnable_on_core(0, assigned, runnable), None);
    assert_eq!(
        find_runnable_on_core(1, assigned, runnable),
        Some(slot::unit(1, 0))
    );
}

#[test]
fn leave_picks_the_next_unfrozen_slot() {
    let on = |s: usize| s <= 2;
    let frozen = |s: usize| s == 1;
    assert_eq!(next_runnable_after_leave(0, on, frozen), Some(2));
    assert_eq!(next_runnable_after_leave(2, on, frozen), Some(0));
    let all_paused = |s: usize| s != 0;
    assert_eq!(next_runnable_after_leave(0, on, all_paused), None);
}

#[test]
fn pause_freeze_resume_and_idle_keep_vmcs_launch_state() {
    let home = include_str!("guest_uefi/home.rs");
    let freeze = home
        .split_once("unsafe fn freeze_paused_slot")
        .expect("freeze")
        .1
        .split_once("unsafe fn resume_paused_slot")
        .expect("resume follows freeze")
        .0;
    assert!(freeze.contains("switch_out("), "{freeze}");
    assert!(freeze.contains("home_of("), "{freeze}");
    assert!(freeze.contains("set_home("), "{freeze}");
    assert!(freeze.contains("NO_CORE"), "{freeze}");
    assert!(freeze.contains("AP_NEEDS_LAUNCH"), "{freeze}");
    let resume = home
        .split_once("unsafe fn resume_paused_slot")
        .expect("resume")
        .1
        .split_once("unsafe fn pause_core0_idle")
        .expect("idle follows resume")
        .0;
    assert!(resume.contains("vmclear"), "{resume}");
    assert!(resume.contains("v == 0") || resume.contains("for v in 0.."), "{resume}");
    assert!(resume.contains("NO_CORE"), "{resume}");
    assert!(resume.contains("AP_NEEDS_LAUNCH"), "{resume}");
    assert!(
        !resume.contains("note_loaded(0)"),
        "BSP must stay cleared for switch_in VMLAUNCH"
    );
    let idle = home
        .split_once("unsafe fn pause_core0_idle")
        .expect("idle")
        .1
        .split_once("fn copy_exit_frame")
        .or_else(|| {
            home.split_once("unsafe fn pause_core0_idle")
                .unwrap()
                .1
                .split_once("#[cfg(not(target_os = \"uefi\"))]")
        })
        .expect("idle end")
        .0;
    let release = idle.find("release_guest").expect("drop lock");
    let loop_at = idle.find("loop {").expect("loop");
    assert!(release < loop_at, "drop GuestLock before the idle loop");
    assert!(idle.contains("take_home_req()"));
    assert!(idle.contains("switch_in("));
    assert!(idle.contains("enter_guest()"));
    assert!(
        idle.contains("drain_guest_tx"),
        "paused idle must drain UART TX so VmPaused prints on COM2"
    );
    let idle_resume = idle
        .split_once("if resume_paused_slot(s)")
        .expect("idle resume")
        .1;
    let idle_ok = idle_resume
        .split_once("leave_to_e4();")
        .expect("leave only after a real resume")
        .0;
    assert!(idle_ok.contains("release_guest(s)"));
    assert!(
        idle_resume.contains("continue;"),
        "a rejected resume must stay in pause idle"
    );
    assert!(
        !idle.contains("guest_sched::resume"),
        "idle must not recurse into resume"
    );
    let exit = home
        .split_once("pub unsafe extern \"C\" fn guest_uefi_vmexit")
        .expect("vmexit")
        .1;
    assert!(exit.contains("vmptrld(h_vmcs)"));
    assert!(exit.contains("set_current_vcpu(prev_vcpu)"));
    let held_resume = exit
        .split_once("if held == Some(s)")
        .expect("held resume")
        .1
        .split_once("let prev_vcpu")
        .expect("mid-exit resume follows held")
        .0;
    assert!(held_resume.contains("if resume_paused_slot(s)"));
    assert!(held_resume.contains("leave_to_e4();"));
    assert!(
        held_resume.contains("continue;"),
        "a rejected held resume must not leave to E4"
    );
    let sched = include_str!("guest_sched.rs");
    let resume_fn = sched
        .split_once("pub unsafe fn resume(idle: bool)")
        .expect("resume")
        .1
        .split_once("fn beat(")
        .expect("beat follows resume")
        .0;
    let frozen = resume_fn
        .find("guest_pause::frozen(slot::current())")
        .expect("frozen branch");
    let frozen_body = &resume_fn[frozen..frozen + 700];
    assert!(
        frozen_body.contains("assigned(u) == 0")
            || frozen_body.contains("enter_runnable_or_pause_idle"),
        "{frozen_body}"
    );
    let left = sched
        .split_once("pub unsafe fn on_guest_left()")
        .expect("left")
        .1;
    let stopped = left.find("AuditEvent::VmStopped").expect("VmStopped");
    let idle_call = left.find("pause_core0_idle()").expect("pause idle");
    assert!(
        stopped < idle_call,
        "VmStopped must run before pause_core0_idle"
    );
    assert!(freeze.contains("MAX_VCPUS * 2"));
    assert!(idle.contains("release_guest(s)"));
    assert!(
        !frozen_body.contains("offload(cu)"),
        "frozen resume must not offload the paused unit"
    );
    let launch = sched
        .split_once("pub unsafe fn launch_on_core(core: usize)")
        .expect("launch_on_core")
        .1
        .split_once("pub unsafe fn reenter")
        .expect("reenter follows launch")
        .0;
    assert!(launch.contains("guest_pause::frozen"), "{launch}");
    let smp = include_str!("../arch/host_smp.rs");
    for name in ["fn offload_inner", "fn live_donor_unit", "fn queue_counts"] {
        let body = smp.split_once(name).expect(name).1;
        let body = &body[..body.len().min(900)];
        assert!(
            body.contains("guest_pause::frozen"),
            "{name} must skip frozen slots"
        );
    }
    assert!(freeze.contains("pause_pending(s)"));
    assert!(freeze.contains("clear_home_req_if"));
    assert!(resume.contains("take_resume(s)"));
    assert!(resume.contains("shift_clocks_for_pause"));
    let home_fn = home
        .split_once("unsafe fn take_core0_home")
        .expect("home")
        .1
        .split_once("fn unit_runnable_on_core0")
        .expect("runnable follows home")
        .0;
    let pause_at = home_fn.find("REQ_PAUSE").expect("pause req");
    let adopt_at = home_fn.find("adopt_for_home").expect("adopt");
    assert!(pause_at < adopt_at, "REQ_PAUSE must run before adopt_for_home");
    let exit = home
        .split_once("pub unsafe extern \"C\" fn guest_uefi_vmexit")
        .expect("vmexit")
        .1;
    assert!(exit.contains("frozen(s)"));
    assert!(exit.contains("stop_pending"));
    assert!(exit.contains("raynu_f_stop(\"spa-stop\")"));
    let launch_src = include_str!("guest_uefi/raynu_f_launch.rs");
    let reset = launch_src.find("fn raynu_f_reset_relaunch(").expect("reset");
    let reset_body = &launch_src[reset..reset + 800];
    let recall = reset_body.find("recall_slot(").expect("recall");
    let clear = reset_body.find("reset_on_start(").expect("reset pause");
    assert!(recall < clear);
    let stopped = launch_src
        .split_once("unsafe fn raynu_f_launch_on_stopped_vmcs")
        .expect("stopped launch")
        .1
        .split_once("unsafe fn raynu_f_reset_vmcs_guest_state")
        .expect("reset guest state follows launch")
        .0;
    let bind = stopped.find("stack_top_of(0)").expect("core 0 HOST_RSP");
    let rebind = stopped.find("b23_bind_vmcs").expect("b23 bind");
    assert!(
        bind < rebind,
        "Stop then Start must rebind HOST_RSP to core 0 before b23_bind_vmcs"
    );
    let overlay = launch_src
        .split_once("unsafe fn raynu_f_reset_vmcs_guest_state")
        .expect("overlay")
        .1
        .split_once("unsafe fn raynu_f_reapply_host_xsave")
        .expect("xsave follows overlay")
        .0;
    assert!(
        overlay.contains("vmwrite(VMCS_TSC_OFFSET, 0)"),
        "VMCS reuse must zero hardware TSC offset"
    );
    let launch = include_str!("guest_uefi/launch.rs");
    let halt = launch
        .split_once("pub unsafe fn ap_halt_pause")
        .expect("halt")
        .1
        .split_once("pub unsafe fn yield_guest_until")
        .expect("yield follows halt")
        .0;
    assert!(halt.contains("guest_pause::frozen"));
    assert!(halt.contains("pause_pending"));
    assert!(halt.contains("REQ_PAUSE"));
    let place = launch
        .split_once("unsafe fn place_running_vcpu")
        .expect("place")
        .1;
    assert!(place.contains("guest_pause::frozen"));
    let ap = sched
        .split_once("unsafe fn resume_on_ap")
        .expect("ap")
        .1
        .split_once("pub unsafe fn launch_on_core")
        .expect("launch follows ap")
        .0;
    assert!(ap.contains("pause_pending"));
    assert!(ap.contains("REQ_PAUSE"));
    let net = include_str!("../devices/guest_virtio_net.rs");
    assert!(net.contains("!crate::mgmt::guest_pause::frozen(s)"));
}

#[test]
fn paused_units_are_not_runnable_while_the_slot_stays_on() {
    crate::guest::slot::set_on(0, true);
    assert!(crate::guest::slot::is_on(0));
    let paused = Other {
        on: true,
        halted: false,
        work: false,
        waited_tsc: 0,
        paused: true,
    };
    assert!(!runnable(paused, STARVE));
    assert!(!runnable(Other { paused: true, ..busy() }, STARVE));
    assert_eq!(
        pick(bsp(0), true, Q, Q, STARVE, |_| paused),
        Pick::Stay
    );
    crate::guest::slot::set_on(0, false);
}

#[test]
fn guest_irq_waiting_ro_reads_the_slot_named_by_with_vcpu() {
    use crate::guest::slot;
    use core::sync::atomic::Ordering;
    let prev = slot::current();
    slot::set_current(0);
    slot::set_current_vcpu(0);
    slot::with_slot(0, || {
        super::super::PREEMPT_NOMINAL_DUE_TSC.store(0, Ordering::Release);
    });
    slot::with_slot(1, || {
        super::super::PREEMPT_NOMINAL_DUE_TSC.store(5, Ordering::Release);
    });
    assert_ne!(
        super::super::PREEMPT_NOMINAL_DUE_TSC.load(Ordering::Acquire),
        5,
        "slot 0 does not see slot 1's deadline"
    );
    assert!(slot::with_vcpu(1, 0, || {
        super::super::PREEMPT_NOMINAL_DUE_TSC.load(Ordering::Acquire) == 5
            && super::super::guest_irq_waiting_ro(10)
    }));
    slot::with_slot(1, || {
        super::super::PREEMPT_NOMINAL_DUE_TSC.store(0, Ordering::Release);
    });
    slot::set_current(prev);
}

#[test]
fn a_failed_switch_does_not_clear_the_guest_that_stays() {
    let s = include_str!("guest_sched.rs");
    let left = s.find("fn on_guest_left()").expect("left");
    let body = &s[left..s.len()];
    let fail = body.find("report_switch_kept(next, home_v)").expect("report");
    let tail = &body[fail..fail + 400];
    assert!(tail.contains("return false"));
    assert!(!tail.contains("set_on(next, false)"));
    assert!(!s.contains("set_on(next, false)"));
    let h = include_str!("../arch/host_smp.rs");
    assert!(h.contains("failed; guest stays on (ADR-024)"));
    assert!(h.contains("com2_bytes_direct"));
}

#[test]
fn turning_a_slot_off_clears_its_units_before_the_on_bit() {
    let s = include_str!("guest_sched.rs");
    let left = s.find("fn on_guest_left()").expect("left");
    let body = &s[left..s.len()];
    let recall = body.find("clear_slot_units(cur)").expect("clear units");
    let off = body.find("set_on(cur, false)").expect("off");
    assert!(recall < off, "recall and clear before the on-bit drops");
    let release = body.find("release_guest(cur)").expect("release");
    let rebalance = body.find("rebalance_after_release(&before)").expect("rebalance");
    let side = body.find("serial::side_break()").expect("side");
    let emit = body.find("emit_pending_stop_summary()").expect("emit");
    assert!(release < rebalance && rebalance < side && side < emit);
    let g = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    let reset = g.find("fn raynu_f_reset_relaunch(").expect("reset");
    let reset_body = &g[reset..reset + 2500];
    let q = reset_body.find("recall_slot(").expect("quiesce");
    let check = reset_body.find("slot_launch_block(").expect("check");
    assert!(q < check);
    // After a clear, the launch check is quiet.
    let assigned = [0u8; 4];
    let home = [0xFFu8; 4];
    assert_eq!(launch_block(0, &assigned, &home), None);
}

#[test]
fn a_slot_is_launched_only_when_its_units_are_clear() {
    let clear = [0xFFu8; 4];
    assert_eq!(launch_block(0, &[0, 0, 0, 0], &clear), None);
    assert_eq!(launch_block(0b01, &[0, 0, 0, 0], &clear), Some(LaunchBlock::Up(0)));
    assert_eq!(
        launch_block(0, &[0, 2, 0, 0], &clear),
        Some(LaunchBlock::Assigned(1, 2))
    );
    assert_eq!(
        launch_block(0, &[0, 0, 0, 0], &[0xFF, 0xFF, 1, 0xFF]),
        Some(LaunchBlock::Homed(2, 1))
    );
    let s = include_str!("guest_sched.rs");
    let g = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    assert!(s.contains("slot_launch_block(s)"));
    assert!(g.contains("slot_launch_block(relaunch_slot)"));
    assert!(g.contains("recall_slot(relaunch_slot)"));
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NoteHold {
    Stopped(usize),
    Started(usize),
    Restarted(usize),
}

#[derive(Clone, Copy)]
struct Guest {
    on: bool,
    up: u8,
    assigned: [u8; 4],
    home: [u8; 4],
    cur: usize,
}

fn two_guests_three_cores() -> [Guest; 2] {
    [
        Guest {
            on: true,
            up: 0b11,
            assigned: [0, 1, 0, 0],
            home: [0, 1, 0xFF, 0xFF],
            cur: 1,
        },
        Guest {
            on: true,
            up: 0b11,
            assigned: [0, 2, 0, 0],
            home: [0, 2, 0xFF, 0xFF],
            cur: 1,
        },
    ]
}

/// Stop, shut down, reboot, or power off `which`. A failed switch does not
/// clear the other guest. Reboot relaunches only `which`, as GuestRestarted.
fn leave_one(gs: &mut [Guest; 2], which: usize, reboot: bool, switch_ok: bool) -> Vec<NoteHold> {
    gs[which].up = 0;
    gs[which].assigned = [0; 4];
    gs[which].home = [0xFF; 4];
    gs[which].cur = 0;
    gs[which].on = false;
    let mut notes = vec![NoteHold::Stopped(which)];
    for i in 0..2 {
        if i == which || !gs[i].on {
            continue;
        }
        if let Some(v) = home_vcpu(gs[i].up, &gs[i].assigned) {
            if switch_ok {
                gs[i].cur = v;
            }
        }
    }
    if reboot {
        assert_eq!(
            launch_block(gs[which].up, &gs[which].assigned, &gs[which].home),
            None
        );
        gs[which].on = true;
        gs[which].up = 0b01;
        gs[which].cur = 0;
        notes.push(NoteHold::Restarted(which));
    }
    notes
}

#[test]
fn stop_shutdown_reboot_and_poweroff_leave_the_other_guest() {
    // Stop, Shut down, and poweroff leave the slot off. Reboot brings
    // that slot back and records GuestRestarted, not VmStarted.
    for (name, reboot) in [("stop", false), ("shutdown", false), ("poweroff", false), ("reboot", true)] {
        let _ = name;
        for which in [0usize, 1] {
            for switch_ok in [false, true] {
                let mut gs = two_guests_three_cores();
                let other = 1 - which;
                let saved_up = gs[other].up;
                let saved_assigned = gs[other].assigned;
                let saved_home = gs[other].home;
                let notes = leave_one(&mut gs, which, reboot, switch_ok);
                assert!(gs[other].on, "guest {other} stays on");
                assert_eq!(gs[other].up, saved_up);
                assert_eq!(gs[other].assigned, saved_assigned);
                assert_eq!(gs[other].home, saved_home);
                assert!(notes.contains(&NoteHold::Stopped(which)), "{name}");
                assert!(!notes.iter().any(|n| matches!(
                    n,
                    NoteHold::Stopped(s) | NoteHold::Started(s) | NoteHold::Restarted(s) if *s == other
                )));
                if reboot {
                    assert!(notes.contains(&NoteHold::Restarted(which)));
                    assert!(gs[which].on);
                    assert_eq!(gs[which].cur, 0);
                } else {
                    assert!(!gs[which].on);
                    assert!(!notes.iter().any(|n| matches!(n, NoteHold::Started(_))));
                }
                if switch_ok {
                    assert_eq!(gs[other].cur, 0, "home_vcpu names core 0");
                } else {
                    assert_eq!(gs[other].cur, 1, "a failed switch does not rewrite it");
                }
            }
        }
    }
}

#[test]
fn a_hypervisor_restart_is_not_vm_started() {
    assert!(start_audit_is_vm_started(true));
    assert!(!start_audit_is_vm_started(false));
    let s = include_str!("guest_sched.rs");
    let launch = s.find("fn launch(start: Start)").expect("launch");
    let body = &s[launch..launch + 900];
    let restarted = body.find("GuestRestarted").expect("restarted");
    let started = body.find("VmStarted").expect("started");
    assert!(body.contains("if start.auto"));
    assert!(restarted < started, "auto path is GuestRestarted");
    let g = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    assert!(g.contains("GuestRestarted"));
    assert!(g.contains("RESTART_REBOOT"));
}

#[test]
fn home_vcpu_is_the_one_on_core_0() {
    // vCPU 1 was left current by core 1. vCPU 0 is still assigned to core 0.
    assert_eq!(home_vcpu(0b11, &[0, 1, 0, 0]), Some(0));
    assert_eq!(home_vcpu(0b10, &[0, 1, 0, 0]), None);
    assert_eq!(home_vcpu(0b01, &[0, 2, 0, 0]), Some(0));
    assert_eq!(home_vcpu(0b01, &[2, 0, 0, 0]), None);
}

#[test]
fn a_moved_vmcs_is_launched_and_core0_rewrites_host_rsp() {
    let cleared = crate::arch::host_smp::NO_CORE as usize;
    assert!(moved_vmcs_needs_launch(cleared, 0));
    assert!(moved_vmcs_needs_launch(cleared, 2));
    assert!(moved_vmcs_needs_launch(2, 0));
    assert!(moved_vmcs_needs_launch(0, 2));
    assert!(!moved_vmcs_needs_launch(0, 0));
    assert!(!moved_vmcs_needs_launch(2, 2));
    assert!(rewrite_host_rsp(2, 0, 4), "core 0 loads a VMCS that ran on core 2");
    assert!(rewrite_host_rsp(cleared, 0, 4));
    assert!(rewrite_host_rsp(0, 0, 4), "more than one core rewrites every load");
    assert!(!rewrite_host_rsp(0, 0, 1));
    let s = include_str!("guest_sched.rs");
    let f = s.find("fn switch_in(").expect("switch_in");
    let body = &s[f..f + 4000];
    let home = body.find("home_of(next)").expect("prev home");
    let set = body.find("set_home(next,").expect("set home");
    assert!(home < set, "prev home is read before it is overwritten");
    assert!(body.contains("AP_NEEDS_LAUNCH"));
    assert!(body.contains("bind_host_rsp()"));
    let rearm = body.find("rearm_preempt_on_switch_in()").expect("rearm");
    let sync = body.find("sync_apicv_on_switch_in()").expect("apicv sync");
    assert!(rearm < sync, "APICv RVI/EOI sync runs after preempt rearm");
    let g = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    let bind = g.find("fn bind_host_rsp()").expect("bind");
    let bind_body = &g[bind..bind + 600];
    assert!(
        !bind_body.contains("if core == 0"),
        "core 0 rewrites HOST_RSP"
    );
    assert!(bind_body.contains("stack_top_of(core)"));
}

#[test]
fn recall_saves_once_and_a_remote_vcpu0_takes_stop() {
    assert!(save_context_before_clear(false));
    assert!(!save_context_before_clear(true));
    assert!(take_stop_on_exit(true, 0));
    assert!(!take_stop_on_exit(true, 1));
    assert!(take_stop_on_exit(false, 0));
    assert!(take_stop_on_exit(false, 3));
    let g = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    let rec = g.find("fn remote_recall_and_park(").expect("recall");
    let body = &g[rec..rec + 900];
    let save = body.find("switch_out(").expect("save");
    let clear = body.find("vmclear(").expect("clear");
    assert!(body.contains("save_context_before_clear"));
    assert!(save < clear, "context is saved before VMCLEAR");
    let halt = g.find("fn ap_halt_pause(").expect("halt");
    let halt_body = g[halt..]
        .split("pub unsafe fn core0_halt_pause")
        .next()
        .expect("core0 follows ap halt");
    assert!(halt_body.contains("remote_recall_and_park(true)"));
    let exit = g.find("fn guest_uefi_vmexit(").expect("exit");
    assert!(g[exit..exit + 1500].contains("remote_recall_and_park(false)"));
    let smp = include_str!("../arch/host_smp.rs");
    let hand = smp.find("fn ap_hand_home(").expect("hand");
    assert!(smp[hand..hand + 400].contains("remote_recall_and_park(false)"));
    let stop = g.find("fn raynu_f_stop(").expect("stop");
    let head = &g[stop..stop + 450];
    assert!(head.contains("this_core() != 0"));
    assert!(head.contains("hand_back_to_core0(false)"));
    assert!(g.matches("take_stop_on_exit(").count() >= 2);
}

#[test]
fn one_guest_always_stays() {
    for idle in [false, true] {
        for used in [0, Q - 1, Q, 10 * Q] {
            assert_eq!(pick(0, idle, used, Q, STARVE, |_| off()), Pick::Stay);
        }
    }
}

#[test]
fn busy_guest_keeps_its_quantum_and_does_not_ask_the_others() {
    let mut asked = 0;
    let p = pick(0, false, Q - 1, Q, STARVE, |_| {
        asked += 1;
        busy()
    });
    assert_eq!(p, Pick::Stay);
    assert_eq!(asked, 0);
}

fn bsp(slot_n: usize) -> usize {
    slot::unit(slot_n, 0)
}

/// vCPU 0 of a slot is on; the other vCPUs of every slot are off.
fn vcpu0_only(u: usize, on: impl Fn(usize) -> bool) -> Other {
    if slot::unit_vcpu(u) == 0 && on(slot::unit_slot(u)) {
        busy()
    } else {
        off()
    }
}

#[test]
fn two_busy_guests_alternate_at_the_quantum() {
    let other = |u: usize| vcpu0_only(u, |s| s <= 1);
    assert_eq!(
        pick(bsp(0), false, Q, Q, STARVE, other),
        Pick::Switch(bsp(1))
    );
    assert_eq!(
        pick(bsp(1), false, Q, Q, STARVE, other),
        Pick::Switch(bsp(0))
    );
}

#[test]
fn idle_guest_yields_at_once_to_a_busy_one() {
    let other = |u: usize| vcpu0_only(u, |s| s == 1);
    assert_eq!(
        pick(bsp(0), true, 0, Q, STARVE, other),
        Pick::Switch(bsp(1))
    );
}

#[test]
fn halted_guest_without_work_is_left_alone_until_the_backstop() {
    let quiet = |u: usize| {
        if u == bsp(1) {
            halted(false, STARVE - 1)
        } else {
            off()
        }
    };
    assert_eq!(pick(bsp(0), false, Q, Q, STARVE, quiet), Pick::Stay);
    assert_eq!(pick(bsp(0), true, 0, Q, STARVE, quiet), Pick::Stay);
    let starved = |u: usize| {
        if u == bsp(1) {
            halted(false, STARVE)
        } else {
            off()
        }
    };
    assert_eq!(
        pick(bsp(0), false, Q, Q, STARVE, starved),
        Pick::Switch(bsp(1))
    );
    assert_eq!(
        pick(bsp(0), true, 0, Q, STARVE, starved),
        Pick::Switch(bsp(1))
    );
}

#[test]
fn halted_guest_with_work_runs_at_the_next_quantum_edge() {
    let other = |u: usize| {
        if u == bsp(1) {
            halted(true, 0)
        } else {
            off()
        }
    };
    assert_eq!(pick(bsp(0), false, Q - 1, Q, STARVE, other), Pick::Stay);
    assert_eq!(
        pick(bsp(0), false, Q, Q, STARVE, other),
        Pick::Switch(bsp(1))
    );
}

#[test]
fn round_robin_starts_after_the_current_slot_and_never_picks_it() {
    let all = |u: usize| vcpu0_only(u, |_| true);
    for cur in 0..MAX_GUESTS {
        assert_eq!(
            pick(bsp(cur), false, Q, Q, STARVE, all),
            Pick::Switch(bsp((cur + 1) % MAX_GUESTS))
        );
    }
    let only_three = |u: usize| vcpu0_only(u, |s| s == 3);
    assert_eq!(
        pick(bsp(0), false, Q, Q, STARVE, only_three),
        Pick::Switch(bsp(3))
    );
    assert_eq!(pick(bsp(3), false, Q, Q, STARVE, only_three), Pick::Stay);
}

#[test]
fn two_units_of_one_slot_alternate_after_a_quantum() {
    let other = |u: usize| {
        if slot::unit_slot(u) == 0 && slot::unit_vcpu(u) <= 1 {
            busy()
        } else {
            off()
        }
    };
    assert_eq!(
        pick(slot::unit(0, 0), false, Q, Q, STARVE, other),
        Pick::Switch(slot::unit(0, 1))
    );
    assert_eq!(
        pick(slot::unit(0, 1), false, Q, Q, STARVE, other),
        Pick::Switch(slot::unit(0, 0))
    );
}

#[test]
fn an_idle_unit_yields_to_a_busy_sibling() {
    let other = |u: usize| {
        if u == slot::unit(0, 1) {
            busy()
        } else {
            off()
        }
    };
    assert_eq!(
        pick(slot::unit(0, 0), true, 0, Q, STARVE, other),
        Pick::Switch(slot::unit(0, 1))
    );
}

#[test]
fn a_halted_sibling_with_no_work_is_skipped_until_starve() {
    let quiet = |u: usize| {
        if u == slot::unit(0, 1) {
            halted(false, STARVE - 1)
        } else {
            off()
        }
    };
    assert_eq!(
        pick(slot::unit(0, 0), false, Q, Q, STARVE, quiet),
        Pick::Stay
    );
    let starved = |u: usize| {
        if u == slot::unit(0, 1) {
            halted(false, STARVE)
        } else {
            off()
        }
    };
    assert_eq!(
        pick(slot::unit(0, 0), false, Q, Q, STARVE, starved),
        Pick::Switch(slot::unit(0, 1))
    );
}

#[test]
fn pick_on_core_ignores_another_cores_vcpu() {
    let home = |u: usize| if u == slot::unit(0, 1) { 1 } else { 0 };
    let both = |u: usize| {
        if u == slot::unit(0, 0) || u == slot::unit(0, 1) {
            busy()
        } else {
            off()
        }
    };
    assert_eq!(
        pick_on_core(0, slot::unit(0, 0), false, Q, Q, STARVE, both, home),
        Pick::Stay
    );
    assert_eq!(
        pick_on_core(1, slot::unit(0, 0), true, Q, Q, STARVE, both, home),
        Pick::Switch(slot::unit(0, 1))
    );
}

#[test]
fn pick_never_returns_the_current_unit() {
    for cur in 0..MAX_UNITS {
        assert_eq!(
            pick(cur, false, Q, Q, STARVE, |_| busy()),
            Pick::Switch((cur + 1) % MAX_UNITS)
        );
    }
}

#[test]
fn no_on_guest_waits_longer_than_the_backstop_plus_the_other_quanta() {
    // Four busy guests, vCPU 0 only, 1 tick per step: every guest gets the
    // CPU again within (MAX_GUESTS - 1) quanta.
    let mut cur = bsp(0);
    let mut used = 0u64;
    let mut waited = [0u64; MAX_GUESTS];
    let mut worst = 0u64;
    let bsp_busy = |u: usize| vcpu0_only(u, |_| true);
    for _ in 0..(Q * 40) / 1000 {
        used += 1000;
        let cur_slot = slot::unit_slot(cur);
        for (s, w) in waited.iter_mut().enumerate() {
            if s != cur_slot {
                *w += 1000;
                worst = worst.max(*w);
            }
        }
        if let Pick::Switch(n) = pick(cur, false, used, Q, STARVE, bsp_busy) {
            cur = n;
            used = 0;
            waited[slot::unit_slot(n)] = 0;
        }
    }
    assert!(worst <= Q * (MAX_GUESTS as u64 - 1), "worst={worst}");
}

#[test]
fn runnable_needs_the_guest_on() {
    assert!(!runnable(off(), 0));
    assert!(runnable(busy(), STARVE));
    assert!(!runnable(halted(false, 0), STARVE));
    assert!(runnable(halted(true, 0), STARVE));
    assert!(runnable(halted(false, STARVE), STARVE));
    let mut o = halted(true, STARVE);
    o.on = false;
    assert!(!runnable(o, STARVE));
}

#[test]
fn tsc_arithmetic() {
    assert_eq!(us_to_tsc(2_000, 2_000_000_000, 1), 4_000_000);
    assert_eq!(us_to_tsc(2_000, 0, 1_000_000_000), 2_000_000);
    assert_eq!(us_to_tsc(u64::MAX, u64::MAX, 1), u64::MAX / 1_000_000);
    // 2 ms at 2 GHz with the Skylake rate (TSC / 32).
    assert_eq!(quantum_ticks(2_000_000_000, 1, 5), 125_000);
    assert_eq!(quantum_ticks(0, 2_000_000_000, 5), 125_000);
    assert_eq!(quantum_ticks(1, 1, 31), 1, "never zero");
    assert_eq!(
        quantum_ticks(2_000_000_000, 1, 99),
        quantum_ticks(2_000_000_000, 1, 31)
    );
}

#[test]
fn idle_is_hlt_with_nothing_to_deliver() {
    assert!(guest_idle(true, 0));
    assert!(
        !guest_idle(true, 0x8000_0020),
        "an interrupt is being delivered"
    );
    assert!(!guest_idle(false, 0));
    assert!(!guest_idle(false, 0x8000_0020));
}

const RELOAD: u32 = 0x10_0000;
const SHIFT: u32 = 5;
const QT: u32 = 125_000;

#[test]
fn shared_arm_starts_a_deadline_and_paces_at_the_quantum() {
    let (v, paced, due) = shared_preempt_arm(RELOAD, 0, 1_000, SHIFT, false, None, QT);
    assert_eq!(due, 1_000 + (u64::from(RELOAD) << SHIFT));
    assert_eq!(v, QT);
    assert!(paced);
}

#[test]
fn shared_arm_keeps_the_deadline_across_quanta_and_ends_on_a_real_tick() {
    let start = 1_000u64;
    let (_, _, due) = shared_preempt_arm(RELOAD, 0, start, SHIFT, false, None, QT);
    let mut now = start;
    let mut real = 0;
    for _ in 0..64 {
        let (v, paced, d) = shared_preempt_arm(RELOAD, due, now, SHIFT, false, None, QT);
        assert_eq!(d, due, "the deadline does not move while it is ahead");
        assert!(v >= 1 && v <= RELOAD);
        if paced {
            assert!(v <= QT);
        } else {
            real += 1;
            assert!(now + (u64::from(v) << SHIFT) + (1 << SHIFT) >= due);
            break;
        }
        now += u64::from(v) << SHIFT;
    }
    assert_eq!(real, 1);
}

#[test]
fn shared_arm_delivers_a_tick_that_came_due_while_the_guest_was_off_the_cpu() {
    let due = 10_000u64;
    let (v, paced, d) = shared_preempt_arm(RELOAD, due, due + 5_000_000, SHIFT, false, None, QT);
    assert_eq!((v, paced, d), (1, false, due));
    // That exit is the real tick; the next arm starts a new period.
    let now = due + 5_000_100;
    let (v, paced, d) = shared_preempt_arm(RELOAD, due, now, SHIFT, true, None, QT);
    assert_eq!(d, now + (u64::from(RELOAD) << SHIFT));
    assert_eq!(v, QT);
    assert!(paced);
}

#[test]
fn shared_arm_uart_pace_only_shortens() {
    let (v, paced, _) = shared_preempt_arm(RELOAD, 0, 0, SHIFT, false, Some(10_000), QT);
    assert_eq!((v, paced), (10_000, true));
    let (v, paced, _) = shared_preempt_arm(RELOAD, 0, 0, SHIFT, false, Some(QT * 4), QT);
    assert_eq!((v, paced), (QT, true));
    let (v, _, _) = shared_preempt_arm(RELOAD, 0, 0, SHIFT, false, Some(0), QT);
    assert_eq!(v, 1, "never zero");
}

#[test]
fn shared_arm_short_reload_is_not_paced() {
    // A reload shorter than the quantum is the guest's own tick.
    let (v, paced, _) = shared_preempt_arm(1_000, 0, 0, SHIFT, false, None, QT);
    assert_eq!((v, paced), (1_000, false));
    let (v, paced, _) = shared_preempt_arm(0, 0, 0, SHIFT, false, None, QT);
    assert_eq!((v, paced), (1, false), "reload 0 is treated as 1");
}

#[test]
fn leave_plan_is_one_restart_for_each_start() {
    assert_eq!(leave_plan(true, 0), Leave::StayOff);
    assert_eq!(leave_plan(true, 9), Leave::StayOff);
    assert_eq!(leave_plan(false, 0), Leave::Restart);
    assert_eq!(leave_plan(false, RESTARTS_PER_START), Leave::Off);
    assert_eq!(leave_plan(false, RESTARTS_PER_START + 1), Leave::Off);
}

#[test]
fn xsave_area_holds_avx512_and_amx_and_refuses_more() {
    assert!(xsave_fits(576), "x87 + SSE + header");
    assert!(xsave_fits(2_696), "Skylake-SP AVX-512");
    assert!(xsave_fits(11_008), "Sapphire Rapids AMX");
    assert!(xsave_fits(XSAVE_AREA_BYTES as u32));
    assert!(!xsave_fits(XSAVE_AREA_BYTES as u32 + 64));
    assert!(!xsave_fits(0));
    assert!(!xsave_fits(512));
}

#[test]
fn slot_overhead_counts_every_region() {
    // 32 MiB slab, 4 MiB flash, sink, hole-zero, 32 scratch, one table chunk.
    let n = slot_overhead_chunks(32 << 20, 4 << 20, 32);
    assert_eq!(n, 16 + 2 + 1 + 1 + 32 + 1);
    assert_eq!(slot_overhead_chunks(1, 1, 0), 1 + 1 + 1 + 1 + 1);
}

#[test]
fn slot_report_ram_is_capped_and_has_a_floor() {
    let over = 53;
    assert_eq!(slot_report_chunks(4096, over, 512, 1008), Some(1008));
    assert_eq!(
        slot_report_chunks(over + 512 + 300, over, 512, 1008),
        Some(300)
    );
    assert_eq!(
        slot_report_chunks(over + SLOT_MIN_REPORT_CHUNKS, over, 0, 1008),
        Some(SLOT_MIN_REPORT_CHUNKS)
    );
    assert_eq!(
        slot_report_chunks(over + SLOT_MIN_REPORT_CHUNKS - 1, over, 0, 1008),
        None
    );
    assert_eq!(slot_report_chunks(10, over, 0, 1008), None, "no underflow");
    assert_eq!(slot_report_chunks(0, 0, 0, 1008), None);
}

#[test]
fn constants_are_sane() {
    assert!(QUANTUM_US < STARVE_US);
    assert!(
        STARVE_US <= 20_000,
        "a halted guest's timer is at most this late"
    );
    assert_eq!(ARENA_CHUNK_BYTES, 2 << 20);
    assert_eq!(NESTED_SLOT_DISK_BYTES % ARENA_CHUNK_BYTES, 0);
    assert_eq!(XSAVE_AREA_BYTES % 64, 0);
    assert!(MAX_GUESTS >= 2);
}

#[test]
fn scheduler_is_wired_into_the_one_exit_path() {
    let g = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    let s = include_str!("guest_sched.rs");
    assert!(g.contains("pub mod guest_sched;"));
    assert!(g.contains("guest_sched::resume("));
    assert!(g.contains("guest_sched::mark_running()"));
    assert!(g.contains("guest_sched::on_guest_left()"));
    let left = s.find("fn on_guest_left()").expect("on_guest_left");
    let end = (left + 8000).min(s.len());
    let body = &s[left..end];
    let home = body.find("select_home_vcpu(next)").expect("home");
    let sw = body.find("switch_in(slot::unit(next, home_v)").expect("switch");
    assert!(home < sw, "name the core-0 vCPU before VMPTRLD");
    assert!(g.contains("guest_sched::start_pending_from_idle()"));
    assert!(g.contains("unsafe fn build_slot_machine("));
    // The seated second-guest copy stays gone: one launch path, one exit path.
    assert!(!g.contains("finish_seat_firmware"));
    assert!(!g.contains("SeatUart"));
    // Every guest's CPU state is switched, not only the registers.
    for needle in [
        "xsave64",
        "xrstor64",
        "MSR_KERNEL_GS_BASE",
        "write_dr(6",
        "MSR_PRED_CMD",
    ] {
        assert!(s.contains(needle), "{needle}");
    }
    // The scheduler never prints an iron marker.
    assert!(!s.contains("RAYNU-V-"));
}

#[test]
fn core0_should_halt_park_only_post_ebs_idle_core0() {
    // Single-guest idle on core 0 after OS handoff.
    assert!(core0_should_halt_park(0, true, true, false, false));
    // Multi-guest Pick::Stay idle, no other runnable unit on core 0.
    assert!(core0_should_halt_park(0, true, true, false, false));
    // Pre-EBS / RayNu-F firmware must not park.
    assert!(!core0_should_halt_park(0, true, true, true, false));
    assert!(!core0_should_halt_park(0, true, false, false, false));
    // Non-zero core never uses the core-0 park.
    assert!(!core0_should_halt_park(1, true, true, false, false));
    // Busy: not idle.
    assert!(!core0_should_halt_park(0, false, true, false, false));
    // Another runnable unit on core 0: stay on the scheduler.
    assert!(!core0_should_halt_park(0, true, true, false, true));
}

#[test]
fn p1a_resume_hooks_both_core0_idle_paths_and_keeps_ap_slice() {
    let sched = include_str!("guest_sched.rs");
    let resume = sched
        .split("pub unsafe fn resume(idle: bool)")
        .nth(1)
        .expect("resume");
    assert!(resume.contains("if !slot::cpu_shared()"));
    assert!(resume.contains("core0_should_halt_park"));
    assert!(resume.contains("core0_halt_pause(cu)"));
    let stay = resume.split("Pick::Stay =>").nth(1).expect("stay");
    assert!(stay.contains("core0_halt_pause(cu)"));
    let launch = include_str!("guest_uefi/launch.rs");
    let halt = launch
        .split("pub unsafe fn ap_halt_pause")
        .nth(1)
        .expect("ap halt")
        .split("pub unsafe fn core0_halt_pause")
        .next()
        .expect("core0 follows ap");
    assert!(halt.contains("hz / 5_000"), "AP 200 µs cap stays");
    let core0 = launch
        .split("pub unsafe fn core0_halt_pause")
        .nth(1)
        .expect("core0 halt");
    assert!(core0.contains("spin_loop"));
    assert!(!core0.contains("mwait"));
    assert!(!core0.contains("\"hlt\""));
    assert!(core0.contains("maybe_tick_standing_spa"));
    assert!(core0.contains("poll_wire_to_staging"));
    assert!(core0.contains("take_wake_vcpu"));
    assert!(core0.contains("release_guest"));
}

#[test]
fn p1a_core0_halt_pause_audit_fixes() {
    let launch = include_str!("guest_uefi/launch.rs");
    let core0 = launch
        .split("pub unsafe fn core0_halt_pause")
        .nth(1)
        .expect("core0")
        .split("/// Host control while")
        .next()
        .expect("service follows park");
    assert!(
        !core0.contains("take_core0_home"),
        "park already saved the unit; take_core0_home would switch_out again"
    );
    let vmptrld = core0.find("ops::vmptrld(vmcs)").expect("reload vmcs");
    let inject = core0.find("try_inject_guest_irq()").expect("inject");
    assert!(vmptrld < inject, "VMPTRLD before try_inject_guest_irq");
    let switch_in = core0.find("guest_sched::switch_in(unit").expect("switch_in");
    let clamp = core0.find("clamp_firmware_preempt()").expect("clamp");
    let enter = core0.find("enter_guest()").expect("enter");
    assert!(switch_in < clamp && clamp < enter);
    assert!(!core0.contains("guest_sched::reenter"));
    assert!(core0.contains("injected || intr_window_armed || heartbeat_due"));
    assert!(!core0.contains("has_pending_irr"));
    assert!(core0.contains("hz / 20_000"));
    let wake = launch
        .split("fn core0_halt_wake")
        .nth(1)
        .expect("wake")
        .split("pub unsafe fn yield_guest_until")
        .next()
        .expect("wake end");
    assert!(!wake.contains("host_rx_ready"));
    assert!(!wake.contains("has_pending_irr"));
    let service = launch
        .split("unsafe fn core0_service_parked_control")
        .nth(1)
        .expect("service");
    assert!(service.contains("freeze_paused_slot(s, true)"));
    assert!(service.contains("start_pending_from_idle"));
    assert!(!service.contains("take_core0_home"));
    assert!(service.contains("pause_pending(s)"));
    assert!(service.contains("home_unit_for(s)"));
    assert!(service.contains("guest_sched::switch_in(slot::unit(s, v)"));
    let home = service.find("home_unit_for(s)").expect("adopt");
    let acquire = service[home..]
        .find("acquire_guest(s)")
        .expect("lock after adopt");
    assert!(acquire > 0, "home_unit_for runs before GuestLock");
    let offload = service
        .find("core0_reload_and_offload(unit, true)")
        .expect("offload start");
    let start = service.find("start_pending_from_idle()").expect("start");
    assert!(offload < start);
    let helper = launch
        .split("unsafe fn core0_reload_and_offload")
        .nth(1)
        .expect("reload helper");
    let assigned = helper.find("assigned(unit) != 0").expect("already offloaded");
    let load = helper.find("ops::vmptrld").expect("reload vmcs");
    assert!(assigned < load, "do not VMPTRLD a unit already on an AP");
    assert!(service.contains("assigned(unit) != 0"));
    let units = service.find("for u in 0..slot::MAX_UNITS").expect("core0 units");
    let reclaim = service[units..]
        .find("assigned(unit) != 0")
        .expect("reclaim after unit loop");
    assert!(reclaim > 0, "AP-homed unit reclaim sits after the core-0 unit loop");
    assert!(service[units + reclaim..].contains("home_unit_for(park_s)"));
    assert!(service[units + reclaim..].contains("enter_runnable_or_pause_idle"));
    assert!(service.contains("wake_vcpu(t, 0)"));
    assert!(service.contains("t == park_s || crate::mgmt::guest_pause::frozen(t)"));
    assert!(wake.contains("t == s || crate::mgmt::guest_pause::frozen(t)"));
    assert!(wake.contains("staging_has_frames(ts)"));
    assert!(wake.contains("assigned(u) != 0"));
}

#[test]
fn p1a_irq_wake_audit_covers_device_injectors() {
    let irq = include_str!("../devices/guest_irq.rs");
    assert!(irq.contains("slot::wake_vcpu(s, v)"));
    let lapic = include_str!("../devices/lapic_virt.rs");
    let msi = lapic
        .split("pub fn latch_irr_msi")
        .nth(1)
        .expect("msi")
        .split("fn processor_priority")
        .next()
        .expect("msi end");
    assert!(msi.contains("slot::wake_vcpu(s, 0)"));
    assert!(msi.contains("slot::wake_vcpu(s, v)"));
    assert!(lapic.contains("slot::wake_vcpu(s, v)"));
    let msix = include_str!("../devices/guest_msix.rs");
    assert!(msix.contains("lapic_virt::latch_irr_msi"));
    let nvme = include_str!("../devices/guest_nvme.rs");
    assert!(nvme.contains("latch_irr_msi") || nvme.contains("raise_nvme"));
    let e1000e = include_str!("../devices/guest_e1000e.rs");
    assert!(e1000e.contains("latch_irr_msi") || e1000e.contains("raise_e1000e"));
    let net = include_str!("../devices/guest_virtio_net.rs");
    assert!(net.contains("slot::wake_vcpu(t, 0)"));
    assert!(net.contains("pub fn poll_wire_to_staging"));
    let poll_at = net.find("pub fn poll_wire_to_staging()").expect("poll");
    let poll_end = net[poll_at..]
        .find("fn drain_staged")
        .map(|n| poll_at + n)
        .expect("drain follows poll");
    let poll = &net[poll_at..poll_end];
    assert!(poll.contains("stage_push"));
    assert!(poll.contains("wake_vcpu(t, 0)"));
    assert!(!poll.contains("post_rx"));
    assert!(!poll.contains("deliver_rx"));
    let blk = include_str!("../devices/guest_virtio_blk.rs");
    assert!(blk.contains("raise_virtio"));
    let inj = include_str!("guest_uefi/inject.rs");
    assert!(inj.contains("slot::take_wake_vcpu(slot::current(), slot::current_vcpu())"));
    assert!(!inj.contains("if slot::current_vcpu() != 0"));
}

#[test]
fn apicv_switch_in_syncs_rvi_and_reenter_injects_when_apicv() {
    let sched = include_str!("guest_sched.rs");
    let switch = sched
        .split_once("pub unsafe fn switch_in(next: usize, now: u64)")
        .expect("switch_in")
        .1
        .split_once("unsafe fn fill_fresh_ctx")
        .expect("fill follows switch_in")
        .0;
    assert!(switch.contains("rearm_preempt_on_switch_in()"));
    assert!(switch.contains("sync_apicv_on_switch_in()"));
    let reenter = sched
        .split_once("pub unsafe fn reenter(unit: usize)")
        .expect("reenter")
        .1
        .split_once("pub unsafe fn resume(idle: bool)")
        .expect("resume follows reenter")
        .0;
    assert!(reenter.contains("apicv_active()"));
    assert!(reenter.contains("try_inject_guest_irq()"));
    let inject_at = reenter.find("try_inject_guest_irq()").expect("inject");
    let enter_at = reenter.find("enter_guest()").expect("enter");
    assert!(inject_at < enter_at, "APICv inject runs before enter_guest");
    let inject = include_str!("guest_uefi/inject.rs");
    let sync = inject
        .split_once("unsafe fn sync_apicv_on_switch_in()")
        .expect("sync helper")
        .1
        .split_once("unsafe fn vid_irq_deliverable_now()")
        .expect("vid follows sync")
        .0;
    assert!(sync.contains("apicv_active()"));
    assert!(sync.contains("sync_apicv_eoi_bitmap()"));
    assert!(sync.contains("highest_irr_vec()"));
    assert!(sync.contains("GUEST_INTR_STATUS"));
}

#[test]
fn b18_capped_pick_defers_throttled_units() {
    let busy = |u: usize| Other { on: u < 3, ..Other::default() };
    let home = |_: usize| 0usize;
    // The current unit is throttled mid-quantum: the next free unit runs.
    assert_eq!(pick_capped(0, 0, false, 0, 100, 1000, busy, home, |u| u < 2), Pick::Switch(2));
    // A throttled sibling is skipped.
    assert_eq!(pick_capped(0, 0, false, 100, 100, 1000, busy, home, |u| u == 1), Pick::Switch(2));
    // Every unit throttled: stay, and the caller parks.
    assert_eq!(pick_capped(0, 0, false, 0, 100, 1000, busy, home, |_| true), Pick::Stay);
    // A free unit on another core is not taken (I1).
    assert_eq!(pick_capped(0, 0, false, 0, 100, 1000, busy, |u| usize::from(u != 0), |u| u == 0), Pick::Stay);
    for (idle, used) in [(false, 0), (false, 100), (true, 0)] {
        assert_eq!(
            pick_capped(0, 1, idle, used, 100, 1000, busy, home, |_| false),
            pick_on_core(0, 1, idle, used, 100, 1000, busy, home)
        );
    }
    assert_eq!(hold_step(false, true), Hold::Free);
    assert_eq!(hold_step(true, true), Hold::Wait);
    assert_eq!(hold_step(true, false), Hold::Release);
}

#[test]
fn b18_scheduler_wiring() {
    let s = include_str!("guest_sched.rs");
    assert!(!s.contains("TSC_OFFSET"));
    assert!(!include_str!("../mgmt/guest_quota.rs").contains("TSC_OFFSET"));
    let left = &s[s.find("fn on_guest_left()").unwrap()..];
    assert!(left.find("clear_slot_units(cur)").unwrap() < left.find("guest_quota::clear_slot(cur)").unwrap());
    let launch = include_str!("guest_uefi/raynu_f_launch.rs");
    assert!(launch.find("guest_quota::arm_for_launch(").unwrap() < launch.find("guest_sched::mark_running()").unwrap());
    let inject = include_str!("guest_uefi/inject.rs");
    assert!(inject.contains("guest_nvme::redrain_deferred("));
    assert!(inject.contains("guest_virtio_blk::redrain_deferred("));
}

#[test]
fn b18_ap_hold_lasts_until_expiry_or_a_ready_sibling() {
    let home = |u: usize| if u < 3 { 1 } else { 2 };
    let busy = |_: usize| Other { on: true, ..Other::default() };
    let only = |k: usize| move |u: usize| if u == k { busy(u) } else { off() };
    let hold = |held, thr: &dyn Fn(usize) -> bool, sib: &dyn Fn(usize) -> Other| {
        hold_continues(1, 0, held, STARVE, home, thr, sib)
    };
    let none = |_: usize| false;
    assert!(!hold(false, &none, &|_| off()), "the window ended");
    assert!(hold(true, &none, &only(0)), "alone on the core");
    assert!(hold(true, &none, &only(5)), "a unit on another core does not count");
    assert!(!hold(true, &none, &only(1)), "a ready sibling ends the hold");
    assert!(hold(true, &|u| u == 1, &only(1)), "a throttled sibling does not");
    assert!(hold(true, &none, &|_| Other { on: true, paused: true, ..Other::default() }));
    let idle = Other { on: true, halted: true, ..Other::default() };
    assert!(hold(true, &none, &|_| idle));
    assert!(!hold(true, &none, &|_| Other { work: true, ..idle }));
    assert!(!hold(true, &none, &|_| Other { waited_tsc: STARVE, ..idle }));
}

#[test]
fn b18_hold_wiring_in_the_park_paths() {
    let sched = include_str!("guest_sched.rs");
    assert!(sched.contains("pub fn is_quota_held(unit: usize) -> bool"));
    assert!(sched.contains("pub fn ap_quota_still_held(core: usize, unit: usize) -> bool"));
    let launch = include_str!("guest_uefi/launch.rs");
    let ap = launch.split_once("pub unsafe fn ap_halt_pause").unwrap().1;
    let (body, rest) = ap
        .split_once("while guest_sched::ap_quota_still_held(core, unit) {")
        .unwrap()
        .1
        .split_once("\n    }\n")
        .unwrap();
    let wait = body.find("ap_quota_wait(core, unit);").unwrap();
    let recall = body.find("recall_waiting(core)").unwrap();
    let pause = body.find("guest_pause::pause_pending(s)").unwrap();
    assert!(wait < recall && recall < pause);
    assert!(body.contains("REQ_PAUSE"));
    assert_eq!(body.matches("remote_recall_and_park(true)").count(), 2);
    assert!(!body.contains("reenter") && !body.contains("switch_in"));
    assert!(rest.contains("guest_sched::reenter(unit)"));

    let core0 = launch.split_once("pub unsafe fn core0_halt_pause").unwrap().1;
    assert!(core0.contains("guest_sched::switch_out(unit, !guest_sched::is_quota_held(unit), cpu::rdtsc());"));
    assert!(!core0.contains("switch_out(unit, true"));
}

#[test]
fn b18_core0_park_ignores_held_siblings_and_resumes_released_ones() {
    let sched = include_str!("guest_sched.rs");
    let other = sched
        .split_once("let other_runnable = (0..MAX_UNITS).any(|u| {")
        .unwrap()
        .1
        .split_once("});")
        .unwrap()
        .0;
    assert!(other.contains("&& !capped(u, now)"));
    assert!(sched.contains("pub fn is_halted(u: usize) -> bool"));
    assert!(sched.contains("HALTED.at(slot::unit_slot(u), slot::unit_vcpu(u)).load(Ordering::Acquire)"));

    let launch = include_str!("guest_uefi/launch.rs");
    let (service, wake) = launch
        .split_once("unsafe fn core0_service_parked_control")
        .unwrap()
        .1
        .split_once("fn core0_halt_wake")
        .unwrap();
    for (src, end) in [(service, "continue;\n        }\n        if crate::arch"), (wake, "return true;")] {
        let units = src.split_once("for u in 0..slot::MAX_UNITS").unwrap().1;
        let cond = units.split_once(end).unwrap().0;
        assert!(cond.contains("guest_sched::quota_allows(u)"), "{cond}");
        assert!(cond.contains("slot::wake_vcpu_pending(ts, tv)"), "{cond}");
        assert!(cond.contains("staging_has_frames(ts)"), "{cond}");
        assert!(cond.contains("|| !guest_sched::is_halted(u)"), "{cond}");
    }
}

#[test]
fn b18_stop_and_pause_clear_the_hold() {
    let sched = include_str!("guest_sched.rs");
    let left = sched.split_once("pub unsafe fn on_guest_left()").unwrap().1;
    assert!(left.contains("clear_quota_hold();"));
    let home = include_str!("guest_uefi/home.rs");
    let freeze = home
        .split_once("unsafe fn freeze_paused_slot")
        .unwrap()
        .1
        .split_once("unsafe fn resume_paused_slot")
        .unwrap()
        .0;
    assert!(freeze.contains("guest_sched::clear_quota_hold();"));
}
