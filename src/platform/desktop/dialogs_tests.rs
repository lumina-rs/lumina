use std::cell::{Cell, RefCell};
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::*;
use crate::api::{
    BoxFuture, Effect, Signal, drain_async_tasks, pending_applier_count, set_task_spawner,
    set_task_waker, spawn_ui_task,
};

struct SpawnerGuard;

impl Drop for SpawnerGuard {
    fn drop(&mut self) {
        set_task_spawner(None);
        set_task_waker(None);
        let _ = drain_async_tasks();
    }
}

fn assert_send_sync<T: Send + Sync + Clone + std::fmt::Debug>() {}

fn assert_send_static_future<O, F: Future<Output = O> + Send + 'static>(_f: F) {}

// FileFilter tests

#[test]
fn test_file_filter_new() {
    let filter = FileFilter::new("Rust", &["rs"]);
    assert_eq!(filter.name, "Rust");
    assert_eq!(filter.extensions, &["rs"]);
}

#[test]
fn test_file_filter_image() {
    let filter = FileFilter::IMAGE;
    assert!(filter.extensions.contains(&"png"));
    assert!(filter.extensions.contains(&"jpg"));
    assert!(filter.extensions.contains(&"jpeg"));
}

#[test]
fn test_file_filter_audio() {
    let filter = FileFilter::AUDIO;
    assert!(filter.extensions.contains(&"mp3"));
    assert!(filter.extensions.contains(&"wav"));
}

#[test]
fn test_file_filter_video() {
    let filter = FileFilter::VIDEO;
    assert!(filter.extensions.contains(&"mp4"));
    assert!(filter.extensions.contains(&"mkv"));
}

#[test]
fn test_file_filter_text() {
    let filter = FileFilter::TEXT;
    assert!(filter.extensions.contains(&"txt"));
    assert!(filter.extensions.contains(&"md"));
    assert!(filter.extensions.contains(&"json"));
}

#[test]
fn test_file_filter_all() {
    let filter = FileFilter::ALL;
    assert!(filter.extensions.contains(&"*"));
}

// FileDialogConfig tests

#[test]
fn test_config_new() {
    let config = FileDialogConfig::new();
    assert!(config.title.is_none());
    assert!(config.directory.is_none());
    assert!(config.default_name.is_none());
    assert!(config.filters.is_empty());
}

#[test]
fn test_config_default() {
    let config = FileDialogConfig::default();
    assert!(config.title.is_none());
}

#[test]
fn test_config_title() {
    let config = FileDialogConfig::new().title("Open File");
    assert_eq!(config.title, Some("Open File".to_string()));
}

#[test]
fn test_config_directory() {
    let config = FileDialogConfig::new().directory("/home/user");
    assert_eq!(config.directory, Some(PathBuf::from("/home/user")));
}

#[test]
fn test_config_default_name() {
    let config = FileDialogConfig::new().default_name("untitled.txt");
    assert_eq!(config.default_name, Some("untitled.txt".to_string()));
}

#[test]
fn test_config_filter() {
    let config = FileDialogConfig::new()
        .filter(FileFilter::IMAGE)
        .filter(FileFilter::ALL);
    assert_eq!(config.filters.len(), 2);
}

#[test]
fn test_config_filters() {
    let config =
        FileDialogConfig::new().filters([FileFilter::IMAGE, FileFilter::VIDEO, FileFilter::ALL]);
    assert_eq!(config.filters.len(), 3);
}

#[test]
fn test_config_builder_chaining() {
    let config = FileDialogConfig::new()
        .title("Save Image")
        .directory("/home/user/images")
        .default_name("screenshot.png")
        .filter(FileFilter::IMAGE);

    assert_eq!(config.title, Some("Save Image".to_string()));
    assert_eq!(config.directory, Some(PathBuf::from("/home/user/images")));
    assert_eq!(config.default_name, Some("screenshot.png".to_string()));
    assert_eq!(config.filters.len(), 1);
}

#[test]
fn test_config_debug() {
    let config = FileDialogConfig::new().title("Test");
    let debug_str = format!("{:?}", config);
    assert!(debug_str.contains("FileDialogConfig"));
    assert!(debug_str.contains("Test"));
}

#[test]
fn test_filter_debug() {
    let filter = FileFilter::IMAGE;
    let debug_str = format!("{:?}", filter);
    assert!(debug_str.contains("FileFilter"));
    assert!(debug_str.contains("Images"));
}

#[test]
fn test_config_and_filter_preserve_auto_traits() {
    assert_send_sync::<FileDialogConfig>();
    assert_send_sync::<FileFilter>();
}

// Builder & result mapping tests (without launching OS UI panels)

