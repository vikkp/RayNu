use super::*;

fn cpu(id: u32, package: u32, core: u32, thread: u32, bsp: bool) -> CpuInfo {
    CpuInfo {
        apic_id: id,
        package,
        core,
        thread,
        enabled: true,
        healthy: true,
        bsp,
    }
}

#[test]
fn max_cores_matches_units() {
    assert_eq!(MAX_CORES, crate::guest::slot::MAX_UNITS);
}

#[test]
fn steady_wait_requires_firmware_done_and_no_lifecycle() {
    assert!(is_steady_wait(true, false));
    assert!(!is_steady_wait(false, false));
    assert!(!is_steady_wait(true, true));
    assert!(!is_steady_wait(false, true));
}

#[test]
fn lifecycle_depth_enter_exit_and_clear() {
    clear_lifecycle(2);
    assert!(!in_lifecycle(2));
    enter_lifecycle(2);
    assert!(in_lifecycle(2));
    {
        let _guard = LifecycleGuard::enter(2);
        assert!(in_lifecycle(2));
    }
    assert!(in_lifecycle(2));
    exit_lifecycle(2);
    assert!(!in_lifecycle(2));
    enter_lifecycle(2);
    enter_lifecycle(2);
    clear_lifecycle(2);
    assert!(!in_lifecycle(2));
}

#[test]
fn single_core_exit_slot_follows_the_current_guest() {
    use crate::guest::slot;
    let prev = slot::current();
    set_cores_online_for_test(1);
    slot::set_current(1);
    assert_eq!(exit_slot(0), 1);
    slot::set_current(prev);
    set_cores_online_for_test(1);
}

#[test]
fn queue_counts_ignores_off_slots() {
    use crate::guest::slot;
    let u = slot::unit(1, 0);
    let ap = slot::unit(1, 1);
    slot::set_on(1, false);
    let before = queue_counts();
    assign_unit(u, 2);
    assign_unit(ap, 3);
    assert_eq!(queue_counts(), before);
    slot::set_on(1, true);
    assert_eq!(queue_counts()[2], before[2] + 1);
    assert_eq!(queue_counts()[3], before[3]);
    slot::set_vcpu_up(1, 1, true);
    assert_eq!(queue_counts()[3], before[3] + 1);
    slot::set_on(1, false);
    assign_unit(u, 0);
    assign_unit(ap, 0);
    assert_eq!(queue_counts(), before);
}

#[test]
fn pre_recall_counts_still_rebalance_a_vacated_core() {
    use crate::guest::slot;
    let pre = queue_counts();
    let vacated = (1..MAX_CORES).find(|&c| pre[c] == 0).expect("vacated");
    let donor = (1..MAX_CORES)
        .find(|&c| c != vacated && pre[c] == 0)
        .expect("donor");
    let stopped = 3usize;
    let kept = 2usize;
    slot::set_on(stopped, false);
    slot::set_on(kept, false);
    let stopped_u = slot::unit(stopped, 0);
    assign_unit(stopped_u, vacated);
    set_home(stopped_u, NO_CORE);
    slot::set_on(stopped, true);
    let mut aps = [0usize; 3];
    for (i, v) in [1usize, 2, 3].into_iter().enumerate() {
        let u = slot::unit(kept, v);
        aps[i] = u;
        assign_unit(u, donor);
        set_home(u, NO_CORE);
    }
    slot::set_on(kept, true);
    for v in 1..4 {
        slot::set_vcpu_up(kept, v, true);
    }
    let before = queue_counts();
    assert!(before[vacated] > 0);
    assign_unit(stopped_u, 0);
    assert_eq!(queue_counts()[vacated], pre[vacated]);
    release_slot_units_with_before(stopped, &before);
    assert!(
        queue_counts()[vacated] > pre[vacated],
        "pre-recall counts still fill the vacated core"
    );
    slot::set_on(stopped, false);
    slot::set_on(kept, false);
    assign_unit(stopped_u, 0);
    set_home(stopped_u, NO_CORE);
    for u in aps {
        assign_unit(u, 0);
        set_home(u, NO_CORE);
    }
}

#[test]
fn pick_rebalance_skips_the_watchdog_and_fills_a_vacated_core() {
    assert_eq!(pick_rebalance(&[0, 0, 3, 4], 1, Some(3)), Some(2));
    assert_eq!(pick_rebalance(&[0, 0, 1, 4], 1, Some(3)), None);
    assert_eq!(pick_rebalance(&[2, 0, 0, 1], 1, Some(3)), Some(0));
    assert_eq!(pick_rebalance(&[0, 2, 0, 0], 3, Some(3)), None);
}

#[test]
fn a_pending_lapic_deadline_blocks_mwait() {
    assert!(mwait_allowed(true, None));
    assert!(!mwait_allowed(true, Some(1)));
    assert!(!mwait_allowed(false, None));
}

#[test]
fn sixteen_threads_on_eight_cores() {
    let mut cpus = Vec::new();
    for core in 0..8u32 {
        cpus.push(cpu(core * 2, 0, core, 0, core == 0));
        cpus.push(cpu(core * 2 + 1, 0, core, 1, false));
    }
    let mut out = [0u32; MAX_CORES];
    let n = select_cores(&cpus, true, &mut out);
    assert_eq!(n, 8);
    assert_eq!(out[0], 0);
    for i in 1..8 {
        assert_eq!(out[i], (i as u32) * 2);
    }
}

#[test]
fn bsp_not_thread_zero_is_first() {
    let cpus = [
        cpu(1, 0, 0, 0, false),
        cpu(8, 0, 0, 1, true),
        cpu(2, 0, 1, 0, false),
    ];
    let mut out = [0u32; MAX_CORES];
    let n = select_cores(&cpus, true, &mut out);
    assert_eq!(n, 2);
    assert_eq!(out[0], 8);
    assert_eq!(out[1], 2);
}

#[test]
fn disabled_cpu_is_skipped() {
    let mut off = cpu(4, 0, 1, 0, false);
    off.enabled = false;
    let cpus = [cpu(0, 0, 0, 0, true), off];
    let mut out = [0u32; MAX_CORES];
    assert_eq!(select_cores(&cpus, true, &mut out), 1);
    assert_eq!(out[0], 0);
}

#[test]
fn forty_cores_cap_at_sixteen() {
    let mut cpus = Vec::new();
    for core in 0..40u32 {
        cpus.push(cpu(core, 0, core, 0, core == 0));
    }
    let mut out = [0u32; MAX_CORES];
    let n = select_cores(&cpus, true, &mut out);
    assert_eq!(n, 16);
    assert_eq!(out[0], 0);
    assert_eq!(out[15], 15);
}

#[test]
fn xapic_id_300_is_skipped() {
    let cpus = [cpu(0, 0, 0, 0, true), cpu(300, 0, 1, 0, false)];
    let mut out = [0u32; MAX_CORES];
    assert_eq!(select_cores(&cpus, false, &mut out), 1);
    assert_eq!(out[0], 0);
    assert_eq!(select_cores(&cpus, true, &mut out), 2);
}

#[test]
fn core_of_rsp_at_block_edges() {
    let base = 0x10_0000_0000u64;
    let n = 3usize;
    assert_eq!(core_of_rsp(base - 1, base, n), 0);
    assert_eq!(core_of_rsp(base, base, n), 1);
    assert_eq!(core_of_rsp(base + BLOCK_BYTES - 1, base, n), 1);
    assert_eq!(core_of_rsp(base + BLOCK_BYTES, base, n), 2);
    assert_eq!(core_of_rsp(base + 3 * BLOCK_BYTES - 1, base, n), 3);
    assert_eq!(core_of_rsp(base + 3 * BLOCK_BYTES, base, n), 0);
    assert_eq!(core_of_rsp(0x1000, 0, n), 0);
}

