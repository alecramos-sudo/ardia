use ardia_state::model::TabPin;
use ardia_state::{Action, TabId};
use gpui::Focusable as _;
use gpui::TestAppContext;

use super::support::leak;
use super::support::{InWindow, MacGlass};
use crate::media::session::{MediaAction, NowPlaying};
use crate::mock::HostCall;
use crate::tests::support::Browser;
use crate::{HostCommand, UiHost};

fn playing() -> NowPlaying {
    NowPlaying::sanitized(&serde_json::json!({
        "title": "A Song",
        "artist": "A Band",
        "playbackState": "playing",
        "position": 30.0,
        "duration": 240.0,
        "playbackRate": 1.0,
        "timestamp": crate::media::mini_player::now_ms(),
        "actions": ["play", "pause"],
        "controllable": true,
    }))
    .expect("a report")
}

#[gpui::test]
fn leaving_a_playing_tab_shows_the_sidebar_player_and_going_back_ends_it(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let music = browser.new_tab(cx, "https://music.example.com/play");
    browser.activate_tab(cx, &music);
    browser
        .host
        .set_now_playing(&music, Some(playing()), crate::media::mini_player::now_ms());
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "sidebar-player").is_none(),
        "no player for the shown tab"
    );

    browser.activate_tab(cx, &first);
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "sidebar-player").is_some(),
        "the hidden playing tab gets a player"
    );

    browser.click(cx, "sidebar-player-row");
    assert_eq!(browser.active(), music, "the row goes back to the tab");
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "sidebar-player").is_none(),
        "going back ends the player"
    );
    assert!(
        !browser
            .host
            .calls()
            .iter()
            .any(|call| matches!(call, HostCall::MediaAction { .. })),
        "going back never touches playback"
    );
}

#[gpui::test]
fn the_sidebar_player_has_room_above_it_with_new_tab_at_the_top(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.patch(
        cx,
        ardia_state::settings::SettingsPatch::new().set("newTabButtonPosition", "top"),
    );
    let first = browser.active();
    let music = browser.new_tab(cx, "https://music.example.com/play");
    for n in 0..20 {
        browser.new_tab(cx, &format!("https://example.com/{n}"));
    }
    browser.activate_tab(cx, &music);
    browser
        .host
        .set_now_playing(&music, Some(playing()), crate::media::mini_player::now_ms());
    browser.activate_tab(cx, &first);
    browser.redraw(cx);

    let list = browser.drawn(cx, "sidebar-list");
    let card = browser.drawn(cx, "sidebar-player");
    let gap = crate::scale::points(card.top() - list.bottom());
    assert!((gap - crate::media::sidebar_player::SLOT_PAD).abs() < 0.5);
}

#[gpui::test]
fn dismissing_the_player_hides_it_without_pausing(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let music = browser.new_tab(cx, "https://music.example.com/play");
    browser.activate_tab(cx, &music);
    browser
        .host
        .set_now_playing(&music, Some(playing()), crate::media::mini_player::now_ms());
    browser.activate_tab(cx, &first);
    browser.redraw(cx);
    assert!(browser.bounds(cx, "sidebar-player").is_some());

    browser.host.send(HostCommand::DismissPlayer(music.clone()));
    browser.redraw(cx);
    assert!(browser.bounds(cx, "sidebar-player").is_none());
    assert!(
        browser
            .host
            .media_session(&music)
            .is_some_and(|s| s.now.is_playing())
    );
    assert!(
        !browser
            .host
            .calls()
            .iter()
            .any(|call| matches!(call, HostCall::MediaAction { .. })),
        "dismissing never pauses"
    );
}

#[gpui::test]
fn a_tab_left_paused_gets_no_player(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let music = browser.new_tab(cx, "https://music.example.com/play");
    browser.activate_tab(cx, &music);
    let now = crate::media::mini_player::now_ms();
    browser.host.set_now_playing(&music, Some(playing()), now);
    let mut paused = playing();
    paused.playback = crate::media::session::Playback::Paused;
    browser.host.set_now_playing(&music, Some(paused), now);
    browser.activate_tab(cx, &first);
    browser.redraw(cx);
    assert!(browser.bounds(cx, "sidebar-player").is_none());
}

fn ready(state: &str, controllable: bool) -> NowPlaying {
    NowPlaying::sanitized(&serde_json::json!({
        "title": "Preloaded clip",
        "playbackState": state,
        "position": 0.0,
        "duration": 138.0,
        "playbackRate": 1.0,
        "timestamp": crate::media::mini_player::now_ms(),
        "actions": ["play", "pause"],
        "controllable": controllable,
    }))
    .expect("a report")
}

#[gpui::test]
fn a_pinned_tabs_hover_card_shows_the_player_only_once_its_media_has_played(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    let clip = browser.new_tab(cx, "https://video.example.com/clip");
    browser.set_pin(cx, &clip, Some(TabPin::TILE));
    let now = crate::media::mini_player::now_ms();
    browser
        .host
        .set_now_playing(&clip, Some(ready("paused", true)), now);
    assert!(
        !browser.host.shows_mini_player(&clip),
        "a preloaded clip is no player"
    );
    assert!(browser.host.hover_player_waits_for_playback(&clip));
    browser
        .host
        .set_now_playing(&clip, Some(ready("playing", true)), now + 1.0);
    assert!(browser.host.shows_mini_player(&clip));
    assert!(!browser.host.hover_player_waits_for_playback(&clip));
    browser
        .host
        .set_now_playing(&clip, Some(ready("paused", true)), now + 2.0);
    assert!(
        browser.host.shows_mini_player(&clip),
        "paused after playing keeps its controls"
    );
    browser.host.set_now_playing(&clip, None, now + 3.0);
    browser
        .host
        .set_now_playing(&clip, Some(ready("playing", false)), now + 4.0);
    browser
        .host
        .set_now_playing(&clip, Some(ready("paused", true)), now + 5.0);
    assert!(
        !browser.host.shows_mini_player(&clip),
        "a sound that was never controllable is no playback"
    );
    browser.patch(
        cx,
        ardia_state::settings::SettingsPatch::new().set("sidebarMediaControls", false),
    );
    assert!(!browser.host.hover_player_waits_for_playback(&clip));
}

#[gpui::test]
fn only_pinned_tabs_with_media_controls_get_the_mini_player(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let music = browser.new_tab(cx, "https://music.example.com/play");
    browser
        .host
        .set_now_playing(&music, Some(playing()), crate::media::mini_player::now_ms());
    assert!(!browser.host.shows_mini_player(&music));
    browser.set_pin(cx, &music, Some(TabPin::TILE));
    assert!(browser.host.shows_mini_player(&music));
    browser
        .host
        .send(HostCommand::Media(music.clone(), MediaAction::Toggle));
    assert!(browser.host.calls().contains(&HostCall::MediaAction {
        tab: music,
        action: MediaAction::Toggle,
    }));
}

fn display_request() -> crate::media::share::DisplayRequest {
    crate::media::share::DisplayRequest {
        id: "req-1".into(),
        origin: "https://meet.example".into(),
        frame_origin: "https://meet.example".into(),
        audio: Some(crate::media::share::AudioOffer {
            tab: true,
            screen: false,
            window: None,
        }),
        controller: false,
    }
}

#[gpui::test]
fn a_page_asking_to_share_shows_the_picker_and_cancel_refuses(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);
    assert!(browser.bounds(cx, "share-picker").is_some());
    browser.click(cx, "share-cancel");
    assert!(browser.host.calls().contains(&HostCall::AnswerDisplay {
        tab,
        request: "req-1".into(),
        source: None,
        audio: false,
    }));
    browser.redraw(cx);
    assert!(browser.bounds(cx, "share-picker").is_none());
}

#[gpui::test]
fn a_shared_tab_shows_the_share_bar_until_dismissed(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    let capturer = browser.new_tab(cx, "https://meet.example/room");
    browser.activate_tab(cx, &tab);
    let share = crate::media::share::TabShare {
        id: 1,
        switchable: true,
        captured: tab.clone(),
        origin: "https://meet.example".into(),
        dismissed: Default::default(),
    };
    browser.host.set_share_bar(&tab, &capturer, share.clone());
    for _ in 0..3 {
        browser.redraw(cx);
    }
    assert!(browser.bounds(cx, "share-bar").is_some());
    browser
        .host
        .screen_share_command(crate::host::ScreenShareCommand::DismissBar {
            capturer: capturer.clone(),
            share,
            tab: tab.clone(),
        });
    browser.redraw(cx);
    std::thread::sleep(std::time::Duration::from_millis(200));
    browser.redraw(cx);
    assert!(browser.bounds(cx, "share-bar").is_none());
    assert!(
        badge_on(&browser, cx, &tab),
        "dismissing the bar keeps the share going"
    );
    assert!(badge_on(&browser, cx, &capturer));
}