#[test]
fn test_dialog_builders_accept_full_and_empty_configs() {
    let empty = FileDialogConfig::new();
    let _ = build_sync_file_dialog(&empty, false, false);
    let _ = build_sync_file_dialog(&empty, true, true);
    let _ = build_async_file_dialog(&empty, false, false);
    let _ = build_async_file_dialog(&empty, true, true);

    let full = FileDialogConfig::new()
        .title("Export Scene")
        .directory("/tmp")
        .default_name("scene.json")
        .filter(FileFilter::TEXT)
        .filter(FileFilter::ALL);
    let _ = build_sync_file_dialog(&full, false, true);
    let _ = build_sync_file_dialog(&full, true, true);
    let _ = build_sync_file_dialog(&full, false, false);
    let _ = build_async_file_dialog(&full, false, true);
    let _ = build_async_file_dialog(&full, true, true);
    let _ = build_async_file_dialog(&full, false, false);

    let _ = build_sync_message_dialog("Info", "Body", rfd::MessageLevel::Info, None);
    let _ = build_sync_message_dialog(
        "Warn",
        "Body",
        rfd::MessageLevel::Warning,
        Some(rfd::MessageButtons::OkCancel),
    );
    let _ = build_sync_message_dialog(
        "Err",
        "Body",
        rfd::MessageLevel::Error,
        Some(rfd::MessageButtons::YesNo),
    );

    let _ = build_async_message_dialog("Info", "Body", rfd::MessageLevel::Info, None);
    let _ = build_async_message_dialog(
        "Warn",
        "Body",
        rfd::MessageLevel::Warning,
        Some(rfd::MessageButtons::OkCancel),
    );
    let _ = build_async_message_dialog(
        "Err",
        "Body",
        rfd::MessageLevel::Error,
        Some(rfd::MessageButtons::YesNo),
    );
}

#[test]
fn test_confirm_and_yes_no_result_mapping() {
    assert!(is_confirm_accepted(&rfd::MessageDialogResult::Ok));
    assert!(!is_confirm_accepted(&rfd::MessageDialogResult::Cancel));
    assert!(!is_confirm_accepted(&rfd::MessageDialogResult::Yes));
    assert!(!is_confirm_accepted(&rfd::MessageDialogResult::No));
    assert!(!is_confirm_accepted(&rfd::MessageDialogResult::Custom(
        "Ok".to_owned()
    )));

    assert!(is_yes_accepted(&rfd::MessageDialogResult::Yes));
    assert!(!is_yes_accepted(&rfd::MessageDialogResult::No));
    assert!(!is_yes_accepted(&rfd::MessageDialogResult::Ok));
    assert!(!is_yes_accepted(&rfd::MessageDialogResult::Cancel));
    assert!(!is_yes_accepted(&rfd::MessageDialogResult::Custom(
        "Yes".to_owned()
    )));
}

/// Compile-time verification that every `*_async` future is `Send + 'static`
/// (independent of local `&str` lifetimes) and every `present_*` callback
/// accepts `!Send` reactive/Rc state. Never invoked at runtime so CI stays
/// strictly headless.
#[allow(dead_code)]
fn verify_async_and_present_api_signatures() {
    let cfg = FileDialogConfig::new();
    assert_send_static_future::<Option<PathBuf>, _>(FileDialog::open_file_async(cfg.clone()));
    assert_send_static_future::<Vec<PathBuf>, _>(FileDialog::open_files_async(cfg.clone()));
    assert_send_static_future::<Option<PathBuf>, _>(FileDialog::open_directory_async(cfg.clone()));
    assert_send_static_future::<Option<PathBuf>, _>(FileDialog::save_file_async(cfg.clone()));

    let local_title = String::from("Short-lived title");
    let local_body = String::from("Short-lived body");
    assert_send_static_future::<(), _>(FileDialog::message_async(&local_title, &local_body));
    assert_send_static_future::<(), _>(FileDialog::error_async(&local_title, &local_body));
    assert_send_static_future::<(), _>(FileDialog::warning_async(&local_title, &local_body));
    assert_send_static_future::<bool, _>(FileDialog::confirm_async(&local_title, &local_body));
    assert_send_static_future::<bool, _>(FileDialog::yes_no_async(&local_title, &local_body));

    // `!Send` captures must compile for every `present_*` callback.
    let single_slot: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
    let multi_slot: Rc<RefCell<Vec<PathBuf>>> = Rc::new(RefCell::new(Vec::new()));
    let flag_slot: Rc<Cell<bool>> = Rc::new(Cell::new(false));

    let s1 = Rc::clone(&single_slot);
    FileDialog::present_open_file(cfg.clone(), move |p| *s1.borrow_mut() = p);
    let m1 = Rc::clone(&multi_slot);
    FileDialog::present_open_files(cfg.clone(), move |ps| *m1.borrow_mut() = ps);
    let s2 = Rc::clone(&single_slot);
    FileDialog::present_open_directory(cfg.clone(), move |p| *s2.borrow_mut() = p);
    let s3 = Rc::clone(&single_slot);
    FileDialog::present_save_file(cfg, move |p| *s3.borrow_mut() = p);

    FileDialog::present_message(&local_title, &local_body);
    FileDialog::present_error(&local_title, &local_body);
    FileDialog::present_warning(&local_title, &local_body);

    let f1 = Rc::clone(&flag_slot);
    FileDialog::present_confirm(&local_title, &local_body, move |ok| f1.set(ok));
    let f2 = Rc::clone(&flag_slot);
    FileDialog::present_yes_no(&local_title, &local_body, move |yes| f2.set(yes));
}

