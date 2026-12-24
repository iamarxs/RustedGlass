use super::*;

/// A config with nothing in it: every setting keeps its default.
fn fresh_config() -> Config {
    Config::load(crate::test_path("unused-config.json"), &[])
}

#[test]
fn the_tool_bar_starts_shown() {
    // `EnableToolBar` is this app's own key, so it is kept out of the list of defaults above.
    assert!(Knobs::from(&fresh_config()).show_toolbar);
}

#[test]
fn defaults_are_as_expected() {
    let knobs = Knobs::from(&fresh_config());
    assert_eq!(knobs.zoom_mode, ZoomMode::AutoZoom);
    assert!(knobs.loop_back, "EnableLoopBackNavigation is on by default");
    assert!(!knobs.random_order);
    assert!(!knobs.continue_from_last_time);
    assert!(knobs.loop_slideshow);
    assert_eq!(knobs.slideshow_seconds, 5);
    assert_eq!(knobs.slideshow_seconds_to, 5);
    assert_eq!(knobs.zoom_step_percent, 12.0);
    assert_eq!(knobs.pan_speed, 20);
    assert!(knobs.move_to.as_os_str().is_empty());
}

#[test]
fn only_startup_image_and_playlist_files_use_the_maximize_preference() {
    let config = crate::test_path("open-maximized.json");
    let image = crate::test_path("open-maximized.PNG");
    let playlist = crate::test_path("open-maximized.rgpl");
    let folder = crate::test_path("open-maximized-folder.jpg");
    std::fs::create_dir_all(&folder).unwrap();
    ::image::RgbImage::new(1, 1).save(&image).unwrap();
    std::fs::write(&playlist, image.file_name().unwrap().to_str().unwrap()).unwrap();

    let load = |path: &Path| {
        State::new(config.clone(), &[path.to_str().unwrap().to_string()]).start_maximized
    };
    std::fs::write(&config, "{}").unwrap();
    assert!(!load(&image));
    std::fs::write(&config, r#"{"OpenImagesMaximized":true}"#).unwrap();
    assert!(load(&image));
    assert!(load(&playlist));
    assert!(!load(&folder));
    assert!(!State::new(config.clone(), &[]).start_maximized);

    std::fs::write(
        &config,
        r#"{"EnableMainWindowMaximized":true,"OpenImagesMaximized":true}"#,
    )
    .unwrap();
    assert!(load(&image));
    assert!(load(&folder));
    assert!(State::new(config, &[]).start_maximized);
}

#[test]
fn continuation_restores_the_previous_list_unless_a_path_is_given() {
    let dir = import_test_dir("continue-from-last-time");
    let previous_dir = dir.join("previous");
    let explicit_dir = dir.join("explicit");
    std::fs::create_dir_all(&previous_dir).unwrap();
    std::fs::create_dir_all(&explicit_dir).unwrap();
    let first = test_image(&previous_dir, "first.ppm");
    let second = test_image(&previous_dir, "second.ppm");
    let explicit = test_image(&explicit_dir, "explicit.ppm");
    let config = dir.join("rgconfig.json");
    std::fs::write(&config, r#"{"EnableContinueFromLastTime":true}"#).unwrap();
    let session = crate::config::session_playlist_path().unwrap();

    let mut previous = State::new(config.clone(), &[]);
    previous.photos.files = vec![first.clone(), second.clone()];
    previous.photos.index = 1;
    assert_eq!(previous.save_last_session(), Ok(2));
    previous.config.save_user().unwrap();
    assert!(session.is_file());
    assert_eq!(
        Config::load(config.clone(), &[]).get_str(crate::config::LAST_SESSION_IMAGE, ""),
        second.to_string_lossy(),
    );

    let restored = State::new(config.clone(), &[]);
    assert_eq!(restored.photos.files, [first, second.clone()]);
    assert_eq!(restored.photos.current(), Some(&second));

    let explicit_arg = explicit.to_string_lossy().into_owned();
    let opened = State::new(config, &[explicit_arg]);
    assert_eq!(opened.photos.files, [explicit]);

    std::fs::remove_file(session).ok();
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_manual_zoom_overrides_the_zoom_mode() {
    let mut state = State::new(crate::test_path("unused-config.json"), &[]);
    state.zoom_mode = ZoomMode::ScaleToFit;
    state.set_zoom_factor(3.0);
    assert_eq!(state.factor((100, 100)), 3.0);
    assert_eq!(state.active_zoom_mode(), ZoomMode::LockZoom);
    state.clear_manual_zoom();
    assert_eq!(state.active_zoom_mode(), ZoomMode::ScaleToFit);
    assert_eq!(state.factor((100, 100)), 1.0);
}

#[test]
fn selecting_lock_zoom_keeps_the_factor_on_screen() {
    let mut state = State::new(crate::test_path("unused-config.json"), &[]);
    state.zoom_mode = ZoomMode::ScaleToWidth;
    let kept = state.factor((400, 400));
    state.select_zoom_mode(ZoomMode::LockZoom, (400, 400));
    assert_eq!(state.scale, kept);
    state.select_zoom_mode(ZoomMode::AutoZoom, (400, 400));
    assert_eq!(state.scale, 0.0);
}

#[test]
fn lock_zoom_keeps_its_factor_when_loading_another_image() {
    let mut state = State::new(crate::test_path("unused-config.json"), &[]);
    state.zoom_mode = ZoomMode::LockZoom;
    state.set_zoom_factor(2.5);
    state.load_current();
    assert_eq!(state.scale, 2.5);
}

#[test]
fn space_pause_toggle_reports_both_states() {
    let mut state = three_images();
    state.start_slideshow();
    state.toggle_slideshow_pause();
    assert!(!state.slideshow_running && state.slideshow_paused);
    assert_eq!(state.notice.as_deref(), Some("Slideshow paused"));
    state.toggle_slideshow_pause();
    assert!(state.slideshow_running && !state.slideshow_paused);
    assert_eq!(state.notice.as_deref(), Some("Slideshow resumed"));
}

#[test]
fn playlist_cannot_resume_a_slideshow_paused_by_space() {
    let mut state = three_images();
    state.start_slideshow();
    state.toggle_slideshow_pause();
    state.playlist_visible = true;
    state.pause_slideshow();
    state.toggle_slideshow_pause();
    assert!(!state.slideshow_running);
    assert!(state.slideshow_paused_by_space);
    state.playlist_visible = false;
    state.toggle_slideshow_pause();
    assert!(state.slideshow_running);
}

#[test]
fn an_empty_playlist_cannot_start_a_slideshow() {
    let mut state = State::new(crate::test_path("unused-config.json"), &[]);
    state.start_slideshow();
    assert!(!state.slideshow_running && !state.slideshow_paused);
    assert!(state.notice.is_none());
}

/// A state holding three images, at the first of them.
fn three_images() -> State {
    let mut state = State::new(crate::test_path("unused-config.json"), &[]);
    state.photos.files = (0..3)
        .map(|index| PathBuf::from(format!("{index}.png")))
        .collect();
    state
}

#[test]
fn starting_a_slideshow_leaves_shuffle_and_repeat_to_the_user() {
    let mut state = three_images();
    state.knobs.loop_slideshow = false;
    state.start_slideshow();
    assert!(state.slideshow_running);
    assert!(!state.knobs.random_order, "Shuffle stays off");
    assert!(!state.knobs.loop_slideshow, "Repeat stays off");
}

#[test]
fn a_slideshow_without_repeat_ends_at_the_last_image() {
    let mut state = three_images();
    state.knobs.loop_slideshow = false;
    state.knobs.loop_back = false;
    state.start_slideshow();
    assert!(state.step(1));
    assert!(state.step(1));
    assert_eq!(state.photos.index, 2);
    assert!(!state.step(1), "the last image is the end");
    assert_eq!(state.photos.index, 2);
    assert!(!state.slideshow_running);
}

#[test]
fn listed_rows_go_in_any_order_and_a_repeated_row_takes_one_entry() {
    let mut state = three_images();
    let dir = import_test_dir("remove-rows");
    let kept = test_image(&dir, "1.png");
    state.photos.files[1] = kept.clone();
    state.photos.index = 2;
    // The rows come from the list: unsorted, and a row can be in the selection twice.
    state.remove_many(&[0, 2, 0]);
    assert_eq!(state.photos.files, vec![kept.clone()]);
    assert_eq!(state.photos.index, 0, "the first of what is left");
    std::fs::remove_file(kept).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

mod imports;
mod shuffle;

fn test_image(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, b"P6\n1 1\n255\n\xff\x00\x00").unwrap();
    path
}

fn import_test_dir(name: &str) -> PathBuf {
    let dir = crate::test_path(&format!("image-import-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::path::absolute(dir).unwrap()
}

#[test]
fn a_slideshow_notice_preserves_status_and_reports_the_range() {
    let mut state = three_images();
    state.message = Some("Existing status".into());
    state.knobs.slideshow_seconds = 2;
    state.knobs.slideshow_seconds_to = 7;
    state.start_slideshow();
    assert_eq!(
        state.notice.as_deref(),
        Some("Slideshow started, 2–7 s per image")
    );
    state.pause_slideshow();
    assert!(state.slideshow_paused && !state.slideshow_running);
    state.resume_slideshow();
    assert!(state.slideshow_running && !state.slideshow_paused);
    state.stop_slideshow();
    assert_eq!(state.notice.as_deref(), Some("Slideshow stopped"));
    assert_eq!(state.message.as_deref(), Some("Existing status"));
}

#[test]
fn a_random_slideshow_interval_stays_between_the_two_settings() {
    let mut state = State::new(crate::test_path("unused-config.json"), &[]);
    assert_eq!(state.slideshow_delay_ms(), 5000);
    state.knobs.slideshow_seconds = 2;
    state.knobs.slideshow_seconds_to = 2;
    assert_eq!(state.slideshow_delay_ms(), 2000);
    state.knobs.slideshow_seconds_to = 4;
    for _ in 0..20 {
        let delay = state.slideshow_delay_ms();
        assert!((2000..=4000).contains(&delay), "got {delay}");
    }
}

#[test]
fn zooming_takes_over_the_factor_the_mode_gave() {
    let mut state = State::new(crate::test_path("unused-config.json"), &[]);
    state.zoom_mode = ZoomMode::ScaleToFit;
    state.zoom_by(
        (200, 200),
        zoom::zoom_step(state.knobs.zoom_step_percent, 120),
    );
    assert!(state.scale > 1.0, "the mode factor was taken over");
    let zoomed = state.scale;
    state.zoom_by((200, 200), 0.5);
    assert_eq!(state.scale, zoomed * 0.5);
    assert_eq!(state.active_zoom_mode(), ZoomMode::LockZoom);
}

#[test]
fn removing_the_shown_entry_takes_the_next_one() {
    let mut state = State::new(crate::test_path("unused-config.json"), &[]);
    let dir = import_test_dir("remove-one");
    let b = test_image(&dir, "b.png");
    state.photos.files = vec![PathBuf::from("a.png"), b.clone()];
    assert!(state.remove_current());
    assert_eq!(state.photos.files, vec![b.clone()]);
    assert_eq!(state.photos.index, 0);
    assert!(state.remove_current(), "the last entry can be removed too");
    assert!(state.photos.is_empty());
    assert!(!state.remove_current(), "nothing is left to remove");
    std::fs::remove_file(b).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn a_file_prompt_cannot_rename_a_different_selection() {
    let mut state = State::new(crate::test_path("unused-config.json"), &[]);
    let first = PathBuf::from("a.png");
    let second = PathBuf::from("b.png");
    state.photos.files = vec![first.clone(), second];
    state.pending = Some(first);
    state.photos.index = 1;
    assert!(state
        .apply_pending("renamed")
        .unwrap_err()
        .contains("selection changed"));
}