#[gpui::test]
fn a_capture_badge_hides_the_peek_mark_it_would_share_a_corner_with(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let shared = browser.active();
    let capturer = browser.new_tab(cx, "https://meet.example/room");
    let mark: &'static str = Box::leak(format!("peek-mark:{}", capturer.as_str()).into_boxed_str());
    browser.open_peek(cx, "https://peek.example/page", Some(capturer.clone()));
    assert!(browser.bounds(cx, mark).is_some());
    share_into(&browser, cx, &shared, &capturer);
    assert!(badge_on(&browser, cx, &capturer));
    assert!(browser.bounds(cx, mark).is_none());
}

#[gpui::test]
fn a_capture_badge_hides_the_engine_mark_it_would_share_a_corner_with(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| host.set_webkit(true, false, false));
    let shared = browser.active();
    let capturer = browser.new_tab(cx, "https://app.example/call");
    browser.patch(
        cx,
        ardia_state::settings::SettingsPatch::new().set(
            "websiteEngines",
            serde_json::json!({ "https://app.example": "webkit" }),
        ),
    );
    browser.redraw(cx);
    assert!(browser.bounds(cx, "engine-mark:safari").is_some());
    share_into(&browser, cx, &shared, &capturer);
    assert!(badge_on(&browser, cx, &capturer));
    assert!(browser.bounds(cx, "engine-mark:safari").is_none());
}

fn share_into(
    browser: &Browser,
    cx: &mut TestAppContext,
    shared: &ardia_state::TabId,
    capturer: &ardia_state::TabId,
) {
    browser.host.set_share_bar(
        shared,
        capturer,
        crate::media::share::TabShare {
            id: 1,
            switchable: true,
            captured: shared.clone(),
            origin: "https://meet.example".into(),
            dismissed: Default::default(),
        },
    );
    for _ in 0..3 {
        browser.redraw(cx);
    }
}

fn badge_on(browser: &Browser, cx: &mut TestAppContext, tab: &ardia_state::TabId) -> bool {
    let selector: &'static str =
        Box::leak(format!("capture-badge:{}", tab.as_str()).into_boxed_str());
    browser.bounds(cx, selector).is_some()
}

#[gpui::test]
fn the_shared_tab_and_the_tab_sharing_it_carry_the_screen_share_badge_in_the_sidebar(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    let shared = browser.active();
    let capturer = browser.new_tab(cx, "https://meet.example/room");
    let bystander = browser.new_tab(cx, "https://news.example/");
    browser.activate_tab(cx, &shared);
    share_into(&browser, cx, &shared, &capturer);
    assert!(badge_on(&browser, cx, &shared));
    assert!(badge_on(&browser, cx, &capturer));
    assert!(!badge_on(&browser, cx, &bystander));
}

#[gpui::test]
fn a_pinned_tile_being_shared_carries_the_screen_share_badge(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let shared = browser.new_tab(cx, "https://docs.example/");
    browser.set_pin(cx, &shared, Some(TabPin::TILE));
    let capturer = browser.new_tab(cx, "https://meet.example/room");
    share_into(&browser, cx, &shared, &capturer);
    assert!(badge_on(&browser, cx, &shared));
}

#[gpui::test]
fn the_share_bar_says_who_sees_what_on_one_line(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    let capturer = browser.new_tab(cx, "https://meet.example/room");
    browser.activate_tab(cx, &tab);
    share_into(&browser, cx, &tab, &capturer);
    std::thread::sleep(std::time::Duration::from_millis(200));
    browser.redraw(cx);
    let bar = browser.drawn(cx, "share-bar");
    let label = browser.drawn(cx, "share-bar-label");
    assert!(
        label.size.height < gpui::px(24.),
        "the label wraps onto several lines: {label:?}"
    );
    assert!(
        label.top() >= bar.top() && label.bottom() <= bar.bottom(),
        "{label:?} spills out of {bar:?}"
    );
}

#[gpui::test]
fn escape_refuses_the_share_request(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);
    assert!(browser.bounds(cx, "share-picker").is_some());
    browser.keys(cx, "escape");
    assert!(browser.host.calls().contains(&HostCall::AnswerDisplay {
        tab,
        request: "req-1".into(),
        source: None,
        audio: false,
    }));
}

fn display_request_as(id: &str) -> crate::media::share::DisplayRequest {
    crate::media::share::DisplayRequest {
        id: id.into(),
        ..display_request()
    }
}

fn answered(browser: &Browser, request: &str) -> bool {
    browser.host.calls().iter().any(|call| {
        matches!(call, HostCall::AnswerDisplay { request: answered, .. } | HostCall::ShareTabWith { request: answered, .. } if answered == request)
    })
}

#[gpui::test]
fn escape_answers_the_presented_request_not_one_drawn_but_not_yet_on_screen(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);
    browser.keys(cx, "left");
    browser.present(cx);
    browser
        .host
        .set_display_request(&tab, display_request_as("req-2"));
    browser.keys(cx, "escape");
    assert!(
        answered(&browser, "req-1"),
        "Escape answers the request on screen"
    );
    assert!(
        !answered(&browser, "req-2"),
        "a request drawn just before the key but never presented isn't touched"
    );
    assert_eq!(
        browser.host.display_request(&tab).map(|request| request.id),
        Some("req-2".to_owned())
    );
}

#[gpui::test]
fn enter_never_approves_a_request_before_its_frame_is_presented(cx: &mut TestAppContext) {
    let sharing = crate::tests::sharing::on("share-picked-refused");
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::PageUpdate {
                url: Some("https://example.com/docs/start".into()),
                ..Default::default()
            },
        },
    );
    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);
    browser.keys(cx, "left");
    browser.present(cx);
    let _ = sharing.taken("shares_picked_tab");
    browser
        .host
        .set_display_request(&tab, display_request_as("req-2"));
    browser.keys(cx, "enter");
    assert!(
        answered(&browser, "req-1"),
        "Enter answers the request on screen"
    );
    assert!(
        !answered(&browser, "req-2"),
        "the unseen request isn't shared"
    );
    assert_eq!(
        sharing.taken("shares_picked_tab"),
        0,
        "a share the host turns down isn't counted"
    );
    browser.present(cx);
    browser.keys(cx, "enter");
    assert!(answered(&browser, "req-2"));
    assert_eq!(
        sharing.taken("shares_picked_tab"),
        1,
        "the share the host takes is counted"
    );
}

fn key_down(key: &'static str, is_held: bool) -> gpui::KeyDownEvent {
    gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse(key).expect("a key"),
        is_held,
        prefer_character_input: false,
    }
}

fn press_key(browser: &Browser, cx: &mut TestAppContext, key: &'static str) {
    let keystroke = gpui::Keystroke::parse(key).expect("a key");
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_event(key_down(key, false));
    visual.simulate_event(gpui::KeyUpEvent { keystroke });
    visual.run_until_parked();
}