// UI-thread async dispatch integration tests (same pipeline `present_*` uses)

#[test]
fn test_spawn_ui_task_delivers_inside_reactive_batch_and_accepts_non_send_state() {
    let _guard = SpawnerGuard;
    let queued: Rc<RefCell<Vec<BoxFuture>>> = Rc::new(RefCell::new(Vec::new()));
    let queued_for_spawner = Rc::clone(&queued);
    set_task_spawner(Some(Rc::new(move |fut| {
        queued_for_spawner.borrow_mut().push(fut);
    })));

    let selected_path = Signal::new(Option::<PathBuf>::None);
    let status = Signal::new(String::from("idle"));
    let effect_runs = Rc::new(Cell::new(0usize));
    let effect_runs_inner = Rc::clone(&effect_runs);
    let path_for_effect = selected_path.clone();
    let status_for_effect = status.clone();
    let _effect = Effect::new(move || {
        let _ = path_for_effect.get();
        let _ = status_for_effect.get();
        effect_runs_inner.set(effect_runs_inner.get() + 1);
    });
    assert_eq!(effect_runs.get(), 1);

    let path_for_cb = selected_path.clone();
    let status_for_cb = status.clone();
    spawn_ui_task(async { Some(PathBuf::from("/tmp/picked.xyz")) }, move |p| {
        path_for_cb.set(p);
        status_for_cb.set(String::from("loaded"));
    });

    assert_eq!(queued.borrow().len(), 1);
    assert_eq!(drain_async_tasks(), 0);

    let fut = queued.borrow_mut().pop().expect("queued future");
    pollster::block_on(fut);

    assert_eq!(drain_async_tasks(), 1);
    assert_eq!(selected_path.get(), Some(PathBuf::from("/tmp/picked.xyz")));
    assert_eq!(status.get(), "loaded");
    // Both signal writes ran inside a single reactive `batch()`, so the effect
    // fired once for the completion rather than once per signal write.
    assert_eq!(effect_runs.get(), 2);
    assert_eq!(pending_applier_count(), 0);
}

#[test]
fn test_spawn_ui_task_wakes_runner_on_background_completion() {
    let _guard = SpawnerGuard;
    let wakes = Arc::new(AtomicUsize::new(0));
    let wakes_for_cb = Arc::clone(&wakes);
    set_task_waker(Some(Arc::new(move || {
        wakes_for_cb.fetch_add(1, Ordering::AcqRel);
    })));

    let received = Rc::new(Cell::new(false));
    let received_cb = Rc::clone(&received);
    spawn_ui_task(async { true }, move |confirmed| {
        received_cb.set(confirmed);
    });

    let deadline = Instant::now() + Duration::from_secs(2);
    while wakes.load(Ordering::Acquire) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(wakes.load(Ordering::Acquire) >= 1);
    assert_eq!(drain_async_tasks(), 1);
    assert!(received.get());
    assert_eq!(pending_applier_count(), 0);
}

#[test]
fn test_spawn_ui_task_churn_leaves_zero_leaked_appliers() {
    let _guard = SpawnerGuard;
    let queued: Rc<RefCell<Vec<BoxFuture>>> = Rc::new(RefCell::new(Vec::new()));
    let queued_for_spawner = Rc::clone(&queued);
    set_task_spawner(Some(Rc::new(move |fut| {
        queued_for_spawner.borrow_mut().push(fut);
    })));

    let sum = Rc::new(Cell::new(0usize));
    for i in 0..64 {
        let sum_cb = Rc::clone(&sum);
        spawn_ui_task(async move { i }, move |val| {
            sum_cb.set(sum_cb.get() + val);
        });
    }
    assert_eq!(pending_applier_count(), 64);

    let futures: Vec<BoxFuture> = queued.borrow_mut().drain(..).collect();
    for fut in futures {
        pollster::block_on(fut);
    }

    assert_eq!(drain_async_tasks(), 64);
    assert_eq!(sum.get(), (0..64).sum::<usize>());
    assert_eq!(pending_applier_count(), 0);
}
