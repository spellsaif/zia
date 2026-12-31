use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use zia_core::{
    create_deferred, spawn_write_file, Ctx, MemoryBudget, MemoryGovernor, PressureLevel, Runtime,
    Value,
};

#[test]
fn pressure_level_transitions_normal_elevated_critical() {
    let gov = MemoryGovernor::new(MemoryBudget {
        soft_limit_bytes: 1000,
        hard_limit_bytes: 2000,
        base_cache_bytes: 500,
        ..MemoryBudget::default()
    });

    assert_eq!(gov.pressure_for_bytes(0), PressureLevel::Normal);
    assert_eq!(gov.pressure_for_bytes(999), PressureLevel::Normal);
    assert_eq!(gov.pressure_for_bytes(1000), PressureLevel::Elevated);
    assert_eq!(gov.pressure_for_bytes(1999), PressureLevel::Elevated);
    assert_eq!(gov.pressure_for_bytes(2000), PressureLevel::Critical);
    assert_eq!(gov.pressure_for_bytes(5000), PressureLevel::Critical);
}

#[test]
fn cache_budget_scales_down_under_pressure() {
    let gov = MemoryGovernor::new(MemoryBudget {
        soft_limit_bytes: 1000,
        hard_limit_bytes: 2000,
        base_cache_bytes: 1024,
        ..MemoryBudget::default()
    });

    assert_eq!(gov.cache_budget_for(PressureLevel::Normal), 1024);
    assert_eq!(gov.cache_budget_for(PressureLevel::Elevated), 512);
    assert_eq!(gov.cache_budget_for(PressureLevel::Critical), 0);
}

#[test]
fn io_buffer_accounting_adds_and_saturates_on_release() {
    let mut gov = MemoryGovernor::default();
    assert_eq!(gov.io_buffer_bytes(), 0);
    gov.track_io_alloc(4096);
    gov.track_io_alloc(2048);
    assert_eq!(gov.io_buffer_bytes(), 6144);
    gov.release_io_alloc(4096);
    assert_eq!(gov.io_buffer_bytes(), 2048);
    gov.release_io_alloc(99999);
    assert_eq!(gov.io_buffer_bytes(), 0);
}

#[test]
fn memory_snapshot_reports_live_objects_and_array_buffers() {
    let mut rt = Runtime::new();
    let before = rt.memory_snapshot();
    assert!(before.live_objects > 0);
    assert_eq!(before.pressure, PressureLevel::Normal);

    rt.eval_script("globalThis.__bigBuf = new Uint8Array(65536);")
        .expect("alloc should succeed");
    let after = rt.memory_snapshot();
    assert!(
        after.array_buffer_bytes >= before.array_buffer_bytes + 65536,
        "expected >= 64 KiB increase, before={} after={}",
        before.array_buffer_bytes,
        after.array_buffer_bytes
    );
    assert_eq!(after.total_tracked_bytes, after.array_buffer_bytes);
}

#[test]
fn governor_triggers_reclaim_when_pressure_exceeds_soft_limit() {
    let mut rt = Runtime::new();
    rt.set_memory_budget(MemoryBudget {
        soft_limit_bytes: 16 * 1024,
        hard_limit_bytes: 32 * 1024,
        base_cache_bytes: 8 * 1024,
        ..MemoryBudget::default()
    });
    rt.eval_script("globalThis.__buf = new Uint8Array(40960);")
        .expect("alloc should succeed");

    let snap = rt.evaluate_memory_pressure();
    assert_eq!(snap.pressure, PressureLevel::Critical);
    assert_eq!(snap.cache_budget_bytes, 0);
    assert_eq!(snap.reclaim_runs, 1);
}