fn double_click(browser: &Browser, cx: &mut TestAppContext, at: gpui::Point<gpui::Pixels>) {
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_event(gpui::MouseDownEvent {
        position: at,
        modifiers: gpui::Modifiers::none(),
        button: gpui::MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    visual.simulate_event(gpui::MouseUpEvent {
        position: at,
        modifiers: gpui::Modifiers::none(),
        button: gpui::MouseButton::Left,
        click_count: 2,
    });
    visual.run_until_parked();
}

#[gpui::test]
fn enter_waits_for_drawable_presentation_after_frame_submission(cx: &mut TestAppContext) {
    let sharing = crate::tests::sharing::on("share-deferred-drawable");
    let browser = Browser::open(cx);
    cx.set_defers_frame_display(browser.handle.into(), true);
    let tab = browser.active();
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::PageUpdate {
                url: Some("https://example.com/docs/start".into()),
                ..Default::default()
            },
        },
    );
    browser.host.set_display_request(&tab, display_request());
    browser.redraw(cx);
    cx.simulate_display_frame(browser.handle.into());
    cx.run_until_parked();
    assert!(
        cx.simulate_drawable_presented(browser.handle.into())
            .is_some()
    );
    cx.run_until_parked();
    browser.keys(cx, "enter");
    assert!(
        !answered(&browser, "req-1"),
        "a zero-opacity first animation frame never approves req-1 even after presentation"
    );

    cx.executor()
        .advance_clock(crate::primitives::tokens::duration::BASE);
    browser.redraw(cx);
    cx.simulate_display_frame(browser.handle.into());
    cx.run_until_parked();
    browser.keys(cx, "enter");
    assert!(
        !answered(&browser, "req-1"),
        "submitting a visible frame without drawable presentation never approves req-1"
    );
    assert!(
        cx.simulate_drawable_presented(browser.handle.into())
            .is_some()
    );
    cx.run_until_parked();
    let _ = sharing.taken("shares_picked_tab");

    browser
        .host
        .set_display_request(&tab, display_request_as("req-2"));
    browser.redraw(cx);
    cx.executor()
        .advance_clock(crate::primitives::tokens::duration::BASE);
    browser.redraw(cx);
    cx.simulate_display_frame(browser.handle.into());
    cx.run_until_parked();
    browser.keys(cx, "enter");
    browser.click(cx, "share-confirm");
    browser.click(cx, "share-cancel");
    assert!(
        !answered(&browser, "req-1") && !answered(&browser, "req-2"),
        "neither request is acted on while the replacement drawable is in flight"
    );
    assert_eq!(sharing.taken("shares_picked_tab"), 0);

    assert!(
        cx.simulate_drawable_presented_without_callback(browser.handle.into())
            .is_some()
    );
    browser.keys(cx, "enter");
    assert!(
        answered(&browser, "req-2"),
        "once Metal presents the drawable, Enter acts on req-2 even before main-queue callback delivery"
    );
    assert_eq!(sharing.taken("shares_picked_tab"), 1);
    assert_eq!(cx.flush_display_callbacks(browser.handle.into()), 1);
}

#[gpui::test]
fn closing_a_selected_window_never_lets_enter_confirm_or_double_click_share_another_window(
    cx: &mut TestAppContext,
) {
    let sharing = crate::tests::sharing::on("share-window-disappeared");
    let browser = Browser::open(cx);
    let tab = browser.active();
    let window_source = |id: &str, name: &str| crate::media::share::DisplaySource {
        id: id.into(),
        kind: crate::media::share::SourceKind::Window,
        name: name.into(),
        app: "Notes".into(),
        pid: None,
        width: 800.0,
        height: 600.0,
    };
    browser.host.set_screen_recording_allowed(true);
    browser.host.set_display_sources(vec![
        window_source("window:A", "Window A"),
        window_source("window:B", "Window B"),
    ]);
    browser.host.set_display_request(
        &tab,
        crate::media::share::DisplayRequest {
            id: "req-win".into(),
            origin: "https://meet.example".into(),
            frame_origin: "https://meet.example".into(),
            audio: Some(crate::media::share::AudioOffer {
                tab: true,
                screen: false,
                window: Some("application".into()),
            }),
            controller: false,
        },
    );
    browser.present(cx);
    assert!(super::a11y_scenes_browser::press(
        cx,
        browser.handle.into(),
        gpui::accesskit::Role::RadioButton,
        "Windows"
    ));
    browser.present(cx);
    browser.click(cx, "share-card:window:A");
    browser.present(cx);
    let _ = sharing.taken("shares_picked_window");

    browser
        .host
        .set_display_sources(vec![window_source("window:B", "Window B")]);
    browser.redraw(cx);
    browser.keys(cx, "enter");
    browser.click(cx, "share-confirm");
    let shifted = browser
        .bounds(cx, "share-card:window:B")
        .expect("window B shifted into slot 0 before presentation");
    double_click(&browser, cx, shifted.center());
    assert!(
        !answered(&browser, "req-win"),
        "closing window A must decline instead of sharing window B before presentation"
    );
    assert_eq!(sharing.taken("shares_picked_window"), 0);

    browser.present(cx);
    browser.keys(cx, "enter");
    assert!(
        !answered(&browser, "req-win"),
        "window B is not silently selected after window A closes"
    );

    browser.click(cx, "share-card:window:B");
    browser.present(cx);
    browser.keys(cx, "enter");
    assert!(browser.host.calls().contains(&HostCall::AnswerDisplay {
        tab,
        request: "req-win".into(),
        source: Some("window:B".into()),
        audio: false,
    }));
    assert_eq!(sharing.taken("shares_picked_window"), 1);
}

#[gpui::test]
fn scrolling_a_card_under_the_pointer_never_lets_double_click_share_it_before_display(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    let sources: Vec<crate::media::share::DisplaySource> = (0..12)
        .map(|n| crate::media::share::DisplaySource {
            id: format!("window:{n}"),
            kind: crate::media::share::SourceKind::Window,
            name: format!("Window {n}"),
            app: "Notes".into(),
            pid: None,
            width: 800.0,
            height: 600.0,
        })
        .collect();
    browser.host.set_screen_recording_allowed(true);
    browser.host.set_display_sources(sources);
    browser.host.set_display_request(
        &tab,
        crate::media::share::DisplayRequest {
            id: "req-scroll".into(),
            origin: "https://meet.example".into(),
            frame_origin: "https://meet.example".into(),
            audio: None,
            controller: false,
        },
    );
    browser.present(cx);
    assert!(super::a11y_scenes_browser::press(
        cx,
        browser.handle.into(),
        gpui::accesskit::Role::RadioButton,
        "Windows"
    ));
    browser.present(cx);

    let first = browser
        .bounds(cx, "share-card:window:0")
        .expect("window 0 visible at the top");
    let pointer = first.center();
    {
        let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_event(gpui::ScrollEvent {
            position: pointer,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-220.))),
            ..Default::default()
        });
        visual.run_until_parked();
    }
    browser.redraw(cx);
    let moved_under = (1..12).find(|n| {
        let selector: &'static str = Box::leak(format!("share-card:window:{n}").into_boxed_str());
        browser
            .bounds(cx, selector)
            .is_some_and(|bounds| bounds.contains(&pointer))
    });
    let moved_under = moved_under.expect("scrolling moved a lower card under the pointer");

    double_click(&browser, cx, pointer);
    assert!(
        !answered(&browser, "req-scroll"),
        "a double-click before the scrolled frame reaches display must decline"
    );

    browser.present(cx);
    double_click(&browser, cx, pointer);
    assert!(browser.host.calls().contains(&HostCall::AnswerDisplay {
        tab,
        request: "req-scroll".into(),
        source: Some(format!("window:{moved_under}")),
        audio: false,
    }));
}

#[gpui::test]
fn enter_uses_the_audio_choice_from_the_displayed_frame(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    cx.set_defers_frame_display(browser.handle.into(), true);
    let tab = browser.active();
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::PageUpdate {
                url: Some("https://example.com/docs/start".into()),
                ..Default::default()
            },
        },
    );
    browser.host.set_display_request(&tab, display_request());
    browser.redraw(cx);
    cx.executor()
        .advance_clock(crate::primitives::tokens::duration::BASE);
    browser.redraw(cx);
    cx.simulate_display_frame(browser.handle.into());
    cx.run_until_parked();
    assert!(
        cx.simulate_drawable_presented(browser.handle.into())
            .is_some()
    );
    cx.run_until_parked();

    browser.click(cx, "share-audio");
    browser.click(cx, "share-audio");
    browser.keys(cx, "enter");
    assert!(
        !answered(&browser, "req-1"),
        "Enter and repeat clicks are declined while the audio toggle has not redrawn and displayed"
    );

    browser.redraw(cx);
    cx.simulate_display_frame(browser.handle.into());
    cx.run_until_parked();
    browser.click(cx, "share-audio");
    browser.keys(cx, "enter");
    assert!(
        !answered(&browser, "req-1"),
        "Enter and checkbox clicks are declined while the unchecked frame is only submitted"
    );

    assert!(
        cx.simulate_drawable_presented_without_callback(browser.handle.into())
            .is_some()
    );
    browser.keys(cx, "enter");
    assert!(
        browser.host.calls().contains(&HostCall::ShareTabWith {
            tab: tab.clone(),
            request: "req-1".into(),
            shared: tab,
            audio: false,
        }),
        "once the unchecked frame presents, Enter uses audio: false even before callback delivery"
    );
}

