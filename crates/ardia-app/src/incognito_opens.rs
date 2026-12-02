use std::sync::Arc;
use std::time::Duration;

use ardia_state::client_sites::{
    ClientSiteGroup, ClientSitesNote, ClientSitesNotes, read_client_sites,
};
use ardia_state::shopify_preview::{
    THEME_PROBE, incognito_url, is_web_page, preview_theme_in_url, read_rendered_theme,
};
use ardia_state::{Action, TabId};
use ardia_ui::UiHost as _;

use crate::coordinator::AppCoordinator;

pub const THEME_PROBE_DEADLINE: Duration = Duration::from_secs(1);

static CLIENT_SITES_NOTES: ClientSitesNotes = ClientSitesNotes::new();

impl AppCoordinator {
    pub(crate) fn client_site_groups(&self) -> Arc<Vec<ClientSiteGroup>> {
        let Some(dir) = self.config.data_dir.as_deref() else {
            return Arc::default();
        };
        let read = read_client_sites(dir);
        match CLIENT_SITES_NOTES.note(&read) {
            Some(ClientSitesNote::Missing) => {
                log::info!("no client-sites.json; the private window's bar lists no client sites")
            }
            Some(ClientSitesNote::Unreadable) => {
                log::warn!(
                    "client-sites.json is unreadable; the private window's bar lists no client sites"
                );
                ardia_telemetry::counts::count("client_sites_unreadable");
            }
            None => {}
        }
        Arc::new(read.into_groups())
    }

    pub(crate) fn open_page_in_incognito(&self, tab: TabId) {
        self.open_page_in_incognito_within(tab, THEME_PROBE_DEADLINE);
    }

