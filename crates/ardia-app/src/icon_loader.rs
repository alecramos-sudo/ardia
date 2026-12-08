use std::sync::Arc;
use std::time::Instant;

use ardia_state::tabs::Tab;
use ardia_state::{ProfileId, TabId};
use ardia_theme::IconTheme;
use gpui::Image;

use crate::coordinator::AppCoordinator;
use crate::favicons::{self, DiskJob, DiskResult, IconEntry, IconRequest};
use ardia_engine::FetchedIcon;

const ARTWORK_PIXELS: u32 = 512;

impl AppCoordinator {
    pub fn favicon_image(&self, profile: &ProfileId, url: &str, page: &str) -> Option<Arc<Image>> {
        if profile.is_incognito() || !favicons::is_remote(url) {
            return None;
        }
        {
            let bridge = self.bridge.lock();
            if let Some(entry) = bridge.icons.get(url) {
                return Some(Arc::clone(&entry.image));
            }
            if bridge.icons.status(url, Instant::now()).is_some() {
                return None;
            }
        }
        let (profile, url, page) = (profile.clone(), url.to_owned(), page.to_owned());
        self.post(move |coordinator| {
            coordinator.request_icon(&profile, &url, &page);
        });
        None
    }

    pub fn artwork_image(&self, tab: &TabId, url: &str) -> Option<Arc<Image>> {
        if !favicons::is_remote(url) {
            return None;
        }
        let private = self
            .store
            .snapshot()
            .tab(tab.as_str())
            .is_none_or(|listed| listed.profile_id.is_incognito());
        if private {
            return None;
        }
        let (image, lookup) = self
            .bridge
            .lock()
            .media
            .artwork
            .want(tab, url, Instant::now());
        if let Some(lookup) = lookup {
            let tab = tab.clone();
            self.post(move |coordinator| coordinator.fetch_artwork(&tab, lookup));
        }
        image
    }

    fn fetch_artwork(&self, tab: &TabId, lookup: crate::media::ArtworkLookup) {
        let listed = self.store.snapshot().tab(tab.as_str()).cloned();
        let engine = self.engine();
        let (Some(engine), Some(listed)) =
            (engine, listed.filter(|t| !t.profile_id.is_incognito()))
        else {
            return self.artwork_arrived(tab, lookup.generation, None);
        };
        let me = self.weak();
        let tab = tab.clone();
        let generation = lookup.generation;
        if engine.decodes_page_images()
            && let Some(engine_tab) = self.engine_tab(&tab)
        {
            let reply = engine.download_artwork(engine_tab, &lookup.url, ARTWORK_PIXELS);
            self.spawn(async move {
                let image = reply.await.ok().flatten();
                if let Some(me) = me.upgrade() {
                    me.artwork_arrived(
                        &tab,
                        generation,
                        image.as_ref().and_then(favicons::artwork_image),
                    );
                }
            });
            return;
        }
        let Some(profile) = self.engine_profile(&listed.profile_id) else {
            return self.artwork_arrived(&tab, generation, None);
        };
        let reply = engine.fetch_icon(profile, &lookup.url, &listed.url, ARTWORK_PIXELS);
        self.spawn(async move {
            let icon = reply.await.ok().flatten();
            if let Some(me) = me.upgrade() {
                me.artwork_arrived(
                    &tab,
                    generation,
                    icon.as_ref().and_then(favicons::artwork_from),
                );
            }
        });
    }

    fn artwork_arrived(&self, tab: &TabId, generation: u64, image: Option<Arc<Image>>) {
        let (stored, next) =
            self.bridge
                .lock()
                .media
                .artwork
                .done(tab, generation, image, Instant::now());
        if let Some(next) = next {
            let tab = tab.clone();
            self.post(move |coordinator| coordinator.fetch_artwork(&tab, next));
        }
        if stored {
            for window in self.store.snapshot().window_order.iter() {
                self.touch(window.clone());
            }
            self.wake();
        }
    }

    pub fn favicon_inker(&self, url: &str) -> Option<ardia_ui::primitives::favicon::FaviconInker> {
        let bridge = self.bridge.lock();
        let entry = bridge.icons.get(url)?;
        if let Some(image) = &entry.dark_contrast {
            return Some(ardia_ui::primitives::favicon::FaviconInker::DarkClassic(
                Arc::clone(image),
            ));
        }
        entry.template.as_ref()?;
        drop(bridge);
        let me = self.weak();
        let url = url.to_owned();
        Some(ardia_ui::primitives::favicon::FaviconInker::new(
            move |color| me.upgrade()?.bridge.lock().icons.inked(&url, color),
        ))
    }