#[gpui::test]
fn enter_in_a_foreground_prompt_never_approves_the_share_picker_underneath(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::PageUpdate {
                url: Some("https://example.com/docs/start".into()),
                ..Default::default()
            },
        },
    );
    let other = browser.new_tab(cx, "https://example.com/slides");
    browser.act(cx, Action::ActivateTab { tab: tab.clone() });
    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);

    let other_card: &'static str = Box::leak(format!("share-card:tab:{other}").into_boxed_str());
    browser.click(cx, other_card);
    browser.present(cx);
    browser.click(cx, "share-audio");
    browser.present(cx);

    browser
        .handle
        .update(cx, |view, window, cx| {
            view.confirm_close = true;
            window.refresh();
            cx.notify();
        })
        .expect("window");
    browser.keys(cx, "enter");
    assert!(
        !answered(&browser, "req-1"),
        "Enter never approves the share picker while a foreground prompt is opening above it"
    );

    browser.present(cx);
    browser.keys(cx, "enter");
    assert!(
        !answered(&browser, "req-1"),
        "Enter never approves the share picker while close-with-downloads is displayed above it"
    );

    browser.keys(cx, "escape");
    assert!(
        !answered(&browser, "req-1"),
        "Escape dismisses the foreground prompt instead of cancelling the share picker underneath"
    );
    assert!(!browser.view(cx, |view| view.confirm_close));

    browser.keys(cx, "enter");
    assert!(
        !answered(&browser, "req-1"),
        "the newly uncovered share picker waits to be presented before accepting Enter"
    );

    browser.present(cx);
    browser.act(cx, Action::ActivateTab { tab: other.clone() });
    browser.present(cx);
    browser.act(cx, Action::ActivateTab { tab: tab.clone() });
    browser.present(cx);
    browser.keys(cx, "enter");
    assert!(
        browser.host.calls().contains(&HostCall::ShareTabWith {
            tab,
            request: "req-1".into(),
            shared: other,
            audio: false,
        }),
        "covering the picker or switching tabs preserves the user's tab and audio choices"
    );
}

#[gpui::test]
fn focused_native_page_and_checkbox_focus_keep_the_share_picker_working(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::PageUpdate {
                url: Some("https://example.com/meet".into()),
                ..Default::default()
            },
        },
    );
    let other = browser.new_tab(cx, "https://example.com/notes");
    browser.act(cx, Action::ActivateTab { tab: tab.clone() });
    browser.host.set_native_views(
        tab.clone(),
        Some(ardia_engine::NativeViewHandle(
            std::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
        )),
        None,
    );
    browser.redraw(cx);
    let focused_page = browser
        .handle
        .update(cx, |view, window, cx| {
            view.natives.focus(&tab, window, cx)
                && view.natives.holds_focus(window, cx)
                && !view.focus.is_focused(window)
        })
        .expect("window");
    assert!(focused_page, "the attached native page holds focus");
    assert!(
        !cx.simulate_key_down_before_native_view(browser.handle.into(), key_down("enter", false)),
        "with no share picker open, Enter stays with the focused native page"
    );

    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);
    assert_eq!(
        browser
            .handle
            .update(cx, |_, window, _| {
                crate::media::share::shown_request(window, browser.window.as_str(), &tab)
            })
            .expect("window")
            .as_deref(),
        Some("req-1"),
        "a focused native web page never disables its own share picker"
    );
    assert!(
        cx.simulate_key_down_before_native_view(browser.handle.into(), key_down("right", false)),
        "arrow navigation is reserved ahead of a focused native page while the share picker is open"
    );
    cx.run_until_parked();
    browser.present(cx);

    let focused_checkbox = browser
        .handle
        .update(cx, |view, window, cx| {
            window.focus(&view.share_focus, cx);
            window.focus_next(cx);
            window.focus_next(cx);
            view.share_focus.contains_focused(window, cx) && !view.share_focus.is_focused(window)
        })
        .expect("window");
    assert!(focused_checkbox, "keyboard focus moved to share-audio");
    browser.present(cx);
    assert_eq!(
        browser
            .handle
            .update(cx, |_, window, _| {
                crate::media::share::shown_request(window, browser.window.as_str(), &tab)
            })
            .expect("window")
            .as_deref(),
        Some("req-1"),
        "focusing a control inside the picker never disables it"
    );

    press_key(&browser, cx, "enter");
    assert!(
        !answered(&browser, "req-1"),
        "Enter on the focused audio checkbox toggles audio instead of approving the share"
    );
    browser.present(cx);

    browser
        .handle
        .update(cx, |view, window, cx| {
            let find_focus = view.find_input.focus_handle(cx);
            window.focus(&find_focus, cx);
        })
        .expect("window");
    browser.keys(cx, "enter");
    browser.keys(cx, "escape");
    assert!(
        !answered(&browser, "req-1"),
        "Enter and Escape in an unrelated focused input never act on the share picker"
    );

    browser
        .handle
        .update(cx, |view, window, cx| {
            assert!(view.natives.focus(&tab, window, cx));
        })
        .expect("window");
    assert!(
        cx.simulate_key_down_before_native_view(browser.handle.into(), key_down("enter", false)),
        "Enter is reserved ahead of the focused native page and approves the share picker"
    );
    cx.run_until_parked();
    let calls = browser.host.calls();
    assert!(
        calls.contains(&HostCall::ShareTabWith {
            tab: tab.clone(),
            request: "req-1".into(),
            shared: other,
            audio: false,
        }),
        "{calls:?}"
    );

    assert!(browser.host.display_request(&tab).is_none());
    browser.present(cx);
    assert!(
        !cx.simulate_key_down_before_native_view(browser.handle.into(), key_down("enter", false)),
        "closing the share picker releases Enter back to the focused native page"
    );
}

#[gpui::test]
fn held_key_repeat_never_approves_the_share_picker_or_toggles_audio(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::PageUpdate {
                url: Some("https://example.com/meet".into()),
                ..Default::default()
            },
        },
    );
    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);

    {
        let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_event(key_down("enter", true));
        visual.simulate_event(key_down("escape", true));
        visual.run_until_parked();
    }
    assert!(
        !answered(&browser, "req-1"),
        "held Enter and Escape key repeats never approve or cancel the share picker"
    );

    let focused_checkbox = browser
        .handle
        .update(cx, |view, window, cx| {
            window.focus(&view.share_focus, cx);
            window.focus_next(cx);
            window.focus_next(cx);
            view.share_focus.contains_focused(window, cx) && !view.share_focus.is_focused(window)
        })
        .expect("window");
    assert!(focused_checkbox, "keyboard focus moved to share-audio");
    browser.present(cx);
    {
        let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_event(key_down("space", true));
        visual.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("space").expect("space"),
        });
        visual.run_until_parked();
    }
    browser.present(cx);

    browser
        .handle
        .update(cx, |view, window, cx| {
            window.focus(&view.focus, cx);
        })
        .expect("window");
    {
        let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_event(key_down("enter", false));
        visual.run_until_parked();
    }
    assert!(
        browser.host.calls().contains(&HostCall::ShareTabWith {
            tab: tab.clone(),
            request: "req-1".into(),
            shared: tab,
            audio: true,
        }),
        "fresh Enter approves with audio still true because held Space never toggled share-audio"
    );
}