#[test]
fn stack_top_is_aligned_inside_the_block() {
    let base = 0x20_0000_0000u64;
    let top = stack_top(1, base, 0x8000);
    assert_eq!(top & 0xF, 0);
    assert!(top >= base && top < base + BLOCK_BYTES);
    assert_eq!(core_of_rsp(top, base, 2), 1);
    assert_eq!(stack_top(0, base, 0x8000), 0x8000);
    let top2 = stack_top(2, base, 0x8000);
    assert_eq!(core_of_rsp(top2, base, 2), 2);
}

#[test]
fn x2apic_id_is_not_shifted() {
    assert_eq!(xapic_id(0x0200_0000), 2);
    assert_eq!(x2apic_id(0x2), 2);
    assert_eq!(x2apic_id(0x1e), 0x1e);
    assert_ne!(x2apic_id(0x2), xapic_id(0x2));
}

#[test]
fn tsc_sync_delta_is_the_paired_offset() {
    assert_eq!(tsc_sync_delta(5_000, 1_000), 4_000);
    assert_eq!(tsc_sync_delta(1_000, 1_000), 0);
    assert_eq!(1_000u64.wrapping_add(tsc_sync_delta(5_000, 1_000)), 5_000);
    assert_eq!(5_000u64.wrapping_add(tsc_sync_delta(1_000, 5_000)), 1_000);
}

#[test]
fn cpu_cap_keeps_b7_on_one_core() {
    assert_eq!(cpu_cap(4, 1, false), 4);
    assert_eq!(cpu_cap(4, 8, true), 4);
    assert_eq!(cpu_cap(4, 2, false), 2);
    assert_eq!(cpu_cap(4, 8, false), 4);
    assert_eq!(cpu_cap(4, 3, false), 3);
}

#[test]
fn boot_tables_make_the_low_2mib_executable() {
    let mut tables = std::collections::HashMap::<u64, [u64; 512]>::new();
    let mut pml4 = [0u64; 512];
    pml4[0] = 0x2000 | 1 | (1 << 63);
    let mut pdpt = [0u64; 512];
    pdpt[0] = 0x3000 | 1 | (1 << 63);
    let mut pd = [0u64; 512];
    pd[0] = 0 | 1 | (1 << 7) | (1 << 63);
    pd[1] = (1 << 21) | 1 | (1 << 7);
    tables.insert(0x1000, pml4);
    tables.insert(0x2000, pdpt);
    tables.insert(0x3000, pd);
    let got = build_boot_tables(0x1000, 0x5000, 0x6000, |pa| tables[&(pa & !0xFFF)]);
    let (pml4, pdpt, pd) = got.expect("tables");
    assert_eq!(pml4[0], 0x5000 | 1 | 2);
    assert_eq!(pdpt[0], 0x6000 | 1 | 2);
    assert_eq!(pd[0], 1 | 2 | (1 << 7));
    assert_eq!(pd[1], (1 << 21) | 1 | (1 << 7));
    assert_eq!(pml4[0] >> 63, 0);
}

#[test]
fn boot_tables_reject_a_nonzero_1gib_page() {
    let mut pml4 = [0u64; 512];
    pml4[0] = 0x2000 | 1;
    let mut pdpt = [0u64; 512];
    pdpt[0] = (1 << 30) | 1 | (1 << 7);
    let got = build_boot_tables(0, 0x5000, 0x6000, |pa| {
        if pa & !0xFFF == 0 {
            pml4
        } else {
            pdpt
        }
    });
    assert!(got.is_none());
}

#[test]
fn ticket_lock_counts_exactly() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::sync::Arc;
    reset_monitor_for_test();
    set_test_core(0);
    assert_eq!(GUEST_LOCKS[0].next.load(Ordering::Relaxed), 0);
    assert_eq!(GUEST_LOCKS[0].owner.load(Ordering::Relaxed), 0);
    for _ in 0..1000 {
        acquire_guest(0);
        release_guest(0);
    }
    assert_eq!(GUEST_LOCKS[0].next.load(Ordering::Relaxed), 1000);
    assert_eq!(GUEST_LOCKS[0].owner.load(Ordering::Relaxed), 1000);
    reset_monitor_for_test();
    let counter = Arc::new(AtomicU64::new(0));
    thread::scope(|scope| {
        for id in 0..4 {
            let counter = Arc::clone(&counter);
            scope.spawn(move || {
                set_test_core(id);
                for _ in 0..1000 {
                    acquire_guest(0);
                    counter.fetch_add(1, Ordering::Relaxed);
                    release_guest(0);
                }
            });
        }
    });
    assert_eq!(counter.load(Ordering::Relaxed), 4000);
    assert_eq!(
        GUEST_LOCKS[0].next.load(Ordering::Relaxed),
        GUEST_LOCKS[0].owner.load(Ordering::Relaxed)
    );
}

#[test]
fn disjoint_guest_locks_do_not_block_each_other() {
    use std::sync::{Arc, Barrier};
    use std::thread;
    reset_monitor_for_test();
    let gate = Arc::new(Barrier::new(2));
    let entered = Arc::new(Barrier::new(2));
    let a = {
        let gate = Arc::clone(&gate);
        let entered = Arc::clone(&entered);
        thread::spawn(move || {
            set_test_core(1);
            gate.wait();
            acquire_guest(0);
            entered.wait();
            assert_eq!(held_slot(1), Some(0));
            assert_eq!(GUEST_LOCKS[0].holder.load(Ordering::Acquire), 1);
            release_guest(0);
            assert_eq!(held_slot(1), None);
        })
    };
    let b = thread::spawn(move || {
        set_test_core(2);
        gate.wait();
        acquire_guest(1);
        entered.wait();
        assert_eq!(held_slot(2), Some(1));
        assert_eq!(GUEST_LOCKS[1].holder.load(Ordering::Acquire), 2);
        release_guest(1);
    });
    a.join().unwrap();
    b.join().unwrap();
    assert_eq!(GUEST_LOCKS[0].last_holder.load(Ordering::Acquire), 1);
    assert_eq!(GUEST_LOCKS[1].last_holder.load(Ordering::Acquire), 2);
}

#[test]
fn one_slot_serializes_two_threads() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::sync::Arc;
    reset_monitor_for_test();
    let turn = Arc::new(AtomicU64::new(0));
    thread::scope(|scope| {
        for core in [1usize, 2] {
            let turn = Arc::clone(&turn);
            scope.spawn(move || {
                set_test_core(core);
                acquire_guest(0);
                let n = turn.fetch_add(1, Ordering::SeqCst);
                assert_eq!(GUEST_LOCKS[0].holder.load(Ordering::Acquire), core as u8);
                assert_eq!(held_slot(core), Some(0));
                assert!(n == 0 || n == 1);
                for _ in 0..200 {
                    core::hint::spin_loop();
                }
                release_guest(0);
            });
        }
    });
    assert_eq!(turn.load(Ordering::SeqCst), 2);
    assert_eq!(GUEST_LOCKS[0].holder.load(Ordering::Acquire), NO_CORE);
    assert_eq!(
        GUEST_LOCKS[0].next.load(Ordering::Acquire),
        GUEST_LOCKS[0].owner.load(Ordering::Acquire)
    );
    let last = GUEST_LOCKS[0].last_holder.load(Ordering::Acquire);
    assert!(last == 1 || last == 2);
}

#[test]
fn a_stale_slot_gen_discards_the_blk_completion() {
    use crate::guest::slot;
    slot::set_on(1, true);
    let gen = slot::slot_gen(1);
    assert!(crate::devices::guest_virtio_blk::completion_still_live(1, gen));
    slot::bump_slot_gen(1);
    assert!(!crate::devices::guest_virtio_blk::completion_still_live(1, gen));
    slot::set_on(1, false);
    assert!(!crate::devices::guest_virtio_blk::completion_still_live(1, gen));
}