    pub(crate) fn cached_icon_theme(&self, url: &str) -> Option<IconTheme> {
        self.bridge.lock().icons.get(url).map(|entry| entry.theme)
    }

    pub(crate) fn data_icon_theme(&self, url: &str) -> IconTheme {
        let key = favicons::DataIconThemes::key(url);
        if let Some(theme) = self.bridge.lock().data_icon_themes.get(key) {
            return theme;
        }
        let theme = favicons::theme_for_data_url(url);
        self.bridge.lock().data_icon_themes.remember(key, theme);
        theme
    }

    pub(crate) fn custom_icon_theme(&self, tab: &Tab) -> Option<IconTheme> {
        let custom = tab
            .custom_icon
            .as_deref()
            .map(str::trim)
            .filter(|icon| !icon.is_empty())?;
        match ardia_ui::primitives::favicon::favicon_of("", None, Some(custom), "") {
            ardia_ui::primitives::favicon::Favicon::Symbol(_)
            | ardia_ui::primitives::favicon::Favicon::Emoji(_) => Some(IconTheme::Default),
            ardia_ui::primitives::favicon::Favicon::Image(_) => Some(self.data_icon_theme(custom)),
            _ => None,
        }
    }

    pub(crate) fn resting_icon_theme(&self, tab: &Tab) -> Option<IconTheme> {
        if let Some(theme) = self.custom_icon_theme(tab) {
            return Some(theme);
        }
        if tab.profile_id.is_incognito() {
            return None;
        }
        use ardia_ui::primitives::favicon::{Favicon, tab_favicon_of};
        match tab_favicon_of(tab) {
            Favicon::Symbol(_) | Favicon::Emoji(_) | Favicon::NewTab | Favicon::Template { .. } => {
                None
            }
            Favicon::Image(_) => tab
                .favicon
                .as_deref()
                .map(str::trim)
                .filter(|url| url.starts_with("data:"))
                .map(|url| self.data_icon_theme(url)),
            Favicon::Remote { url, .. } => {
                let downloaded = || self.cached_icon_theme(url.as_ref());
                if tab.live.engine_tab_id.is_some()
                    && let Some(theme) = downloaded()
                {
                    return Some(theme);
                }
                self.page_icon_theme(&tab.profile_id, &tab.url)
                    .or_else(downloaded)
            }
            Favicon::Site(_) | Favicon::Letter(_) | Favicon::Glyph(_) => {
                self.page_icon_theme(&tab.profile_id, &tab.url)
            }
        }
    }

    pub(crate) fn request_icon(&self, profile: &ProfileId, url: &str, page: &str) -> IconRequest {
        if profile.is_incognito() || !favicons::is_remote(url) {
            return IconRequest::FailedRecently;
        }
        let request = {
            let mut bridge = self.bridge.lock();
            let request = bridge.icons.begin(url, Instant::now());
            if request == IconRequest::Started {
                bridge.icons.note_page(url, page);
            }
            request
        };
        if request != IconRequest::Started {
            return request;
        }
        self.load_stored_icon(profile, url);
        IconRequest::Started
    }

    fn load_stored_icon(&self, profile: &ProfileId, url: &str) {
        let queued = self.icon_disk.as_ref().is_some_and(|disk| {
            disk.send(DiskJob::Load {
                url: url.to_owned(),
                profile: profile.as_str().to_owned(),
            })
        });
        if !queued {
            self.fetch_remote_icon(profile, url);
        }
    }

    fn fetch_remote_icon(&self, profile: &ProfileId, url: &str) {
        let claimed = self
            .bridge
            .lock()
            .icons
            .claim_fetch(profile.as_str().to_owned(), url.to_owned());
        if claimed {
            self.run_icon_fetch(profile, url);
        }
    }

    fn run_icon_fetch(&self, profile: &ProfileId, url: &str) {
        let (Some(engine), Some(engine_profile)) = (self.engine(), self.engine_profile(profile))
        else {
            self.bridge.lock().icons.abandon(url);
            self.next_icon_fetch();
            return;
        };
        let page = self.bridge.lock().icons.page_of(url);
        let me = self.weak();
        let reply = engine.fetch_icon(engine_profile, url, &page, favicons::FETCHED_ICON_PIXELS);
        let url = url.to_owned();
        self.spawn(async move {
            let icon = reply.await.ok().flatten();
            if let Some(me) = me.upgrade() {
                me.icon_arrived(url, icon);
                me.next_icon_fetch();
            }
        });
    }

    fn next_icon_fetch(&self) {
        let next = self.bridge.lock().icons.release_fetch();
        if let Some(next) = next {
            next.run(|(profile, url)| self.run_icon_fetch(&ProfileId::new(profile), &url));
        }
    }