#[gpui::test]
fn mouse_down_before_presentation_and_mouse_up_after_presentation_never_approves(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    cx.set_defers_frame_display(browser.handle.into(), true);
    let tab = browser.active();
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::PageUpdate {
                url: Some("https://example.com/docs/start".into()),
                ..Default::default()
            },
        },
    );
    let sources: Vec<crate::media::share::DisplaySource> = (0..12)
        .map(|n| crate::media::share::DisplaySource {
            id: format!("window:{n}"),
            kind: crate::media::share::SourceKind::Window,
            name: format!("Window {n}"),
            app: "Notes".into(),
            pid: None,
            width: 800.0,
            height: 600.0,
        })
        .collect();
    browser.host.set_screen_recording_allowed(true);
    browser.host.set_display_sources(sources);
    browser.host.set_display_request(
        &tab,
        crate::media::share::DisplayRequest {
            id: "req-scroll-split".into(),
            origin: "https://meet.example".into(),
            frame_origin: "https://meet.example".into(),
            audio: None,
            controller: false,
        },
    );
    let present_deferred = |cx: &mut TestAppContext| {
        browser.redraw(cx);
        cx.simulate_display_frame(browser.handle.into());
        cx.run_until_parked();
        assert!(
            cx.simulate_drawable_presented(browser.handle.into())
                .is_some()
        );
        cx.run_until_parked();
    };
    browser.redraw(cx);
    cx.executor()
        .advance_clock(crate::primitives::tokens::duration::BASE);
    present_deferred(cx);

    assert!(super::a11y_scenes_browser::press(
        cx,
        browser.handle.into(),
        gpui::accesskit::Role::RadioButton,
        "Windows"
    ));
    present_deferred(cx);

    let first = browser
        .bounds(cx, "share-card:window:0")
        .expect("window 0 visible at the top");
    let pointer = first.center();
    {
        let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_event(gpui::ScrollEvent {
            position: pointer,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-220.))),
            ..Default::default()
        });
        visual.run_until_parked();
    }
    browser.redraw(cx);
    cx.simulate_display_frame(browser.handle.into());
    cx.run_until_parked();
    let moved_under = (1..12)
        .find(|n| {
            let selector: &'static str =
                Box::leak(format!("share-card:window:{n}").into_boxed_str());
            browser
                .bounds(cx, selector)
                .is_some_and(|bounds| bounds.contains(&pointer))
        })
        .expect("scrolling moved a lower card under the pointer");

    {
        let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_event(gpui::MouseDownEvent {
            position: pointer,
            modifiers: gpui::Modifiers::none(),
            button: gpui::MouseButton::Left,
            click_count: 2,
            first_mouse: false,
        });
        visual.run_until_parked();
    }
    assert!(
        cx.simulate_drawable_presented_without_callback(browser.handle.into())
            .is_some()
    );
    {
        let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_event(gpui::MouseUpEvent {
            position: pointer,
            modifiers: gpui::Modifiers::none(),
            button: gpui::MouseButton::Left,
            click_count: 2,
        });
        visual.run_until_parked();
    }
    assert!(
        !answered(&browser, "req-scroll-split"),
        "a mouse-down before the scrolled frame presents must never share the newly displayed card on release"
    );

    double_click(&browser, cx, pointer);
    assert!(browser.host.calls().contains(&HostCall::AnswerDisplay {
        tab: tab.clone(),
        request: "req-scroll-split".into(),
        source: Some(format!("window:{moved_under}")),
        audio: false,
    }));

    browser.host.set_display_request(&tab, display_request());
    browser.redraw(cx);
    cx.executor()
        .advance_clock(crate::primitives::tokens::duration::BASE);
    present_deferred(cx);

    let mut replacement = display_request();
    replacement.id = "req-2".into();
    browser.host.set_display_request(&tab, replacement);
    browser.redraw(cx);
    cx.executor()
        .advance_clock(crate::primitives::tokens::duration::BASE);
    browser.redraw(cx);
    cx.simulate_display_frame(browser.handle.into());
    cx.run_until_parked();

    let confirm_at = browser
        .bounds(cx, "share-confirm")
        .expect("Share button")
        .center();
    {
        let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_event(gpui::MouseDownEvent {
            position: confirm_at,
            modifiers: gpui::Modifiers::none(),
            button: gpui::MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        });
        visual.run_until_parked();
    }
    assert!(
        cx.simulate_drawable_presented_without_callback(browser.handle.into())
            .is_some()
    );
    {
        let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_event(gpui::MouseUpEvent {
            position: confirm_at,
            modifiers: gpui::Modifiers::none(),
            button: gpui::MouseButton::Left,
            click_count: 1,
        });
        visual.run_until_parked();
    }
    assert!(
        !answered(&browser, "req-1") && !answered(&browser, "req-2"),
        "pressing Share before req-2 presents must never approve req-2 on release"
    );

    browser.click(cx, "share-confirm");
    assert!(answered(&browser, "req-2"));
}

#[gpui::test]
fn enter_does_nothing_for_a_first_request_not_yet_presented(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::PageUpdate {
                url: Some("https://example.com/docs/start".into()),
                ..Default::default()
            },
        },
    );
    browser.present(cx);
    browser.host.set_display_request(&tab, display_request());
    browser.keys(cx, "enter");
    assert!(!answered(&browser, "req-1"));
    browser.present(cx);
    browser.keys(cx, "enter");
    assert!(answered(&browser, "req-1"));
}

fn picker_whose_display_is_never_reported(cx: &mut TestAppContext) -> (Browser, TabId) {
    let browser = Browser::open(cx);
    cx.set_defers_frame_display(browser.handle.into(), true);
    let tab = browser.active();
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::PageUpdate {
                url: Some("https://example.com/docs/start".into()),
                ..Default::default()
            },
        },
    );
    browser.host.set_display_request(&tab, display_request());
    browser.redraw(cx);
    cx.executor()
        .advance_clock(crate::primitives::tokens::duration::BASE);
    browser.redraw(cx);
    (browser, tab)
}

#[gpui::test]
fn escape_closes_a_picker_whose_display_is_never_reported(cx: &mut TestAppContext) {
    let (browser, _) = picker_whose_display_is_never_reported(cx);
    browser.keys(cx, "escape");
    assert!(!answered(&browser, "req-1"), "it was only just drawn");
    cx.executor()
        .advance_clock(crate::media::share::CANCEL_WITHOUT_DISPLAY);
    browser.keys(cx, "enter");
    browser.click(cx, "share-confirm");
    assert!(
        !answered(&browser, "req-1"),
        "nothing is ever shared from a picker that may not be on screen"
    );
    browser.keys(cx, "escape");
    assert!(answered(&browser, "req-1"));
}

#[gpui::test]
fn cancel_closes_a_picker_whose_display_is_never_reported_but_not_its_replacement(
    cx: &mut TestAppContext,
) {
    let (browser, tab) = picker_whose_display_is_never_reported(cx);
    browser.click(cx, "share-cancel");
    assert!(!answered(&browser, "req-1"), "it was only just drawn");
    cx.executor()
        .advance_clock(crate::media::share::CANCEL_WITHOUT_DISPLAY);
    browser
        .host
        .set_display_request(&tab, display_request_as("req-2"));
    browser.redraw(cx);
    cx.executor()
        .advance_clock(crate::primitives::tokens::duration::BASE);
    browser.redraw(cx);
    browser.click(cx, "share-cancel");
    assert!(!answered(&browser, "req-2"), "the wait starts over");
    cx.executor()
        .advance_clock(crate::media::share::CANCEL_WITHOUT_DISPLAY);
    browser.click(cx, "share-cancel");
    assert!(answered(&browser, "req-2"));
}

#[gpui::test]
fn the_share_and_cancel_buttons_do_nothing_for_a_request_not_yet_presented(
    cx: &mut TestAppContext,
) {
    let sharing = crate::tests::sharing::on("share-button-unpresented");
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::PageUpdate {
                url: Some("https://example.com/docs/start".into()),
                ..Default::default()
            },
        },
    );
    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);
    let _ = sharing.taken("shares_picked_tab");
    browser
        .host
        .set_display_request(&tab, display_request_as("req-2"));
    browser.click(cx, "share-confirm");
    browser.click(cx, "share-cancel");
    assert!(!answered(&browser, "req-2"));
    assert_eq!(sharing.taken("shares_picked_tab"), 0);
    browser.present(cx);
    browser.click(cx, "share-confirm");
    assert!(answered(&browser, "req-2"));
    assert_eq!(sharing.taken("shares_picked_tab"), 1);
}

