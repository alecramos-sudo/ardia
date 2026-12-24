use std::sync::Arc;

use ardia_app::{AppCoordinator, CoordinatorConfig};
use ardia_engine::mock::MockCall;
use ardia_engine::{BrowserEngine, EngineEvent, MockBrowserEngine, PageMessage, TabCommand};
use ardia_state::actions::{Action, NewTab};
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::windows::WindowKind;
use ardia_state::{BrowserState, BrowserStore};
use ardia_ui::UiHost;
use ardia_ui::media::session::MediaAction;
use serde_json::json;

fn pump(app: &AppCoordinator) {
    for _ in 0..12 {
        if app.pump().rounds == 0 {
            break;
        }
    }
}

fn now_playing(
    tab: ardia_engine::EngineTabId,
    frame: &str,
    main: bool,
    title: &str,
) -> EngineEvent {
    EngineEvent::PageMessage {
        tab,
        message: PageMessage {
            kind: "nowPlaying".into(),
            json: json!({
                "title": title,
                "playbackState": "playing",
                "position": 1,
                "duration": 100,
                "controllable": true,
                "actions": ["play", "pause"],
            })
            .to_string(),
            frame_id: frame.into(),
            main_frame: main,
            origin: Some("https://media.example".into()),
        },
    }
}

#[test]
fn only_the_main_or_the_routed_frame_holds_the_media_card_and_gets_play() {
    let engine = Arc::new(MockBrowserEngine::started());
    let store = Arc::new(BrowserStore::in_memory(
        BrowserState::from_session(
            SessionData::fresh(LoadOptions::default()),
            1_795_000_000_000,
        ),
        IdGen::with_launch("media-routing"),
    ));
    let shared: Arc<dyn BrowserEngine> = engine.clone();
    let app = AppCoordinator::new(store, shared, CoordinatorConfig::default());
    app.set_waker(|| {});
    app.start();
    pump(&app);
    let window = app
        .dispatch_action(Action::OpenWindow {
            kind: WindowKind::Main,
            profile: None,
            url: None,
            frame: None,
        })
        .expect("a window opens")
        .window
        .expect("a window");
    app.dispatch_action(Action::NewTab {
        window: window.clone(),
        tab: NewTab {
            url: Some("https://media.example/".into()),
            ..NewTab::default()
        },
    })
    .expect("a tab opens");
    pump(&app);
    let tab = app
        .store()
        .snapshot()
        .active_tab(window.as_str())
        .map(|t| t.id.clone())
        .expect("an active tab");
    let engine_tab = app.engine_tab(&tab).expect("the tab is live");

    engine.emit(now_playing(engine_tab, "ad-frame", false, "an ad"));
    pump(&app);
    assert!(
        app.media_session(&tab).is_none(),
        "a subframe the media session doesn't route to can't take the card"
    );

    engine.set_media_session_frame(engine_tab, Some("player-frame"));
    engine.emit(now_playing(engine_tab, "player-frame", false, "the player"));
    pump(&app);
    assert_eq!(
        app.media_session(&tab).map(|s| s.now.title),
        Some("the player".to_owned())
    );

    engine.set_media_session_frame(engine_tab, Some("ad-frame"));
    engine.take_calls();
    app.send(ardia_ui::HostCommand::Media(
        tab.clone(),
        MediaAction::Toggle,
    ));
    pump(&app);
    let calls = engine.take_calls();
    let granted = calls
        .iter()
        .any(|call| matches!(call, MockCall::Tab(_, TabCommand::GrantMediaPlay { .. })));
    let targets: Vec<String> = calls
        .into_iter()
        .filter_map(|call| match call {
            MockCall::Tab(_, TabCommand::CallFrame { frame, kind, .. }) if kind == "media" => {
                Some(frame)
            }
            MockCall::Tab(_, TabCommand::GrantMediaPlay { frame }) => Some(frame),
            _ => None,
        })
        .collect();
    assert!(!targets.is_empty(), "the command reached a frame");
    assert!(
        targets.iter().all(|frame| frame == "ad-frame"),
        "the command re-picks the routed frame first: {targets:?}"
    );
    assert!(
        !granted,
        "pausing a playing frame never grants user activation"
    );

    engine.set_media_session_frame(engine_tab, Some("gone-frame"));
    engine.emit(now_playing(engine_tab, "ad-frame", false, "an ad"));
    pump(&app);
    engine.take_calls();
    app.send(ardia_ui::HostCommand::Media(tab, MediaAction::Toggle));
    pump(&app);
    let stale: Vec<MockCall> = engine
        .take_calls()
        .into_iter()
        .filter(|call| {
            matches!(
                call,
                MockCall::Tab(
                    _,
                    TabCommand::CallFrame { .. } | TabCommand::CallPage { .. }
                ) | MockCall::Tab(_, TabCommand::GrantMediaPlay { .. })
            )
        })
        .collect();
    assert!(
        stale.is_empty(),
        "a card action with no current target is dropped, never sent to the main document: {stale:?}"
    );
    app.begin_shutdown();
}