    fn icon_arrived(&self, url: String, icon: Option<FetchedIcon>) {
        ardia_telemetry::counts::count("page_favicon_downloads");
        let icon = icon.filter(|icon| match icon {
            FetchedIcon::Pixels(image) => !image.rgba.is_empty(),
            FetchedIcon::Encoded(bytes) => !bytes.is_empty(),
        });
        let Some(icon) = icon else {
            ardia_telemetry::counts::count("page_favicon_downloads_empty");
            self.icon_settled(&url, None);
            return;
        };
        if matches!(icon, FetchedIcon::Pixels(_)) {
            ardia_telemetry::counts::count("page_favicon_downloads_decoded_out_of_process");
        }
        match self.icon_disk.as_ref() {
            Some(disk) => {
                let job = match icon {
                    FetchedIcon::Pixels(image) => DiskJob::StorePixels {
                        url: url.clone(),
                        image,
                    },
                    FetchedIcon::Encoded(bytes) => DiskJob::Store {
                        url: url.clone(),
                        bytes,
                    },
                };
                if !disk.send(job) {
                    self.icon_settled(&url, None);
                }
            }
            None => self.icon_settled(&url, favicons::prepare_fetched(&icon)),
        }
    }

    pub(crate) fn disk_icon_result(&self, result: DiskResult) {
        match result {
            DiskResult::Hit { url, entry } => self.icon_settled(&url, Some(entry)),
            DiskResult::Miss { url, profile } => {
                self.fetch_remote_icon(&ProfileId::new(profile), &url)
            }
            DiskResult::Stored { url, entry } => self.icon_settled(&url, entry),
        }
    }