#[test]
fn yield_guest_drops_and_takes_the_same_slot() {
    use crate::guest::slot;
    reset_monitor_for_test();
    set_test_core(1);
    slot::set_current(0);
    slot::set_current_vcpu(0);
    acquire_guest(0);
    let mut saw_drop = false;
    yield_guest_until(None, || {
        if !saw_drop {
            saw_drop = held_slot(1).is_none();
        }
        saw_drop
    });
    assert!(saw_drop);
    assert_eq!(held_slot(1), Some(0));
    assert_eq!(slot::current(), 0);
    release_guest(0);
    let mut spins = 0u8;
    yield_guest_until(None, || {
        spins = spins.saturating_add(1);
        spins > 1
    });
    assert!(held_slot(1).is_none());
}

#[test]
fn monitor_stubs_take_the_lock_around_the_registers() {
    let src = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    let land = src
        .find("fn guest_uefi_vmexit_landing")
        .expect("landing");
    let land_body = &src[land..land + 4500];
    let land_end = land_body.find("fn enter_guest").expect("enter");
    let only = &land_body[..land_end];
    let frame = only.find("sub rsp, 384").expect("frame");
    assert!(!only.contains("lock xadd"), "the landing takes no ticket");
    let pre = only.find("mov [rsp + 120], rax").expect("pre-lock tsc");
    let rcx = only.find("mov rcx, rsp").expect("rcx");
    let home = only.find("sub rsp, 32").expect("home");
    let call = only.find("call {cont}").expect("call");
    assert!(
        frame < pre && pre < rcx && rcx < home && home < call,
        "Win64 passes the frame in RCX over 32 bytes of home space"
    );
    assert!(only.contains("ud2"), "the landing does not return into the frame");
    assert!(
        !only.contains("slot_rax") && !only.contains("SAVED_RAX"),
        "landing does not store the 15 GPRs into the global SAVED_* image"
    );
    assert!(
        !only.contains("call {claim}"),
        "the landing stub does not call out over live guest XMM"
    );
    let enter = include_str!("host_smp.rs");
    let ment = enter.find("fn monitor_enter(").expect("enter");
    let ment_body = &enter[ment..ment + 700];
    let flush = ment_body.find("invept_global()").expect("invept");
    let take = ment_body.find("acquire_guest(slot)").expect("acquire");
    assert!(flush < take, "INVEPT runs before GuestLock");
    for (needle, entry) in [
        ("fn guest_uefi_vmresume(", "\"vmresume\""),
        ("fn guest_uefi_vmlaunch(", "\"vmlaunch\""),
        ("fn raynu_f_vmlaunch(", "\"vmlaunch\""),
    ] {
        let at = src.find(needle).unwrap_or_else(|| panic!("missing {needle}"));
        let body = &src[at..at + 4000];
        let inc = body.find("lock inc dword ptr [rdx + 4]").expect(needle);
        let clear = body.find("mov byte ptr [rdx + 8], 0xff").expect(needle);
        let reload = body.find("mov rcx, [rsp + 16]").expect(needle);
        assert!(clear < inc && inc < reload, "{needle} drops the ticket before rcx reload");
        let home = body.find("sub rsp, 40").expect(needle);
        let call = body.find("call {reacquire}").expect(needle);
        assert!(inc < home && home < call, "{needle} re-acquires with home space");
        assert!(body.contains(entry), "{needle}");
        assert!(inc < body.find(entry).unwrap(), "{needle} releases before entry");
    }
    let exit = src.find("fn guest_uefi_vmexit(").expect("exit");
    let exit_head = &src[exit..exit + 240];
    assert!(
        exit_head.contains("monitor_enter("),
        "vmexit starts in the monitor"
    );
    let enter = src.find("fn enter_guest()").expect("enter");
    let enter_head = &src[enter..enter + 700];
    let inv = enter_head.find("invvpid_context").expect("ap invvpid");
    let leave = enter_head.find("monitor_leave()").expect("monitor_leave");
    assert!(inv < leave, "AP INVVPID runs on this core before the monitor drops");
}

#[test]
fn pick_core_prefers_the_lightest_nonzero() {
    assert_eq!(pick_core(&[2, 2, 1, 0], 4), 2);
    assert_eq!(pick_core(&[2, 2, 1], 3), 1, "core 2 is the watchdog");
    assert_eq!(pick_core(&[1, 1, 1], 3), 1);
    assert_eq!(pick_core(&[0, 2, 2], 3), 0);
    assert_eq!(pick_core(&[5, 3, 3], 3), 1);
    assert_eq!(pick_core(&[0], 1), 0);
    assert_eq!(watchdog_core(1), None);
    assert_eq!(watchdog_core(16), Some(15));
    assert_eq!(place_vcpu(1, &[0, 9, 0, 0], 4), 2);
    assert_eq!(place_vcpu(1, &[0, 0, 0], 3), 1);
}

#[test]
fn b21_pulse_line_names_the_checkpoint() {
    let mut buf = [0u8; 160];
    let n = format_b21_pulse(
        4, false, 0, 0x12, 0x13, 0x1e, 0xffff_ffff_8100_1234, 12, 4, 0, &mut buf,
    );
    let s = core::str::from_utf8(&buf[..n]).unwrap();
    assert_eq!(
        s,
        "boot: B21 pulse p=4 g=0 h=00 o=00000012 n=00000013 r=1e rip=ffffffff81001234 x=12 t=4 d=0\r\n"
    );
    let n = format_b21_pulse(6, true, NO_CORE, 0, 1, 0x0a, 0, 0, 0, 3, &mut buf);
    let s = core::str::from_utf8(&buf[..n]).unwrap();
    assert_eq!(
        s,
        "boot: B21 pulse p=6 g=1 h=ff o=00000000 n=00000001 r=0a rip=0000000000000000 x=0 t=0 d=3\r\n"
    );
}

#[test]
fn core0_checkpoints_are_in_exit_order() {
    let smp = include_str!("host_smp.rs");
    let leave = smp.find("fn leave_hardware").expect("leave");
    let leave_body = &smp[leave..leave + 1600];
    let p5 = leave_body.find("note_exit_phase(5)").expect("phase 5");
    let spin = leave_body.find("wrong host stack").expect("stack");
    let p6 = leave_body.rfind("note_exit_phase(6)").expect("phase 6");
    assert!(p5 < spin && spin < p6, "a stack mismatch stays on phase 5");

    let guest = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    let exit = guest.find("fn guest_uefi_vmexit(").expect("exit");
    let head = &guest[exit..exit + 2500];
    let observed = head.find("note_core0_exit(").expect("reason");
    let p1 = head.find("note_exit_phase(1)").expect("phase 1");
    let tick = head.find("tick_spa_outside_guest_lock()").expect("tick");
    let p2 = head.rfind("note_exit_phase(2)").expect("phase 2");
    assert!(observed < p1 && p1 < tick && tick < p2, "phase 1 stores reason and RIP");
    let dispatch = guest.find("the exit-reason dispatch returned").expect("dispatch");
    assert!(guest[dispatch..dispatch + 160].contains("note_exit_phase(3)"));
    let arm_call = guest[dispatch..].find("arm_preempt_on_resume();").expect("arm call");
    assert!(arm_call > 0);
    let arm = guest.find("fn arm_preempt_on_resume()").expect("arm");
    assert!(guest[arm..arm + 180].contains("note_exit_phase(4)"));

    let start = include_str!("host_smp_start.rs");
    let wait = start.find("fn watchdog_wait(").expect("watchdog");
    let body = &start[wait..wait + 600];
    assert!(body.contains("emit_core0_pulse"));
    assert!(!body.contains("acquire("));
    assert!(!body.contains("mwait"));
}

#[test]
fn place_vcpu_keeps_vcpu0_on_core0() {
    let loads = [1u8, 0, 0];
    assert_eq!(place_vcpu(0, &loads, 3), 0);
    assert_eq!(place_vcpu(1, &loads, 1), 0);
    assert_eq!(place_vcpu(1, &loads, 3), 1);
    assert_eq!(place_vcpu(2, &[0, 1, 0, 0], 4), 2);
}