#[gpui::test]
fn switching_to_a_tab_with_a_picker_requires_presentation_before_enter_approves_it(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let second = browser.new_tab(cx, "https://docs.example/notes");
    for tab in [&first, &second] {
        browser.act(
            cx,
            Action::UpdatePage {
                tab: tab.clone(),
                update: ardia_state::PageUpdate {
                    url: Some("https://example.com/docs/start".into()),
                    ..Default::default()
                },
            },
        );
    }
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    browser.host.set_display_request(&first, display_request());
    browser
        .host
        .set_display_request(&second, display_request_as("req-2"));
    browser.present(cx);
    browser.act(cx, Action::ActivateTab { tab: second });
    browser.keys(cx, "enter");
    assert!(!answered(&browser, "req-2"));
    browser.present(cx);
    browser.keys(cx, "enter");
    assert!(answered(&browser, "req-2"));
}

#[gpui::test]
fn closing_a_tab_with_its_picker_on_screen_forgets_the_shown_request(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    let other = browser.new_tab(cx, "https://docs.example/notes");
    browser.act(cx, Action::ActivateTab { tab: tab.clone() });
    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);
    assert_eq!(
        browser
            .handle
            .update(cx, |_, window, _| {
                crate::media::share::shown_request(window, browser.window.as_str(), &tab)
            })
            .expect("window")
            .as_deref(),
        Some("req-1")
    );
    browser.act(
        cx,
        Action::CloseTabs {
            tabs: vec![tab.clone()],
            last_closes_window: false,
        },
    );
    browser.act(cx, Action::ActivateTab { tab: other });
    browser.present(cx);
    assert_eq!(
        browser
            .handle
            .update(cx, |_, window, _| {
                crate::media::share::shown_request(window, browser.window.as_str(), &tab)
            })
            .expect("window"),
        None
    );
}

#[gpui::test]
fn enter_shares_this_tab_which_is_picked_first(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.update_page(
        cx,
        &tab,
        ardia_state::PageUpdate {
            url: Some("https://example.com/docs/start".into()),
            ..Default::default()
        },
    );
    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);
    browser.keys(cx, "enter");
    assert!(
        browser
            .host
            .calls()
            .iter()
            .any(|call| matches!(call, HostCall::ShareTabWith { shared, request, .. } if *shared == tab && request == "req-1"))
    );
}

#[gpui::test]
fn a_webkit_page_asking_to_share_is_offered_no_tabs(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.update_page(
        cx,
        &tab,
        ardia_state::PageUpdate {
            url: Some("https://example.com/docs/start".into()),
            ..Default::default()
        },
    );
    browser.act(
        cx,
        Action::SetEngine {
            tab: tab.clone(),
            engine: Some(ardia_state::model::PageEngine::Webkit),
        },
    );
    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);
    browser.keys(cx, "enter");
    assert!(
        !browser
            .host
            .calls()
            .iter()
            .any(|call| matches!(call, HostCall::ShareTabWith { .. }))
    );
}

#[gpui::test]
fn the_share_picker_offers_no_webkit_tab_to_share(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let asking = browser.active();
    let chromium = browser.new_tab(cx, "https://docs.example/notes");
    let webkit = browser.new_tab(cx, "https://video.example/watch");
    for tab in [&asking, &chromium, &webkit] {
        browser.update_page(
            cx,
            tab,
            ardia_state::PageUpdate {
                url: Some(
                    browser
                        .state()
                        .tab(tab.as_str())
                        .map(|t| t.url.clone())
                        .filter(|url| url.starts_with("https:"))
                        .unwrap_or_else(|| "https://meet.example/room".into()),
                ),
                ..Default::default()
            },
        );
    }
    browser.act(
        cx,
        Action::SetEngine {
            tab: webkit.clone(),
            engine: Some(ardia_state::model::PageEngine::Webkit),
        },
    );
    browser.activate_tab(cx, &asking);
    browser.host.set_display_request(&asking, display_request());
    browser.redraw(cx);
    let card = |tab: &TabId| -> &'static str {
        Box::leak(format!("share-card:tab:{tab}").into_boxed_str())
    };
    assert!(browser.bounds(cx, "share-picker").is_some());
    assert!(browser.bounds(cx, card(&asking)).is_some());
    assert!(browser.bounds(cx, card(&chromium)).is_some());
    assert!(
        browser.bounds(cx, card(&webkit)).is_none(),
        "a tab whose page is in WebKit can't be captured, so it gets no card"
    );
}

fn click_share_segment(browser: &Browser, cx: &mut TestAppContext, index: usize) {
    let strip = browser.drawn(cx, "share-segments");
    let third = strip.size.width / 3.0;
    let point = gpui::point(
        strip.origin.x + third * (index as f32 + 0.5),
        strip.center().y,
    );
    browser.click_at(cx, point);
}

#[gpui::test]
fn native_display_picker_offers_window_and_screen_cards_without_screen_recording(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.host.set_native_display_picker(true);
    let mut request = display_request();
    request.audio = Some(crate::media::share::AudioOffer {
        tab: true,
        screen: true,
        window: Some("application".into()),
    });
    browser.host.set_display_request(&tab, request.clone());
    browser.present(cx);

    click_share_segment(&browser, cx, 1);
    browser.present(cx);
    assert!(browser.bounds(cx, "share-card:window:pick").is_some());
    assert!(browser.bounds(cx, "share-open-settings").is_none());
    assert_eq!(browser.host.display_sources_calls(), 0);
    assert_eq!(browser.host.display_thumbnails_calls(), 0);
    browser.keys(cx, "enter");
    let first_request = request.id.clone();
    assert!(browser.host.calls().contains(&HostCall::AnswerDisplay {
        tab: tab.clone(),
        request: first_request,
        source: Some(crate::media::share::NATIVE_WINDOW_PICK.into()),
        audio: false,
    }));

    request.id = "req-2".into();
    browser.host.set_display_request(&tab, request);
    browser.present(cx);
    click_share_segment(&browser, cx, 2);
    browser.present(cx);
    assert!(browser.bounds(cx, "share-card:screen:pick").is_some());
    assert!(browser.bounds(cx, "share-open-settings").is_none());
    assert_eq!(browser.host.display_sources_calls(), 0);
    assert_eq!(browser.host.display_thumbnails_calls(), 0);
    browser.keys(cx, "enter");
    assert!(browser.host.calls().contains(&HostCall::AnswerDisplay {
        tab,
        request: "req-2".into(),
        source: Some(crate::media::share::NATIVE_SCREEN_PICK.into()),
        audio: false,
    }));
}

#[gpui::test]
fn without_native_display_picker_windows_and_screen_show_permission_notice(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.host.set_native_display_picker(false);
    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);

    click_share_segment(&browser, cx, 1);
    browser.present(cx);
    assert!(browser.bounds(cx, "share-open-settings").is_some());
    assert!(browser.bounds(cx, "share-card:window:pick").is_none());

    click_share_segment(&browser, cx, 2);
    browser.present(cx);
    assert!(browser.bounds(cx, "share-open-settings").is_some());
    assert!(browser.bounds(cx, "share-card:screen:pick").is_none());
}

#[gpui::test]
fn a_mouse_click_on_open_system_settings_asks_for_screen_recording(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.host.set_native_display_picker(false);
    browser.host.set_display_request(&tab, display_request());
    browser.present(cx);
    click_share_segment(&browser, cx, 1);
    browser.present(cx);
    let link = browser.drawn(cx, "share-open-settings");
    browser.click_at(cx, link.center());
    browser.present(cx);
    assert_eq!(browser.host.recording_requests(), 1);
}

fn scratch_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ardia-ui-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::canonicalize(dir).unwrap()
}