    fn icon_settled(&self, url: &str, entry: Option<IconEntry>) {
        let settled = entry.as_ref().map(|entry| entry.theme);
        let state = self.store.snapshot();
        let tabs: Vec<TabId> = {
            let mut bridge = self.bridge.lock();
            bridge.icons.settle(url, entry, Instant::now());
            bridge
                .icon_urls
                .iter()
                .filter(|(tab, wanted)| {
                    wanted.as_str() == url
                        && state
                            .tab(tab.as_str())
                            .is_some_and(|listed| !listed.profile_id.is_incognito())
                })
                .map(|(tab, _)| tab.clone())
                .collect()
        };
        let fallback_default = (!favicons::is_data_url(url)).then_some(IconTheme::Default);
        for tab in &tabs {
            let theme = settled.or_else(|| {
                state
                    .tab(tab.as_str())
                    .and_then(|listed| self.page_icon_theme(&listed.profile_id, &listed.url))
                    .or(fallback_default)
            });
            self.set_icon_theme(tab, theme);
        }
        for window in self.store.snapshot().window_order.iter() {
            self.touch(window.clone());
        }
        self.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::favicons::tests::{data_url, png};
    use ardia_state::actions::{Action, NewTab};
    use ardia_ui::host::UiHost;

    fn coordinator_with_tab(url: &str) -> (Arc<AppCoordinator>, TabId) {
        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_ui::mock::fresh_state(),
            ardia_state::ids::IdGen::with_launch("icon-loader"),
        ));
        let window = store
            .dispatch(Action::OpenWindow {
                kind: ardia_state::windows::WindowKind::Main,
                profile: None,
                url: None,
                frame: None,
            })
            .unwrap()
            .window
            .unwrap();
        let tab = store
            .dispatch(Action::NewTab {
                window,
                tab: NewTab {
                    url: Some(url.to_owned()),
                    ..NewTab::default()
                },
            })
            .unwrap()
            .tab
            .unwrap();
        let coordinator = AppCoordinator::new(
            store,
            Arc::new(ardia_engine::MockBrowserEngine::started()),
            crate::coordinator::CoordinatorConfig::default(),
        );
        (coordinator, tab)
    }

    fn entry(paint: impl Fn(u32) -> [u8; 4]) -> favicons::IconEntry {
        favicons::prepare(&png(32, 32, |x, _| paint(x))).unwrap()
    }

    fn colourful(x: u32) -> [u8; 4] {
        if x < 16 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        }
    }

    fn set_favicon(app: &AppCoordinator, tab: &TabId, url: &str) {
        app.store
            .dispatch(Action::UpdatePage {
                tab: tab.clone(),
                update: ardia_state::actions::PageUpdate {
                    favicon: Some(Some(url.to_owned())),
                    ..ardia_state::actions::PageUpdate::default()
                },
            })
            .unwrap();
    }

    #[test]
    fn a_resting_tab_takes_the_theme_of_the_icon_it_already_shows() {
        let page = "https://mail.example/";
        let icon = "https://mail.example/favicon.png";
        let (app, tab) = coordinator_with_tab(page);
        assert_eq!(app.icon_theme_for(tab.clone()), None);
        set_favicon(&app, &tab, icon);
        assert_eq!(app.icon_theme_for(tab.clone()), None);
        app.bridge
            .lock()
            .icons
            .settle(icon, Some(entry(colourful)), Instant::now());
        assert!(
            matches!(
                app.icon_theme_for(tab.clone()),
                Some(IconTheme::Blur { .. })
            ),
            "the cached download's theme shows before the page loads"
        );
        let profile = app
            .store
            .snapshot()
            .tab(tab.as_str())
            .unwrap()
            .profile_id
            .clone();
        app.bridge.lock().remember_page_icon(
            crate::page_icons::page_icon_key(&profile, page),
            Some(entry(|_| [20, 20, 20, 255])),
        );
        assert!(
            matches!(app.icon_theme_for(tab), Some(IconTheme::Template { .. })),
            "an unloaded tab draws its page icon, so it takes that icon's theme"
        );
    }

    #[test]
    fn a_page_data_url_icon_waits_for_the_engine_and_a_custom_one_is_classified_once() {
        let (app, tab) = coordinator_with_tab("https://inline.example/");
        let icon = data_url(&png(32, 32, |x, _| colourful(x)));
        set_favicon(&app, &tab, &icon);
        assert_eq!(
            app.icon_theme_for(tab.clone()),
            None,
            "a page's own data icon is decoded out of process, never here"
        );
        assert_eq!(app.bridge.lock().data_icon_themes.len(), 0);
        app.store
            .dispatch(Action::SetTabIcon {
                tab: tab.clone(),
                icon: Some(icon.clone()),
            })
            .unwrap();
        for _ in 0..3 {
            assert!(matches!(
                app.icon_theme_for(tab.clone()),
                Some(IconTheme::Blur { .. })
            ));
        }
        assert_eq!(app.bridge.lock().data_icon_themes.len(), 1);
        let key = favicons::DataIconThemes::key(&icon);
        app.bridge
            .lock()
            .data_icon_themes
            .remember(key, IconTheme::Default);
        assert_eq!(
            app.icon_theme_for(tab),
            Some(IconTheme::Default),
            "later frames read the remembered theme instead of decoding again"
        );
    }

    #[test]
    fn a_new_icon_still_loading_drops_the_old_theme() {
        let (app, tab) = coordinator_with_tab("https://swap.example/");
        let old = "https://swap.example/old-icon.png";
        app.bridge
            .lock()
            .icons
            .settle(old, Some(entry(|_| [220, 20, 20, 255])), Instant::now());
        app.favicon_for_tab(tab.clone(), Some(old.into()));
        assert!(matches!(
            app.icon_theme_for(tab.clone()),
            Some(IconTheme::Template { .. })
        ));
        app.favicon_for_tab(
            tab.clone(),
            Some("https://swap.example/new-icon.png".into()),
        );
        assert_eq!(
            app.icon_theme_for(tab.clone()),
            None,
            "the old icon's theme is gone while the new icon loads"
        );
        assert_eq!(
            app.store
                .snapshot()
                .tab(tab.as_str())
                .unwrap()
                .live
                .icon_theme,
            None
        );
    }

    #[test]
    fn custom_and_invalid_data_icons_match_the_drawn_icon() {
        let page = "https://custom.example/";
        let (app, tab) = coordinator_with_tab(page);
        let profile = app
            .store
            .snapshot()
            .tab(tab.as_str())
            .unwrap()
            .profile_id
            .clone();
        app.bridge.lock().remember_page_icon(
            crate::page_icons::page_icon_key(&profile, page),
            Some(entry(colourful)),
        );
        set_favicon(&app, &tab, "data:image/png;base64,not-valid-base64!!!");
        assert!(
            matches!(
                app.icon_theme_for(tab.clone()),
                Some(IconTheme::Blur { .. })
            ),
            "a broken data favicon falls back to the page icon and takes its theme"
        );
        app.store
            .dispatch(Action::SetTabIcon {
                tab: tab.clone(),
                icon: Some("🚀".into()),
            })
            .unwrap();
        assert_eq!(
            app.icon_theme_for(tab.clone()),
            Some(IconTheme::Default),
            "a custom emoji icon does not borrow the page icon's ring"
        );
        let custom_flat = data_url(&png(16, 16, |_, _| [220, 20, 20, 255]));
        app.store
            .dispatch(Action::SetTabIcon {
                tab: tab.clone(),
                icon: Some(custom_flat),
            })
            .unwrap();
        assert!(
            matches!(app.icon_theme_for(tab), Some(IconTheme::Template { .. })),
            "a custom data icon takes its own theme"
        );
    }
}