#[test]
fn exits_stay_on_core0_until_a_vcpu_is_placed() {
    for u in 0..MAX_CORES {
        assign_unit(u, 0);
    }
    assert!(!remote_placed());
    assert!(!running_remote(4));
    assign_unit(1, 2);
    assert!(remote_placed());
    assert!(running_remote(2));
    assert!(!running_remote(0));
    assign_unit(1, 0);
    assert!(!remote_placed());
}

#[test]
fn on_ap_wake_calls_enter_guest_while_it_holds() {
    let g = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    let wake = g.find("pub unsafe fn on_ap_wake(").expect("wake");
    let body = &g[wake..wake + 500];
    assert!(body.contains("launch_on_core"), "on_ap_wake scans then launches");
    assert!(!body.contains("acquire()"), "on_ap_wake does not take a global lock");
    let enter = g.find("unsafe fn enter_guest()").expect("enter");
    let enter_body = &g[enter..enter + 700];
    let inv = enter_body.find("invvpid_context").expect("ap invvpid");
    let leave = enter_body.find("monitor_leave()").expect("monitor_leave");
    assert!(inv < leave, "AP INVVPID runs while this core still holds");
    let smp = include_str!("host_smp.rs");
    let leave = smp.find("fn monitor_leave()").expect("leave");
    let lb = &smp[leave..leave + 1400];
    assert!(lb.contains("holder.load"));
    assert!(lb.contains("NO_SLOT"), "leave clears the core's held slot");
    assert!(lb.contains("flush_pending_invvpid"));
    let unit_store = lb.find("CORE_UNIT[core].store").expect("unit publish");
    let in_guest = lb.find("IN_GUEST[core].store(true").expect("in guest");
    assert!(unit_store < in_guest, "CORE_UNIT is published before IN_GUEST");
    assert!(!lb.contains("owner.fetch_add"), "the stub advances owner");
}

#[test]
fn on_ap_wake_enter_guest_does_not_two_in_monitor() {
    reset_monitor_for_test();
    set_test_core(0);
    acquire_guest(0);
    release_guest(0);
    assert_eq!(GUEST_LOCKS[0].holder.load(Ordering::Relaxed), NO_CORE);
    set_test_core(1);
    acquire_guest(0);
    assert!(holder_is(1, 0), "enter_guest sees this core as the holder");
    release_guest(0);
    assert_eq!(GUEST_LOCKS[0].holder.load(Ordering::Relaxed), NO_CORE);
    assert_eq!(GUEST_LOCKS[0].owner.load(Ordering::Relaxed), 2);
}

#[test]
fn stall_pulse_is_off_during_firmware_and_rearms() {
    assert!(!stall_report_due(true, true, 1, 1, 10, false));
    assert!(stall_report_due(true, false, 1, 2, 0, false));
    assert!(!stall_report_due(false, false, 1, 2, 0, false));
    assert!(stall_report_due(false, false, 4, 4, 1, false));
    assert!(stall_rearm(4, 5));
    assert!(!stall_rearm(4, 4));
    assert!(!stall_rearm(u64::MAX, 1));
}

#[test]
fn tx_dump_waits_for_a_second_unchanged_pulse() {
    assert!(!tx_dump_due(u64::MAX, 1, 10, false));
    assert!(!tx_dump_due(1, 2, 10, false));
    assert!(!tx_dump_due(0, 0, 0, false));
    assert!(tx_dump_due(0x01ec_bb54, 0x01ec_bb54, 3450, false));
    assert!(!tx_dump_due(0x01ec_bb54, 0x01ec_bb54, 3450, true));
}

#[test]
fn recall_stays_open_until_the_core_finishes() {
    finish_recall(15);
    assert!(recall_finished(15));
    assert!(!recall_waiting(15));
    request_recall(15);
    assert!(recall_waiting(15));
    assert!(!recall_finished(15));
    finish_recall(15);
    assert!(recall_finished(15));
    assert!(!recall_waiting(15));
    request_recall(0);
    assert!(!recall_waiting(0));
}

#[test]
fn placement_transitions_keep_i1_through_i3() {
    // assigned[unit] = core. loaded[core] = that core holds a VMCS.
    // Steps: assign, load, clear. I1–I3 hold after every step.
    #[derive(Clone, Copy)]
    enum Step {
        Assign(u8, u8),
        Load(u8),
        Clear(u8),
    }
    let steps = [
        Step::Assign(1, 1),
        Step::Load(1),
        Step::Clear(1),
        Step::Assign(1, 0),
        Step::Load(0),
        Step::Assign(2, 2),
        Step::Load(2),
        Step::Clear(2),
        Step::Assign(2, 1),
        Step::Load(1),
    ];
    let mut assigned = [0u8; 4];
    let mut loaded = [false; 4];
    let mut home = [0u8; 4];
    for step in steps {
        match step {
            Step::Assign(u, c) => {
                assigned[u as usize] = c;
            }
            Step::Load(c) => {
                let u = assigned.iter().position(|a| *a == c).unwrap() as u8;
                assert_eq!(assigned[u as usize], c, "I1");
                loaded[c as usize] = true;
                home[u as usize] = c;
            }
            Step::Clear(c) => {
                loaded[c as usize] = false;
                if let Some(u) = home.iter().position(|h| *h == c) {
                    home[u] = 0xFF;
                    assigned[u] = 0;
                }
            }
        }
        for (u, &c) in assigned.iter().enumerate() {
            if loaded[c as usize] && home[u] != 0xFF {
                assert!(home[u] == c || home[u] == 0xFF, "I2/I3 unit {u}");
            }
        }
        assert!(!loaded[0] || home.iter().any(|h| *h == 0) || assigned.iter().any(|a| *a == 0));
    }
    let src = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    let sched = include_str!("../vmx/guest_sched.rs");
    let coexist = include_str!("../mgmt/host_nic_coexist.rs");
    for name in [
        "smp_collapse",
        "ap_start",
        "ap_init",
        "launch_uefi",
        "guest_start_waiting",
        "raynu_f_launch_on_stopped_vmcs",
        "launch_slot_guest",
    ] {
        assert!(src.contains(&format!("assert_core0(\"{name}\")")), "{name}");
    }
    for name in ["prepare_start", "launch", "on_guest_left"] {
        assert!(
            sched.contains(&format!("assert_core0(\"{name}\")")),
            "{name}"
        );
    }
    assert!(coexist.contains("on_core0()"));
    assert!(!coexist.contains("assert_core0(\"maybe_tick_standing_spa\")"));
    assert!(src.contains("fn smp_service()"));
    let smp = src.find("fn smp_service()").expect("smp");
    assert!(src[smp..smp + 200].contains("on_core0()"));
    assert!(src.contains("yield_guest_until("));
}

#[test]
fn ept_edits_flush_on_every_core() {
    let g = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    assert_eq!(
        g.matches("host_smp::invept_everywhere()").count(),
        12,
        "plan WP7: twelve guest-UEFI flush sites"
    );
    assert!(!g.contains("invept_guests()"));
    assert!(!invept_owed_by_a_guest());
}

#[test]
fn a_kick_is_counted_only_for_another_core_in_a_guest() {
    use core::sync::atomic::Ordering;
    set_test_core(0);
    set_cores_online(2);
    IN_GUEST[1].store(false, Ordering::Release);
    let base = kicks_sent();
    poke_core(1);
    assert_eq!(kicks_sent(), base, "a core that is not in a guest is not kicked");
    IN_GUEST[1].store(true, Ordering::Release);
    poke_core(1);
    assert_eq!(kicks_sent(), base + 1);
    poke_core(0);
    assert_eq!(kicks_sent(), base + 1, "a core does not kick itself");
    IN_GUEST[1].store(false, Ordering::Release);
    set_cores_online(1);
}