fn drop_paths(cx: &mut TestAppContext, paths: &[std::path::PathBuf]) -> Vec<String> {
    let browser = Browser::open(cx);
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    let at = gpui::point(gpui::px(600.), gpui::px(400.));
    let paths = gpui::ExternalPaths(paths.iter().cloned().collect());
    visual.simulate_event(gpui::FileDropEvent::Entered {
        position: at,
        paths,
    });
    visual.simulate_event(gpui::FileDropEvent::Pending { position: at });
    visual.simulate_event(gpui::FileDropEvent::Submit { position: at });
    visual.run_until_parked();
    browser
        .host
        .calls()
        .iter()
        .filter_map(|call| match call {
            HostCall::InstallCrx { path, .. } => Some(path.clone()),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn a_crx_dropped_on_the_window_installs_it(cx: &mut TestAppContext) {
    let crx = scratch_dir("crx-drop").join("blocker.crx");
    std::fs::write(&crx, b"Cr24").unwrap();
    assert_eq!(
        drop_paths(cx, std::slice::from_ref(&crx)),
        vec![crx.to_string_lossy().into_owned()]
    );
}

#[gpui::test]
fn a_drop_installs_nothing_unless_every_file_is_a_crx_on_disk(cx: &mut TestAppContext) {
    let root = scratch_dir("crx-refused");
    let crx = root.join("blocker.crx");
    std::fs::write(&crx, b"Cr24").unwrap();
    let page = root.join("page.html");
    std::fs::write(&page, b"<p>").unwrap();
    let folder = root.join("folder.crx");
    std::fs::create_dir(&folder).unwrap();
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut refused: Vec<Vec<std::path::PathBuf>> = vec![
        vec![crx, page],
        vec![root.join("missing.crx")],
        vec![folder],
        vec![std::path::PathBuf::from("relative.crx")],
        vec![],
    ];
    #[cfg(unix)]
    let socket = root.join("socket.crx");
    #[cfg(unix)]
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    #[cfg(unix)]
    refused.push(vec![socket]);
    for paths in refused {
        assert!(
            drop_paths(cx, &paths).is_empty(),
            "{paths:?} installed something"
        );
    }
}

#[gpui::test]
fn the_sidebar_players_glass_shadow_is_not_cut_at_the_card(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    gpui::VisualTestContext::from_window(browser.handle.into(), cx).composite_mac_glass(true);
    crate::look::note_liquid_glass_available(true);
    browser.patch(
        cx,
        ardia_state::settings::SettingsPatch::new().set("interfaceStyle", "glass"),
    );
    let first = browser.active();
    let music = browser.new_tab(cx, "https://music.example.com/play");
    browser.activate_tab(cx, &music);
    browser
        .host
        .set_now_playing(&music, Some(playing()), crate::media::mini_player::now_ms());
    browser.activate_tab(cx, &first);
    browser.redraw(cx);
    let card = browser.drawn(cx, "sidebar-player");
    cx.in_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        let scene = window.rendered_scene();
        let near = |a: f32, b: f32| (a - b).abs() <= 1.0;
        let around: Vec<_> = scene
            .shadows
            .iter()
            .filter(|shadow| {
                !shadow.inset.as_bool()
                    && near(
                        shadow.shape_bounds.origin.x.0 / scale,
                        f32::from(card.origin.x),
                    )
                    && near(
                        shadow.shape_bounds.size.width.0 / scale,
                        f32::from(card.size.width),
                    )
                    && near(
                        shadow.shape_bounds.origin.y.0 / scale,
                        f32::from(card.origin.y),
                    )
            })
            .collect();
        assert!(!around.is_empty(), "the player's glass casts a shadow");
        for shadow in around {
            let mask = shadow.content_mask.bounds;
            let shape = shadow.shape_bounds;
            let ends = |b: gpui::Bounds<gpui::ScaledPixels>| {
                (
                    b.origin.x.0 + b.size.width.0,
                    b.origin.y.0 + b.size.height.0,
                )
            };
            let (mask_right, mask_bottom) = ends(mask);
            let (shape_right, shape_bottom) = ends(shape);
            assert!(
                mask.origin.x.0 < shape.origin.x.0
                    && mask.origin.y.0 < shape.origin.y.0
                    && mask_right > shape_right
                    && mask_bottom > shape_bottom,
                "the shadow is masked to the card itself: mask {mask:?}, card {shape:?}"
            );
        }
    });
}

#[gpui::test]
fn the_sidebar_players_close_button_sits_concentric_in_the_cards_corner(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let music = browser.new_tab(cx, "https://music.example.com/play");
    browser.activate_tab(cx, &music);
    browser
        .host
        .set_now_playing(&music, Some(playing()), crate::media::mini_player::now_ms());
    browser.activate_tab(cx, &first);
    browser.redraw(cx);
    let card = browser.drawn(cx, "sidebar-player");
    let close = browser.drawn(cx, "sidebar-player-close");
    let top = f32::from(close.origin.y - card.origin.y);
    let right = f32::from((card.origin.x + card.size.width) - (close.origin.x + close.size.width));
    let slot = browser.drawn(cx, "sidebar-player-close-slot");
    assert!(
        close.origin.x >= slot.origin.x,
        "the close button stays inside its slot, clear of the title: {close:?} in {slot:?}"
    );
    let want = crate::media::sidebar_player::close_corner_inset();
    assert!(
        (top - want).abs() < 0.5 && (right - want).abs() < 0.5,
        "close button insets: top {top}, right {right}, want {want} on both"
    );
}

fn meet_call() -> NowPlaying {
    NowPlaying::sanitized(&serde_json::json!({
        "title": "Meet - abc-defg-hij",
        "playbackState": "playing",
        "position": 0.0,
        "duration": null,
        "playbackRate": 1.0,
        "timestamp": crate::media::mini_player::now_ms(),
        "hasVideo": true,
        "actions": [],
        "controllable": true,
    }))
    .expect("a report")
}

fn on_a_call(browser: &Browser, tab: &ardia_state::TabId) {
    browser.host.set_media_access(
        tab,
        crate::host_data::MediaCapture {
            camera: true,
            microphone: true,
            screen: false,
        },
    );
}

#[gpui::test]
fn a_call_card_trades_pause_and_skips_for_the_tabs_mute(cx: &mut TestAppContext) {
    let sharing = super::page_chrome_counts::sharing_on("call-card");
    let browser = Browser::open(cx);
    let first = browser.active();
    let meet = browser.new_tab(cx, "https://meet.google.com/abc-defg-hij");
    browser.activate_tab(cx, &meet);
    on_a_call(&browser, &meet);
    browser.host.set_now_playing(
        &meet,
        Some(meet_call()),
        crate::media::mini_player::now_ms(),
    );
    browser.activate_tab(cx, &first);
    browser.redraw(cx);
    assert!(browser.bounds(cx, "sidebar-player").is_some());
    let profile = browser.profile();
    let key = format!("sidebar-player:{}:{}", browser.window, profile);
    for gone in ["back", "ahead", "play:true", "play:false"] {
        assert!(
            browser.bounds(cx, leak(format!("{key}:{gone}"))).is_none(),
            "a call has no {gone} button"
        );
    }
    browser.click(cx, leak(format!("{key}:call-mute")));
    let state = browser.state();
    let tab = state.tab(meet.as_str()).expect("the call's tab");
    assert!(
        ardia_state::mute::silenced(&state, tab),
        "the call card's button mutes the tab"
    );
    assert!(
        !browser
            .host
            .calls()
            .iter()
            .any(|call| matches!(call, HostCall::MediaAction { .. })),
        "the call is never paused or skipped"
    );
    let taken = super::page_chrome_counts::taken(&sharing);
    assert_eq!(taken("media_card_call_mutes"), 1);
}

#[gpui::test]
fn a_live_stream_sharing_the_screen_keeps_its_playback_controls(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let radio = browser.new_tab(cx, "https://radio.example.com/live");
    browser.activate_tab(cx, &radio);
    browser.host.set_media_access(
        &radio,
        crate::host_data::MediaCapture {
            camera: false,
            microphone: false,
            screen: true,
        },
    );
    let mut stream = meet_call();
    stream.actions = vec!["play".into(), "pause".into()];
    browser
        .host
        .set_now_playing(&radio, Some(stream), crate::media::mini_player::now_ms());
    browser.activate_tab(cx, &first);
    browser.redraw(cx);
    let profile = browser.profile();
    let key = format!("sidebar-player:{}:{}", browser.window, profile);
    for kept in ["play:true", "play:false", "back", "ahead"] {
        assert!(
            browser.bounds(cx, leak(format!("{key}:{kept}"))).is_some(),
            "a live stream keeps its {kept} button"
        );
    }
    assert!(
        browser
            .bounds(cx, leak(format!("{key}:call-mute")))
            .is_none()
    );
}

#[gpui::test]
fn a_pinned_calls_hover_player_shows_mute_not_pause_or_skips(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let meet = browser.new_tab(cx, "https://meet.google.com/abc-defg-hij");
    browser.new_tab(cx, "https://example.org/");
    browser.set_pin(cx, &meet, Some(TabPin::TILE));
    on_a_call(&browser, &meet);
    browser.host.set_now_playing(
        &meet,
        Some(meet_call()),
        crate::media::mini_player::now_ms(),
    );
    browser.settle_rows(cx);
    let tile = browser.drawn(cx, leak(format!("tile:{}", meet.as_str())));
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(tile.center(), None, gpui::Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_move(
        tile.center() + gpui::point(gpui::px(2.), gpui::px(0.)),
        None,
        gpui::Modifiers::none(),
    );
    let mut waited = 0;
    while visual.debug_bounds("mini-player").is_none() {
        visual
            .executor()
            .advance_clock(std::time::Duration::from_millis(10));
        visual.run_until_parked();
        waited += 10;
        assert!(
            waited < 3000,
            "the hover player shows once the pointer rests"
        );
    }
    let key = format!("mini:{}:{}", browser.window, meet);
    assert!(
        visual
            .debug_bounds(leak(format!("{key}:call-mute")))
            .is_some(),
        "the call's hover player offers the tab's mute"
    );
    for gone in ["back", "play", "ahead"] {
        assert!(
            visual.debug_bounds(leak(format!("{key}:{gone}"))).is_none(),
            "a call's hover player has no {gone} button"
        );
    }
}

fn card_glass(browser: &Browser, cx: &mut TestAppContext) -> Vec<u64> {
    cx.in_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        let radius = ardia_theme::tokens::radius::card() * scale;
        window
            .rendered_scene()
            .liquid_glass_regions
            .iter()
            .filter(|region| {
                (region.corner_radius.0 - radius).abs() < 0.5
                    && (region.alpha - crate::primitives::glass::CONTROL_GLASS_STRENGTH).abs()
                        < 1e-3
                    && (region.bounds.size.height.0 / scale
                        - crate::media::sidebar_player::ROW_HEIGHT)
                        .abs()
                        < 0.5
            })
            .map(|region| region.id)
            .collect()
    })
}