    fn open_page_in_incognito_within(&self, tab: TabId, deadline: Duration) {
        let state = self.store().snapshot();
        let Some(source) = state.tab(tab.as_str()) else {
            return;
        };
        if source.profile_id.is_incognito() || !is_web_page(&source.url) {
            return;
        }
        let url = source.url.clone();
        if preview_theme_in_url(&url).is_some() {
            let kept = incognito_url(&url, None);
            self.dispatch(Action::OpenInIncognito {
                tab,
                url: kept.url,
                preview: kept.preview,
            });
            return;
        }
        let read = self.evaluate_page_within(&tab, THEME_PROBE, deadline);
        let me = self.weak();
        self.spawn(async move {
            let theme = read.await.as_ref().and_then(read_rendered_theme);
            let Some(me) = me.upgrade() else {
                return;
            };
            let same_page = me
                .store()
                .snapshot()
                .tab(tab.as_str())
                .is_some_and(|t| t.url == url);
            let chosen = incognito_url(&url, theme.as_ref().filter(|_| same_page));
            me.dispatch(Action::OpenInIncognito {
                tab,
                url: chosen.url,
                preview: chosen.preview,
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use ardia_engine::MockBrowserEngine;
    use ardia_engine::mock_gate::HeldKind;
    use ardia_state::windows::WindowKind;
    use ardia_state::{Action, TabId, WindowId};
    use serde_json::{Value, json};

    use crate::coordinator::{AppCoordinator, CoordinatorConfig};

    const SHOP: &str = "https://shop.example.com/collections/gifts";

    fn app_at(url: &str) -> (Arc<AppCoordinator>, Arc<MockBrowserEngine>, TabId) {
        use ardia_state::persistence::session::{LoadOptions, SessionData};
        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_state::BrowserState::from_session(
                SessionData::fresh(LoadOptions::default()),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch("incognito"),
        ));
        let mock = Arc::new(MockBrowserEngine::started());
        let engine: Arc<dyn ardia_engine::BrowserEngine> = mock.clone();
        let app = AppCoordinator::new(store, engine, CoordinatorConfig::default());
        app.start();
        app.pump();
        let window = app
            .dispatch_action(Action::OpenWindow {
                kind: WindowKind::Main,
                profile: None,
                url: Some(url.into()),
                frame: None,
            })
            .expect("a window")
            .window
            .expect("its id");
        app.pump();
        let tab = app
            .store()
            .snapshot()
            .window(window.as_str())
            .expect("the window")
            .tab_ids[0]
            .clone();
        (app, mock, tab)
    }

    fn private_window(app: &AppCoordinator) -> Option<WindowId> {
        app.store()
            .snapshot()
            .windows
            .values()
            .find(|w| w.kind == WindowKind::Incognito)
            .map(|w| w.id.clone())
    }

    fn opened_url(app: &AppCoordinator) -> String {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            app.pump();
            app.poll_parked();
            if let Some(window) = private_window(app) {
                return app
                    .store()
                    .snapshot()
                    .active_tab(window.as_str())
                    .map(|t| t.url.clone())
                    .expect("the private window's tab");
            }
            assert!(Instant::now() < until, "no private window opened");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn evaluations(mock: &MockBrowserEngine) -> usize {
        mock.calls()
            .iter()
            .filter(|call| matches!(call, ardia_engine::mock::MockCall::Evaluate(..)))
            .count()
    }

    #[test]
    fn a_url_that_names_its_preview_theme_opens_as_it_is_without_asking_the_page() {
        let url = format!("{SHOP}?preview_theme_id=190737055972");
        let (app, mock, tab) = app_at(&url);
        mock.set_evaluator(|_, _| Ok(Some(json!({"id": "1", "role": "main"}))));
        let before = evaluations(&mock);
        app.open_page_in_incognito(tab.clone());
        assert_eq!(opened_url(&app), url);
        assert_eq!(evaluations(&mock), before);
        let state = app.store().snapshot();
        assert_eq!(state.tab(tab.as_str()).map(|t| t.url.clone()), Some(url));
        let private = private_window(&app).expect("a private window");
        assert!(state.windows[&private].profile_id.is_incognito());
    }

    #[test]
    fn a_page_showing_a_preview_theme_after_shopify_dropped_the_param_opens_with_it_added_back() {
        let (app, mock, tab) = app_at(&format!("{SHOP}?sort_by=price"));
        mock.set_evaluator(|_, code| {
            Ok(Some(if code == super::THEME_PROBE {
                json!({"id": "190737055972", "role": "unpublished"})
            } else {
                Value::Null
            }))
        });
        app.open_page_in_incognito(tab);
        assert_eq!(
            opened_url(&app),
            format!("{SHOP}?sort_by=price&preview_theme_id=190737055972")
        );
    }

    #[test]
    fn the_live_theme_a_page_without_shopify_or_an_error_opens_the_plain_url() {
        let answers: Vec<Result<Option<Value>, ardia_engine::EngineError>> = vec![
            Ok(Some(json!({"id": "5", "role": "main"}))),
            Ok(Some(Value::Null)),
            Ok(None),
            Err(ardia_engine::EngineError::Unsupported("gone")),
        ];
        for answer in answers {
            let (app, mock, tab) = app_at(SHOP);
            mock.set_evaluator(move |_, _| answer.clone());
            app.open_page_in_incognito(tab);
            assert_eq!(opened_url(&app), SHOP);
        }
    }

    #[test]
    fn a_page_that_never_answers_opens_the_plain_url_once_the_deadline_passes() {
        let (app, mock, tab) = app_at(SHOP);
        mock.set_evaluator(|_, _| Ok(Some(json!({"id": "9", "role": "unpublished"}))));
        mock.gate()
            .hold(|kind| matches!(kind, HeldKind::Evaluate { .. }));
        app.open_page_in_incognito_within(tab, Duration::from_millis(20));
        assert_eq!(opened_url(&app), SHOP);
    }

    #[test]
    fn a_page_that_navigated_while_the_theme_was_read_opens_its_first_url_without_the_theme() {
        let (app, mock, tab) = app_at(SHOP);
        let store = Arc::clone(app.store());
        let moved = tab.clone();
        mock.set_evaluator(move |_, _| {
            let _ = store.dispatch(Action::UpdatePage {
                tab: moved.clone(),
                update: ardia_state::actions::PageUpdate {
                    url: Some("https://other.example.com/".into()),
                    ..Default::default()
                },
            });
            Ok(Some(json!({"id": "9", "role": "unpublished"})))
        });
        app.open_page_in_incognito(tab);
        assert_eq!(opened_url(&app), SHOP);
    }

    #[test]
    fn hostile_probe_answers_never_reach_the_opened_url() {
        let mut answers = crate::control_ops::tests::shared_hostile_values();
        for value in crate::control_ops::tests::shared_hostile_values() {
            answers.push(json!({"id": value.clone(), "role": "unpublished"}));
            answers.push(json!({"id": "42", "role": value}));
        }
        for answer in answers {
            let (app, mock, tab) = app_at(SHOP);
            let given = answer.clone();
            mock.set_evaluator(move |_, _| Ok(Some(given.clone())));
            app.open_page_in_incognito(tab);
            let opened = opened_url(&app);
            let added = opened
                .strip_prefix(&format!("{SHOP}?preview_theme_id="))
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
            assert!(opened == SHOP || added, "{answer} opened {opened}");
        }
    }

    #[test]
    fn a_page_off_the_web_opens_nothing() {
        let (app, _, tab) = app_at("ardia://settings");
        app.open_page_in_incognito(tab);
        app.pump();
        app.poll_parked();
        assert!(private_window(&app).is_none());
    }

    #[test]
    fn the_client_sites_script_writes_where_the_fork_app_reads() {
        let script = include_str!("../../../scripts/fork/client-sites.mjs");
        let folder = crate::cli::mac_data_folder(Some("com.alecramos.ardiafork"));
        assert!(script.contains(&format!(
            "join(homedir(), \"Library/Application Support/{folder}\")"
        )));
        assert!(script.contains("const DOC = \"client-sites.json\";"));
        assert!(script.contains("const VERSION = 1;"));
        assert_eq!(
            ardia_state::client_sites::CLIENT_SITES_FILE,
            "client-sites.json"
        );
    }
}