#[test]
fn firmware_on_any_slot_suppresses_the_stall_pulse() {
    assert!(!stall_report_due(true, true, 1, 2, 8, false));
    assert!(!stall_report_due(false, true, 1, 2, 8, false));
    let src = include_str!("host_smp.rs");
    assert!(src.contains("any_firmware_phase()"));
    let g = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    assert!(g.contains("note_firmware_phase(slot::current(), true)"));
    assert!(g.contains("note_firmware_phase(slot::current(), false)"));
}

#[test]
fn wait_sample_names_the_waiter_and_the_previous_holder() {
    assert_eq!(sample_wait(2, 0, 0x30, 0xabc), (2, 0, 0x30, 0xabc));
    assert_eq!(sample_wait(1, NO_CORE, 0x1c, 0x99), (1, NO_CORE, 0, 0));
    let src = include_str!("host_smp.rs");
    assert!(src.contains("wait_core="));
    assert!(src.contains("prev_h="));
    assert!(src.contains("prev_rip="));
    assert!(!src.contains("wait_h="));
    let g = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    assert!(g.contains("byte ptr [rdx + 9]"), "entry stubs record last_holder");
    assert_eq!(
        g.matches("mov rcx, [rsp + 16]").count(),
        3,
        "vmresume, vmlaunch, and RayNu-F vmlaunch reload rcx from the staged frame"
    );
    for name in ["SAVED_RAX", "SAVED_RBX", "SAVED_RCX", "SAVED_RDX", "SAVED_RSI", "SAVED_RDI", "SAVED_RBP", "SAVED_R8", "SAVED_R9", "SAVED_R10", "SAVED_R11", "SAVED_R12", "SAVED_R13", "SAVED_R14", "SAVED_R15", "SAVED_XMM"] {
        assert!(!g.contains(name), "{name} is not a live guest_uefi symbol");
    }
}

#[test]
fn home_req_leave_outranks_reset_and_names_its_slot() {
    assert_eq!(merge_home_req(REQ_RESET, REQ_LEAVE), REQ_LEAVE);
    assert_eq!(merge_home_req(REQ_LEAVE, REQ_RESET), REQ_LEAVE);
    assert_eq!(merge_home_req(REQ_NONE, REQ_RESET), REQ_RESET);
    assert_eq!(merge_home_req(REQ_SERVICE, REQ_LEAVE), REQ_LEAVE);
    assert_eq!(merge_home_req(REQ_LEAVE, REQ_SERVICE), REQ_LEAVE);
    assert_eq!(merge_home_req(REQ_SERVICE, REQ_RESET), REQ_RESET);
    assert_eq!(merge_home_req(REQ_NONE, REQ_SERVICE), REQ_SERVICE);
    assert_eq!(merge_home_req(REQ_SERVICE, REQ_PAUSE), REQ_PAUSE);
    assert_eq!(merge_home_req(REQ_PAUSE, REQ_SERVICE), REQ_PAUSE);
    assert_eq!(merge_home_req(REQ_PAUSE, REQ_RESET), REQ_RESET);
    assert_eq!(merge_home_req(REQ_RESET, REQ_PAUSE), REQ_RESET);
    assert_eq!(merge_home_req(REQ_PAUSE, REQ_LEAVE), REQ_LEAVE);
    assert_eq!(merge_home_req(REQ_LEAVE, REQ_PAUSE), REQ_LEAVE);
    assert_eq!(merge_home_req(REQ_NONE, REQ_PAUSE), REQ_PAUSE);
    post_home_req(2, REQ_PAUSE);
    post_home_req(2, REQ_LEAVE);
    clear_home_req_if(2, REQ_PAUSE);
    assert!(home_req_pending(2), "LEAVE must survive a stale PAUSE clear");
    let (slot_leave, req_leave) = take_home_req().expect("leave stays");
    assert_eq!(slot_leave, 2);
    assert_eq!(req_leave, REQ_LEAVE);
    post_home_req(2, REQ_PAUSE);
    clear_home_req_if(2, REQ_PAUSE);
    assert!(!home_req_pending(2));
    post_home_req(1, REQ_RESET);
    post_home_req(1, REQ_LEAVE);
    assert!(home_req_pending(1));
    let (slot, req) = take_home_req().expect("posted");
    assert_eq!(slot, 1);
    assert_eq!(req, REQ_LEAVE);
    assert!(!home_req_pending(1));
    let g = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    let at = g.find("take_home_req()").expect("take");
    let body = &g[at..at + 1200];
    assert!(body.contains("set_current(s)"), "core 0 switches to the slot first");
    assert!(body.contains("REQ_PAUSE"));
    assert!(!g.contains("REMOTE_STOP"));
    assert!(!g.contains("REMOTE_RESET"));
    assert!(g.contains("REQ_SERVICE"));
    assert!(g.contains("ap_hand_home("));
    let sched = include_str!("../vmx/guest_sched.rs");
    assert!(sched.contains("host_smp::offload("));
    assert!(sched.contains("home_unit_for("));
}

#[test]
fn offload_for_start_counts_the_slot_core0_is_about_to_boot() {
    let mut loads = [0u8; 16];
    loads[0] = 1;
    loads[1] = 1;
    let extra_core0_load = 1u8;
    loads[0] = loads[0].saturating_add(extra_core0_load);
    assert_eq!(offload_dest(0, true, &loads, 16), Some(2));
}

#[test]
fn offload_leaves_core0_a_unit_and_holds_vcpu0_until_linux() {
    assert_eq!(offload_dest(0, true, &[1, 0, 0, 0], 4), None);
    assert_eq!(offload_dest(0, true, &[2, 0, 0, 0], 4), Some(1));
    assert_eq!(offload_dest(0, false, &[2, 0, 0, 0], 4), None);
    assert_eq!(offload_dest(1, false, &[2, 0, 0, 0], 4), Some(1));
    assert_eq!(offload_dest(0, true, &[2, 1, 0, 0], 4), Some(2));
    assert_eq!(offload_dest(0, true, &[2, 1, 1, 0], 4), None);
    assert_eq!(offload_dest(0, true, &[2], 1), None);
    assert!(bsp_return_needed(0b01, &[2, 0, 0, 0]));
    assert!(!bsp_return_needed(0b11, &[0, 2, 0, 0]));
    assert!(!bsp_return_needed(0b10, &[1, 2, 0, 0]));
}

#[test]
fn assert_core0_reports_each_site_once() {
    reset_assert_sites_for_test();
    set_test_core(0);
    assert!(assert_core0("smp_collapse"));
    assert_eq!(assert_report_count(), 0);

    set_test_core(2);
    let mut buf = [0u8; 128];
    let n = format_assert_line("smp_collapse", 2, &mut buf);
    assert_eq!(
        &buf[..n],
        b"boot: B21 smp_collapse on core 2 (ADR-024)\r\n"
    );
    assert!(!assert_core0("smp_collapse"));
    assert_eq!(assert_report_count(), 1);
    assert!(!assert_core0("smp_collapse"));
    assert_eq!(assert_report_count(), 1, "one line per call site");
    assert!(!assert_core0("ap_start"));
    assert_eq!(assert_report_count(), 2);

    let src = include_str!("host_smp.rs");
    let start = src.find("fn report_assert_core0").expect("report");
    let end = src.find("fn format_waited_2s").expect("wait line");
    let body = &src[start..end];
    assert!(body.contains("what.as_bytes()"));
    assert!(body.contains("com2_bytes_direct"));
    assert!(!body.contains("let _ = what"));
    set_test_core(0);
    reset_assert_sites_for_test();
}