fn swipe_step(
    at: gpui::Point<gpui::Pixels>,
    dx: f32,
    phase: gpui::ScrollPhase,
) -> gpui::ScrollEvent {
    gpui::ScrollEvent {
        position: at,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(dx), gpui::px(0.))),
        gesture_phase: phase,
        ..gpui::ScrollEvent::default()
    }
}

#[gpui::test]
fn the_shared_cards_glass_stays_one_native_view_through_a_space_swipe(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    gpui::VisualTestContext::from_window(browser.handle.into(), cx).composite_mac_glass(true);
    crate::look::note_liquid_glass_available(true);
    browser.patch(
        cx,
        ardia_state::settings::SettingsPatch::new()
            .set("interfaceStyle", "glass")
            .set("playingNowAcrossProfiles", true),
    );
    let first = browser.active();
    let music = browser.new_tab(cx, "https://music.example.com/play");
    browser.activate_tab(cx, &music);
    browser
        .host
        .set_now_playing(&music, Some(playing()), crate::media::mini_player::now_ms());
    browser.activate_tab(cx, &first);
    browser.create_profile(cx, "Work", Some(ardia_theme::ProfileColor::Green));
    crate::sidebar::motion_clock::step_by_hand();
    browser.redraw(cx);
    browser.settle_rows(cx);
    let window = browser.window.as_str().to_owned();
    let position = || {
        crate::sidebar::pager::with_pager(&window, |pager| {
            pager.position(crate::sidebar::motion_clock::now())
        })
    };
    let resting = card_glass(&browser, cx);
    assert_eq!(resting.len(), 1, "one card glass at rest: {resting:?}");
    let id = resting[0];
    assert!(position().abs() < 1e-3);

    let sidebar = browser.drawn(cx, "sidebar");
    let at = sidebar.center();
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(at, None, gpui::Modifiers::none());
    visual.simulate_event(swipe_step(at, 0.0, gpui::ScrollPhase::Began));
    let mut seen = Vec::new();
    for _ in 0..400 {
        crate::sidebar::motion_clock::advance(std::time::Duration::from_millis(8));
        let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_event(swipe_step(at, -4.0, gpui::ScrollPhase::Changed));
        visual.run_until_parked();
        let now = position();
        let glass = card_glass(&browser, cx);
        assert_eq!(
            glass,
            vec![id],
            "the card keeps one native glass view at position {now}"
        );
        seen.push(now);
        if now >= 1.0 {
            break;
        }
    }
    assert!(
        seen.iter().any(|p| (0.45..0.5).contains(p))
            && seen.iter().any(|p| (0.5..0.55).contains(p)),
        "the swipe is filmed on both sides of the handover: {seen:?}"
    );
    assert!(seen.last().is_some_and(|p| *p >= 0.95), "{seen:?}");

    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_event(swipe_step(at, 0.0, gpui::ScrollPhase::Ended));
    visual.run_until_parked();
    for _ in 0..90 {
        crate::sidebar::motion_clock::advance(std::time::Duration::from_millis(16));
        let glass = card_glass(&browser, cx);
        assert_eq!(
            glass,
            vec![id],
            "the card keeps its glass as the page settles"
        );
    }
    crate::sidebar::motion_clock::run_freely();
    assert_ne!(
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .profile_id,
        browser.state().profile_order[0],
        "the swipe lands on the next space"
    );
}

fn card_and_room(
    browser: &Browser,
    cx: &mut TestAppContext,
) -> (gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>) {
    let card = browser.drawn(cx, "sidebar-player");
    let room = browser.drawn(cx, "sidebar-player-room");
    (card, room)
}

fn assert_card_on_room(
    card: gpui::Bounds<gpui::Pixels>,
    room: gpui::Bounds<gpui::Pixels>,
    when: &str,
) {
    let near = |a: gpui::Pixels, b: gpui::Pixels| (f32::from(a) - f32::from(b)).abs() < 0.5;
    assert!(
        near(card.top(), room.top()) && near(card.bottom(), room.bottom()),
        "{when}: the card {card:?} sits on its room {room:?}"
    );
}

#[gpui::test]
fn moving_new_tab_to_the_top_moves_the_docked_shared_card_on_that_same_frame(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    browser.patch(
        cx,
        ardia_state::settings::SettingsPatch::new()
            .set("playingNowAcrossProfiles", true)
            .set("newTabButtonPosition", "bottom"),
    );
    let first = browser.active();
    let music = browser.new_tab(cx, "https://music.example.com/play");
    for n in 0..30 {
        browser.new_tab(cx, &format!("https://example.com/{n}"));
    }
    browser.activate_tab(cx, &music);
    browser
        .host
        .set_now_playing(&music, Some(playing()), crate::media::mini_player::now_ms());
    browser.activate_tab(cx, &first);
    browser.create_profile(cx, "Work", Some(ardia_theme::ProfileColor::Green));
    browser.redraw(cx);
    browser.settle_rows(cx);
    browser.redraw(cx);
    let (card, room) = card_and_room(&browser, cx);
    let new_tab = browser.drawn(cx, "new-tab-row");
    assert!(
        new_tab.top() >= card.bottom(),
        "the new tab row is docked under the card: {new_tab:?} under {card:?}"
    );
    assert_card_on_room(card, room, "docked at the bottom");

    browser.patch(
        cx,
        ardia_state::settings::SettingsPatch::new().set("newTabButtonPosition", "top"),
    );
    let (moved, room) = card_and_room(&browser, cx);
    assert!(
        moved.top() > card.top(),
        "the card drops into the room the new tab row left: {moved:?} from {card:?}"
    );
    assert_card_on_room(
        moved,
        room,
        "the first frame after New Tab moves to the top",
    );
}

#[gpui::test]
fn the_share_bar_offers_share_this_tab_instead_only_for_a_switchable_share(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    let capturer = browser.new_tab(cx, "https://meet.example/room");
    let shared = browser.new_tab(cx, "https://docs.example/");
    browser.activate_tab(cx, &tab);
    for switchable in [true, false] {
        browser.host.set_share_bar(
            &tab,
            &capturer,
            crate::media::share::TabShare {
                id: 1,
                switchable,
                captured: shared.clone(),
                origin: "https://meet.example".into(),
                dismissed: Default::default(),
            },
        );
        for _ in 0..3 {
            browser.redraw(cx);
        }
        assert!(browser.bounds(cx, "share-bar").is_some());
        assert_eq!(browser.bounds(cx, "share-instead").is_some(), switchable);
    }
}