#[test]
fn runtime_write_file_tracks_and_releases_io_buffer_bytes() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("zia-mem-io-{}-{nanos}", std::process::id()));
    let path_for_js = format!("{:?}", path.to_string_lossy());

    let mut rt = Runtime::new();
    rt.define_global("__writeSized", 1, |ctx: &mut Ctx, _this, args| {
        let p = ctx.coerce_string(args.first().unwrap_or(&Value::Undefined))?;
        let data = vec![42u8; 32768];
        let (id, promise) = create_deferred(ctx)?;
        spawn_write_file(ctx, id, p.as_ref().into(), data);
        Ok(promise)
    });

    rt.eval_script(&format!(r#"await __writeSized({path_for_js});"#).replace("await ", ""))
        .expect("write should succeed");
    let _ = fs::remove_file(&path);

    let snap = rt.memory_snapshot();
    assert_eq!(
        snap.io_buffer_bytes, 0,
        "in-flight write buffer accounting must return to 0 after completion"
    );
}

#[test]
fn governor_resets_object_baseline_after_gc_to_avoid_thrashing() {
    let mut rt = Runtime::new();
    rt.set_memory_budget(MemoryBudget {
        object_growth_gc_threshold: 500,
        ..MemoryBudget::default()
    });
    // First evaluation initializes the baseline without collecting.
    let init = rt.evaluate_memory_pressure();
    assert_eq!(init.reclaim_runs, 0);

    // Retain 1,000 live objects globally so GC cannot free them.
    rt.eval_script("globalThis.__retained = Array.from({ length: 1000 }, (_, i) => ({ i }));")
        .expect("retain script must succeed");

    let first_gc = rt.evaluate_memory_pressure();
    assert_eq!(first_gc.reclaim_runs, 1);

    // Immediately re-evaluating without new growth must NOT trigger another GC scan.
    let second_eval = rt.evaluate_memory_pressure();
    assert_eq!(second_eval.reclaim_runs, 1);
}

#[test]
fn native_io_bytes_do_not_trigger_js_cycle_gc() {
    let mut rt = Runtime::new();
    rt.set_memory_budget(MemoryBudget {
        soft_limit_bytes: 16 * 1024,
        hard_limit_bytes: 32 * 1024,
        base_cache_bytes: 8 * 1024,
        object_growth_gc_threshold: 0,
    });
    rt.define_global("queueLargeFetch", 0, |ctx: &mut Ctx, _this, _args| {
        let (id, promise) = create_deferred(ctx)?;
        zia_core::spawn_fetch_http(
            ctx,
            id,
            "127.0.0.1:1",
            "POST".to_string(),
            "/".to_string(),
            "127.0.0.1:1".to_string(),
            Vec::new(),
            vec![0; 64 * 1024],
            None,
        );
        zia_core::cancel_fetch(ctx, id);
        Ok(promise)
    });
    rt.eval_bootstrap("queueLargeFetch().catch(() => {});")
        .expect("queue fetch");
    let snap = rt.evaluate_memory_pressure();
    assert_eq!(snap.io_buffer_bytes, 64 * 1024);
    assert_eq!(snap.pressure, PressureLevel::Critical);
    assert_eq!(snap.reclaim_runs, 0);
    // Drain the cancelled fetch and confirm native accounting returns to zero.
    rt.eval_script("0").expect("drain");
    assert_eq!(rt.memory_snapshot().io_buffer_bytes, 0);
}

#[test]
fn governor_backs_off_gc_when_live_array_buffers_cannot_be_reclaimed() {
    let mut rt = Runtime::new();
    rt.set_memory_budget(MemoryBudget {
        soft_limit_bytes: 16 * 1024,
        hard_limit_bytes: 32 * 1024,
        base_cache_bytes: 8 * 1024,
        object_growth_gc_threshold: 0,
    });
    rt.eval_script("globalThis.__live = new Uint8Array(40960);")
        .expect("alloc should succeed");

    let first = rt.evaluate_memory_pressure();
    assert_eq!(first.reclaim_runs, 1);
    let second = rt.evaluate_memory_pressure();
    assert_eq!(second.reclaim_runs, 1);
}