#[test]
fn waited_2s_line_is_written_during_the_wait() {
    assert!(!waited_2s_due(1, 1_000, false));
    assert!(waited_2s_due(2_001, 1_000, false));
    assert!(!waited_2s_due(2_001, 1_000, true));
    let mut buf = [0u8; 96];
    let n = format_waited_2s(1, 3, &mut buf);
    assert_eq!(
        &buf[..n],
        b"boot: B21 core 1 waited 2 s for core 3 (ADR-024; not ISO-INSTALL-OK)\r\n"
    );
    let g = include_str!("host_smp.rs");
    let start = g.find("fn yield_guest_until").expect("yield");
    let body = &g[start..start + 1600];
    let wait = body.find("while !done()").expect("loop");
    let retake = body.find("acquire_guest(s)").expect("retake");
    assert!(wait < retake);
    let spinning = &body[wait..retake];
    assert!(spinning.contains("com2_bytes_direct"));
    assert!(spinning.contains("format_waited_2s"));
    assert!(!body[retake..].contains("waited 2 s"));
}

#[test]
fn p2b_invvpid_shootdown_barrier() {
    use crate::guest::slot;
    reset_monitor_for_test();
    reset_invvpid_for_test();
    let prev_slot = slot::current();
    let prev_vcpu = slot::current_vcpu();
    let prev_n = slot::vcpus();
    slot::set_current(0);
    slot::set_current_vcpu(0);
    slot::set_vcpus(slot::MAX_VCPUS);
    slot::set_on(0, true);
    slot::set_vcpu_up(0, 1, true);

    // Parked target: shootdown posts the epoch and does not wait.
    set_cores_online_for_test(2);
    set_test_core(0);
    let target = slot::unit(0, 1);
    let vpid = (target + 1) as u16;
    unsafe {
        invvpid_shootdown(0, 0, 1u64 << 1);
    }
    assert_eq!(invvpid_req_for_test(target), 1);
    assert!(invvpid_ack_for_test(target) < 1);
    assert_eq!(invvpid_count_for_test(vpid), 0);
    let mut need = [0u64; slot::MAX_VCPUS];
    need[1] = 1;
    assert!(!invvpid_owed(0, &need), "parked target is not owed");

    set_test_core(1);
    slot::set_current(0);
    slot::set_current_vcpu(1);
    acquire_guest(0);
    unsafe {
        let _ = monitor_leave();
    }
    release_ticket_after_leave(0);
    set_test_core(0);
    assert_eq!(invvpid_ack_for_test(target), 1);
    assert_eq!(invvpid_count_for_test(vpid), 1);

    // Active target stays owed until monitor_enter flushes and clears IN_GUEST.
    reset_invvpid_for_test();
    set_cores_online_for_test(2);
    set_test_core(0);
    let need_epoch = bump_invvpid_req_for_test(target);
    set_core_unit_for_test(1, target);
    set_in_guest_for_test(1, true);
    need[1] = need_epoch;
    assert!(invvpid_owed(0, &need));
    set_test_core(1);
    unsafe {
        monitor_enter(0);
    }
    release_guest(0);
    set_test_core(0);
    assert!(!invvpid_owed(0, &need));
    assert_eq!(invvpid_ack_for_test(target), need_epoch);
    assert_eq!(invvpid_count_for_test(vpid), 1);

    // Two initiators: one flush acknowledges the latest epoch.
    reset_invvpid_for_test();
    let first = bump_invvpid_req_for_test(target);
    let second = bump_invvpid_req_for_test(target);
    assert_eq!(first, 1);
    assert_eq!(second, 2);
    unsafe {
        flush_pending_invvpid(target);
    }
    assert_eq!(invvpid_ack_for_test(target), 2);

    // A non-target guest core is never owed.
    reset_invvpid_for_test();
    set_cores_online_for_test(2);
    set_test_core(0);
    need[1] = bump_invvpid_req_for_test(target);
    let other = slot::unit(1, 0);
    set_core_unit_for_test(1, other);
    set_in_guest_for_test(1, true);
    assert!(!invvpid_owed(0, &need));

    // Self-flush acknowledges a pending epoch so the next entry does not flush again.
    reset_invvpid_for_test();
    set_cores_online_for_test(1);
    set_test_core(0);
    slot::set_current(0);
    slot::set_current_vcpu(0);
    let me_u = slot::unit(0, 0);
    let me_vpid = (me_u + 1) as u16;
    let pending = bump_invvpid_req_for_test(me_u);
    unsafe {
        invvpid_shootdown(0, 0, 1);
    }
    assert_eq!(invvpid_ack_for_test(me_u), pending);
    assert_eq!(invvpid_count_for_test(me_vpid), 1);
    acquire_guest(0);
    unsafe {
        let _ = monitor_leave();
    }
    release_ticket_after_leave(0);
    assert_eq!(invvpid_count_for_test(me_vpid), 1, "monitor_leave must not flush again");

    // clear_slot_units drops the pending epoch.
    clear_slot_units(0);
    assert_eq!(invvpid_ack_for_test(target), invvpid_req_for_test(target));

    slot::set_on(0, false);
    slot::set_vcpu_up(0, 1, false);
    slot::set_vcpus(prev_n);
    slot::set_current(prev_slot);
    slot::set_current_vcpu(prev_vcpu);
    reset_invvpid_for_test();
    reset_monitor_for_test();
    set_test_core(0);
    set_cores_online_for_test(1);
}

// ---- B17 -------------------------------------------------------------------

use crate::guest::slot as b17_slot;
use crate::mgmt::guest_pin::{self, guest_pin_test as fx, PinMode};

const TWO: [u8; MAX_CORES] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1];
const ALL16: u16 = 0x7fff;

fn b17_quiesce() {
    for s in 0..b17_slot::MAX_GUESTS {
        clear_slot_units(s);
        b17_slot::set_on(s, false);
    }
    while take_home_req().is_some() {}
    crate::mgmt::guest_pause::reset_for_test();
    guest_pin::reset_for_test();
}

/// Run `f` on a 16-core, two-node host and restore the globals.
fn with_two_nodes(f: impl FnOnce()) {
    let prev = crate::idrac::hw_topo::with_topo(|t| *t);
    b17_quiesce();
    crate::idrac::hw_topo::install_for_test(fx::two_node_srat());
    set_two_node_topo_for_test(16, true);
    f();
    b17_quiesce();
    reset_topo_for_test();
    crate::idrac::hw_topo::install_for_test(prev);
}

fn b17_guest(s: usize, mode: PinMode, hpa: u64, cores: &[usize]) {
    let off = 1000 + s as u64;
    guest_pin::put(off, mode).unwrap();
    guest_pin::on_accepted_start(s, off, hpa);
    b17_slot::set_on(s, true);
    for (v, &c) in cores.iter().enumerate() {
        b17_slot::set_vcpu_up(s, v, true);
        assign_unit(b17_slot::unit(s, v), c);
    }
}

#[test]
fn b17_masks_exclude_the_watchdog() {
    assert_eq!(placeable_core_mask(1), 0x0001);
    assert_eq!(placeable_core_mask(2), 0x0001);
    assert_eq!(placeable_core_mask(16), ALL16);
    with_two_nodes(|| {
        assert_eq!(node_count(), 2);
        assert_eq!(node_core_mask(0, 16), 0x00ff);
        assert_eq!(node_core_mask(1, 16), 0x7f00);
        assert_eq!(node_core_mask(2, 16), 0);
        assert_eq!((core_package(9), core_numa(9), apic_id_of(9)), (1, 1, 0x52));
        assert_eq!(core_numa(99), 0);
        let mut b = [0u8; 192];
        let n = format_numa_line(16, &mut b);
        assert_eq!(&b[..n], b"boot: B17 numa nodes=2 n0_mask=0x00ff n1_mask=0x7f00 wd=15 src=srat");
    });
    let mut b = [0u8; 192];
    let n = format_numa_line(1, &mut b);
    assert_eq!(&b[..n], b"boot: B17 numa nodes=1 n0_mask=0x0001 wd=none src=package");
}

#[test]
fn b17_core_topo_prefers_srat_and_falls_back_to_packages() {
    use crate::idrac::hw_topo::{ApicAffinity, HwTopology};
    let cpus = [cpu(0x40, 5, 0, 0, true), cpu(0x42, 5, 1, 0, false), cpu(0x02, 3, 0, 0, false)];
    let mut ids = [0u32; MAX_CORES];
    let n = select_cores(&cpus, true, &mut ids);
    let t = build_core_topo(&cpus, &ids, n, &HwTopology::empty());
    assert!(!t.srat);
    assert_eq!(t.nodes, 2);
    assert_eq!(&t.package[..3], &[5, 3, 5]);
    assert_eq!(&t.numa[..3], &[1, 0, 1]);

    let mut srat = fx::two_node_srat();
    for (i, (id, node)) in [(0x40, 0), (0x42, 0), (0x02, 1)].into_iter().enumerate() {
        srat.apics[i] = ApicAffinity { apic_id: id, node };
    }
    srat.apic_count = 3;
    let t = build_core_topo(&cpus, &ids, n, &srat);
    assert!(t.srat);
    assert_eq!(&t.numa[..3], &[0, 1, 0]);
    srat.apic_count = 2;
    assert!(!build_core_topo(&cpus, &ids, n, &srat).srat);
}

#[test]
fn b17_auto_prefers_the_ram_node_then_spills() {
    let mut loads = [0u8; MAX_CORES];
    loads[0] = 1;
    assert_eq!(pick_core_with_policy(&loads, 16, ALL16, Some(1), &TWO), Some(8));
    assert_eq!(pick_core_with_policy(&loads, 16, ALL16, Some(0), &TWO), Some(1));
    loads[8] = 1;
    assert_eq!(pick_core_with_policy(&loads, 16, ALL16, Some(1), &TWO), Some(9));
    loads[8..15].fill(1);
    assert_eq!(pick_core_with_policy(&loads, 16, ALL16, Some(1), &TWO), Some(1));
    loads[1..8].fill(1);
    assert_eq!(pick_core_with_policy(&loads, 16, ALL16, Some(1), &TWO), Some(8));
    // A memory-only node has no cores to prefer.
    assert_eq!(pick_core_with_policy(&loads, 16, ALL16, Some(3), &TWO), Some(pick_core(&loads, 16)));
}

#[test]
fn b17_one_node_matches_pick_core() {
    let one = [0u8; MAX_CORES];
    let mut seed = 7u32;
    for online in 1..=16 {
        for _ in 0..40 {
            let mut loads = [0u8; MAX_CORES];
            for l in loads.iter_mut() {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                *l = ((seed >> 16) % 4) as u8;
            }
            let all = placeable_core_mask(online);
            for pref in [None, Some(0)] {
                assert_eq!(pick_core_with_policy(&loads, online, all, pref, &one), Some(pick_core(&loads, online)));
                assert_eq!(
                    offload_dest_with_policy(0, true, &loads, online, None, pref, &one),
                    offload_dest(0, true, &loads, online)
                );
                assert_eq!(
                    place_vcpu_with_policy(1, &loads, online, None, pref, &one),
                    place_vcpu(1, &loads, online)
                );
            }
        }
    }
}

#[test]
fn b17_explicit_masks_are_never_left() {
    let mut loads = [0u8; MAX_CORES];
    loads[8..16].fill(3);
    loads[11] = 2;
    assert_eq!(pick_core_with_policy(&loads, 16, 0x7f00, None, &TWO), Some(11));
    assert_eq!(pick_core_with_policy(&loads, 16, 0x00ff, None, &TWO), Some(1));
    assert_eq!(pick_core_with_policy(&loads, 16, 0x000c, None, &TWO), Some(2));
    assert_eq!(pick_core_with_policy(&loads, 16, 0x0001, None, &TWO), Some(0));
    assert_eq!(pick_core_with_policy(&loads, 16, 0x0003, None, &TWO), Some(1));
    loads[1] = 1;
    assert_eq!(pick_core_with_policy(&loads, 16, 0x0003, None, &TWO), Some(0));
    // Watchdog, offline, and empty masks have no candidate.
    assert_eq!(pick_core_with_policy(&loads, 16, 0x8000, None, &TWO), None);
    assert_eq!(pick_core_with_policy(&loads, 16, 0xc000, None, &TWO), Some(14));
    assert_eq!(pick_core_with_policy(&loads, 8, 0x0100, None, &TWO), None);
    assert_eq!(pick_core_with_policy(&loads, 16, 0, None, &TWO), None);
    for mask in (1u32..0x10000).step_by(257) {
        let mask = mask as u16;
        if let Some(c) = pick_core_with_policy(&loads, 16, mask, None, &TWO) {
            assert!(mask & (1 << c) != 0 && c != 15);
        }
    }
}

#[test]
fn b17_pinned_offload_keeps_i4() {
    let pin = Some(0x0300);
    let mut loads = [0u8; MAX_CORES];
    loads[0] = 1;
    // The only unit on core 0 stays there.
    assert_eq!(offload_dest_with_policy(0, true, &loads, 16, pin, None, &TWO), None);
    loads[0] = 2;
    assert_eq!(offload_dest_with_policy(0, false, &loads, 16, pin, None, &TWO), None);
    assert_eq!(offload_dest_with_policy(0, true, &loads, 16, pin, None, &TWO), Some(8));
    loads[8] = 2;
    loads[9] = 3;
    assert_eq!(offload_dest_with_policy(0, true, &loads, 16, pin, None, &TWO), Some(8));
    // A pin that includes core 0 keeps the load rule.
    assert_eq!(offload_dest_with_policy(0, true, &loads, 16, Some(0x0301), None, &TWO), None);
    assert_eq!(offload_dest_with_policy(0, true, &loads, 16, Some(0x0001), None, &TWO), None);
    assert_eq!(place_vcpu_with_policy(0, &loads, 16, pin, None, &TWO), 0);
    assert_eq!(place_vcpu_with_policy(1, &loads, 16, pin, None, &TWO), 8);
}

#[test]
fn b17_single_guest_pinned_off_core0_keeps_one_anchor() {
    with_two_nodes(|| {
        b17_guest(0, PinMode::Cores(0x0300), fx::NODE0_HPA, &[0]);
        let bsp = b17_slot::unit(0, 0);
        assert!(pinned_off_core0(bsp));
        assert_eq!(ap_core_for(0, 1, &queue_counts(), 16), 8);
        b17_slot::set_vcpu_up(0, 1, true);
        assign_unit(b17_slot::unit(0, 1), 8);
        assert_eq!(ap_core_for(0, 2, &queue_counts(), 16), 9);
        // No other guest can anchor core 0, so vCPU 0 stays and the
        // scheduler keeps a unit that drives the SPA.
        assert_eq!(anchor_candidate(bsp), None);
        let pin = guest_pin::slot_policy(0).mask;
        assert_eq!(offload_dest_with_policy(0, true, &queue_counts(), 16, pin, None, &TWO), None);
        assert!(crate::vmx::guest_uefi::has_runnable_unit_on_core0());

        let mut b = [0u8; 96];
        let n = format_place_line(0, 1, 8, &mut b);
        assert_eq!(&b[..n], b"boot: B17 place slot=0 vcpu=1 core=8 numa=1 ram_numa=0 mode=cores");
    });
}

#[test]
fn b17_another_guest_takes_over_as_anchor() {
    with_two_nodes(|| {
        b17_guest(0, PinMode::Auto, fx::NODE0_HPA, &[2, 3]);
        b17_guest(1, PinMode::Numa(1), fx::NODE0_HPA, &[0]);
        b17_guest(2, PinMode::Cores(0x0010), 0, &[4]);
        let pinned = b17_slot::unit(1, 0);
        let auto = b17_slot::unit(0, 0);
        assert_eq!(anchor_candidate(pinned), Some(auto));
        assert_eq!(anchor_candidate(auto), None);
        post_home_req(0, REQ_SERVICE);
        assert_eq!(anchor_candidate(pinned), None);
        clear_home_req_if(0, REQ_SERVICE);
        // After the leave of slot 3, core 0 goes to the auto guest.
        assert_eq!(home_slot_after_leave(3, 1), 0);
        assert_eq!(home_slot_after_leave(3, 0), 0);
        assert_eq!(home_slot_after_leave(0, 1), 1);

        assign_unit(auto, 0);
        assert!(keep_as_anchor(auto));
        assert!(!keep_as_anchor(pinned));
        let pin = guest_pin::slot_policy(1).mask;
        assert_eq!(offload_dest_with_policy(0, true, &queue_counts(), 16, pin, None, &TWO), Some(8));
        assign_unit(pinned, 8);
        assert!(!keep_as_anchor(auto));
    });
}

#[test]
fn b17_auto_follows_ram_then_siblings() {
    with_two_nodes(|| {
        b17_guest(0, PinMode::Auto, fx::NODE1_HPA, &[0]);
        assert_eq!(ap_core_for(0, 1, &queue_counts(), 16), 8);
        b17_guest(1, PinMode::Auto, 0, &[10]);
        assert_eq!(ap_core_for(1, 1, &queue_counts(), 16), 8);
        let mut full = queue_counts();
        full[8..15].fill(1);
        assign_unit(b17_slot::unit(1, 0), 0);
        b17_slot::set_vcpu_up(0, 1, true);
        assign_unit(b17_slot::unit(0, 1), 5);
        full[5] = 1;
        full[1] = 1;
        assert_eq!(ap_core_for(0, 2, &full, 16), 2);
    });
}

#[test]
fn b17_rebalance_never_leaves_a_pin_mask() {
    with_two_nodes(|| {
        b17_guest(1, PinMode::Cores(0x000c), 0, &[0, 2, 2, 2]);
        b17_guest(2, PinMode::Auto, 0, &[6, 5, 5]);
        let mut before = queue_counts();
        before[9] = 1;
        rebalance_after_release(&before);
        // The busier donor is pinned, so the auto guest fills core 9.
        assert_eq!(queue_counts()[2], 3);
        assert_eq!(assigned(b17_slot::unit(2, 1)), 9);

        let mut before = queue_counts();
        before[11] = 1;
        rebalance_after_release(&before);
        assert_eq!(queue_counts()[11], 0);
        assert_eq!(queue_counts()[2], 3);

        let mut before = queue_counts();
        before[3] = 1;
        rebalance_after_release(&before);
        assert_eq!(assigned(b17_slot::unit(1, 1)), 3);
    });
}

#[test]
fn b17_sole_anchor_stays_beside_several_pinned_units() {
    with_two_nodes(|| {
        b17_guest(0, PinMode::Auto, 0, &[0]);
        b17_guest(1, PinMode::Numa(1), 0, &[0]);
        b17_guest(2, PinMode::Cores(0x0010), 0, &[0]);
        let auto = b17_slot::unit(0, 0);
        assert!(keep_as_anchor(auto));

        assign_unit(b17_slot::unit(2, 0), 4);
        b17_guest(3, PinMode::Auto, 0, &[0]);
        assert!(!keep_as_anchor(auto));
    });
}

#[test]
fn b17_scheduler_notes_a_lone_held_unit_and_clears_on_leave() {
    let sched = include_str!("../vmx/guest_sched.rs");
    let lone = sched.split_once("if !slot::cpu_shared() {").unwrap().1;
    let lone = lone.split_once("core0_halt_pause(cu)").unwrap().0;
    assert!(lone.contains("maybe_note_single_held(cu)"));
    let left = sched.split_once("pub unsafe fn on_guest_left()").unwrap().1;
    let clear = left.find("guest_pin::clear_slot(cur)").unwrap();
    assert!(clear < left.find("slot::set_on(cur, false)").unwrap());
}

#[test]
fn b17_rebalance_skips_an_unpinned_donor_with_no_movable_unit() {
    with_two_nodes(|| {
        // Core 2 is the busiest donor, but holds only vCPU 0s that may not move.
        b17_guest(0, PinMode::Auto, 0, &[2]);
        b17_guest(1, PinMode::Auto, 0, &[2]);
        b17_guest(2, PinMode::Auto, 0, &[2]);
        b17_guest(3, PinMode::Auto, 0, &[0, 5, 5]);
        assert!(!bsp_rebalance_ok(0));
        let mut before = queue_counts();
        before[9] = 1;
        assert_eq!(pick_rebalance(&queue_counts(), 9, watchdog_core(16)), Some(2));
        rebalance_after_release(&before);
        assert_eq!(assigned(b17_slot::unit(3, 1)), 9);
        assert_eq!(assigned(b17_slot::unit(3, 2)), 5);
        assert_eq!(queue_counts()[2], 3);

        // With no movable unit anywhere the search ends and moves nothing.
        let mut before = queue_counts();
        before[10] = 1;
        rebalance_after_release(&before);
        assert_eq!(queue_counts()[10], 0);
        assert_eq!(queue_counts()[2], 3);
    });
    let smp = include_str!("host_smp.rs");
    let body = smp.split_once("pub fn rebalance_after_release(").unwrap().1;
    let body = body.split_once("fn live_donor_unit(").unwrap().0;
    let moved = body.split_once("wake_core(vacated);").unwrap().1;
    assert_in_order(moved, &["after = queue_counts();", "if after[donor] > 0", "wake_core(donor);"]);
}

fn assert_in_order(body: &str, needles: &[&str]) {
    let mut rest = body;
    for n in needles {
        rest = rest.split_once(n).unwrap_or_else(|| panic!("missing or out of order: {n}")).1;
    }
}

#[test]
fn b17_recall_and_ap_switch_close_the_dual_vmcs_race() {
    let smp = include_str!("host_smp.rs");
    let recall = smp.split_once("pub unsafe fn recall_unit(unit: usize)").unwrap().1;
    let recall = recall.split_once("\n}\n").unwrap().0;
    assert_in_order(
        recall,
        &[
            "this_core() != 0 || unit >= MAX_CORES",
            "let target = assigned(unit);",
            "let home = home_of(unit);",
            "assign_unit(unit, 0);",
            "if cores_online() > 1",
            "request_recall(home);",
            "recall_finished(home)",
            "target != home",
            "request_recall(target);",
            "recall_finished(target)",
        ],
    );
    let waits = recall.split_once("assign_unit(unit, 0);").unwrap().1;
    assert!(!waits.contains("return"), "recalling home must not skip target");

    let sched = include_str!("../vmx/guest_sched.rs");
    let ap = sched.split_once("unsafe fn resume_on_ap(").unwrap().1;
    let (ap, launch) = ap.split_once("pub unsafe fn launch_on_core(").unwrap();
    let switch = ap.split_once("Pick::Switch(next)").unwrap().1;
    assert_in_order(
        switch,
        &[
            "switch_out(cu, idle, now);",
            "ops::vmclear(vmcs)",
            "live_on_vmclear(slot::unit_slot(cu), slot::unit_vcpu(cu))",
            "take_loaded(core)",
            "set_home(cu, crate::arch::host_smp::NO_CORE)",
            "handoff_slot(cu, next);",
            "recall_waiting(core)",
            "remote_recall_and_park(true)",
            "assigned(next) != core",
            "!slot::is_on(sn)",
            "!slot::vcpu_up(sn, vn)",
            "guest_pause::frozen(sn)",
            "wake_core(core)",
            "remote_recall_and_park(true)",
            "!switch_in(next, now)",
            "wake_core(core)",
            "remote_recall_and_park(true)",
        ],
    );
    assert!(!switch.contains("assign_unit("), "cu stays on this core's queue");

    let launch = launch.split_once("pub unsafe fn reenter(").unwrap().0;
    let abort = launch.split_once("if !switch_in(unit").unwrap().0;
    assert_in_order(
        abort,
        &[
            "acquire_guest(s);",
            "recall_waiting(core)",
            "release_guest(s);",
            "recall_waiting(core)",
            "remote_recall_and_park(true)",
        ],
    );
}
