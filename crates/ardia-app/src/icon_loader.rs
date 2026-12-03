use std::sync::Arc;
use std::time::Instant;

use ardia_state::{ProfileId, TabId};
use ardia_theme::IconTheme;
use gpui::Image;

use crate::coordinator::AppCoordinator;
use crate::favicons::{self, DiskJob, DiskResult, IconEntry, IconRequest};
use ardia_engine::FetchedIcon;

const ARTWORK_PIXELS: u32 = 512;

impl AppCoordinator {
    pub fn favicon_image(&self, profile: &ProfileId, url: &str, page: &str) -> Option<Arc<Image>> {
        if !favicons::is_remote(url) {
            return None;
        }
        {
            let bridge = self.bridge.lock();
            if let Some(entry) = bridge.icons.get(url) {
                return Some(Arc::clone(&entry.image));
            }
            if profile.is_incognito() || bridge.icons.status(url, Instant::now()).is_some() {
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
        {
            let mut bridge = self.bridge.lock();
            match bridge.media.artwork.get(tab) {
                Some(known) if known.url == url => return known.image.clone(),
                _ => {}
            }
            bridge.media.artwork.insert(
                tab.clone(),
                crate::media::Artwork {
                    url: url.to_owned(),
                    image: None,
                },
            );
        }
        let (tab, url) = (tab.clone(), url.to_owned());
        self.post(move |coordinator| coordinator.fetch_artwork(&tab, &url));
        None
    }

    fn fetch_artwork(&self, tab: &TabId, url: &str) {
        let listed = self.store.snapshot().tab(tab.as_str()).cloned();
        let (Some(engine), Some(listed)) = (self.engine(), listed) else {
            return;
        };
        if listed.profile_id.is_incognito() {
            return;
        }
        let me = self.weak();
        let (tab, url) = (tab.clone(), url.to_owned());
        if engine.decodes_page_images()
            && let Some(engine_tab) = self.engine_tab(&tab)
        {
            let reply = engine.download_artwork(engine_tab, &url, ARTWORK_PIXELS);
            self.spawn(async move {
                let image = reply.await.ok().flatten();
                if let Some(me) = me.upgrade() {
                    me.artwork_arrived(
                        &tab,
                        &url,
                        image.as_ref().and_then(favicons::artwork_image),
                    );
                }
            });
            return;
        }
        let Some(profile) = self.engine_profile(&listed.profile_id) else {
            return;
        };
        let reply = engine.fetch_icon(profile, &url, &listed.url, ARTWORK_PIXELS);
        self.spawn(async move {
            let icon = reply.await.ok().flatten();
            if let Some(me) = me.upgrade() {
                me.artwork_arrived(&tab, &url, icon.as_ref().and_then(favicons::artwork_from));
            }
        });
    }

    fn artwork_arrived(&self, tab: &TabId, url: &str, image: Option<Arc<Image>>) {
        let stored = {
            let mut bridge = self.bridge.lock();
            match bridge.media.artwork.get_mut(tab) {
                Some(known) if known.url == url => {
                    known.image = image;
                    true
                }
                _ => false,
            }
        };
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

    pub(crate) fn request_icon(&self, profile: &ProfileId, url: &str, page: &str) -> IconRequest {
        self.request_icon_from(profile, url, page, None)
    }

    pub(crate) fn request_icon_from(
        &self,
        profile: &ProfileId,
        url: &str,
        page: &str,
        live: Option<ardia_engine::EngineTabId>,
    ) -> IconRequest {
        if profile.is_incognito() || !favicons::is_remote(url) {
            return IconRequest::FailedRecently;
        }
        let request = {
            let mut bridge = self.bridge.lock();
            let request = bridge.icons.begin(url, Instant::now());
            if request == IconRequest::Started {
                bridge.icons.note_page(url, page);
                let showing = bridge
                    .icon_urls
                    .iter()
                    .find(|(_, wanted)| wanted.as_str() == url)
                    .map(|(tab, _)| tab.clone());
                let showing = showing.and_then(|tab| bridge.tabs.by_left(&tab).copied());
                if let Some(live) = live.or(showing) {
                    bridge.icons.note_live_tab(url, live);
                }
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
        let (page, live) = {
            let bridge = self.bridge.lock();
            (bridge.icons.page_of(url), bridge.icons.live_tab_of(url))
        };
        let me = self.weak();
        let live = live.filter(|tab| {
            engine.decodes_page_images()
                && self
                    .state_tab(*tab)
                    .and_then(|state| {
                        self.store
                            .snapshot()
                            .tab(state.as_str())
                            .map(|t| t.url.clone())
                    })
                    .is_some_and(|now| now == page)
        });
        if let Some(live) = live {
            let reply = engine.download_image(live, "", url, true, favicons::FETCHED_ICON_PIXELS);
            let url = url.to_owned();
            self.spawn(async move {
                let icon = reply.await.ok().flatten().map(FetchedIcon::Pixels);
                if let Some(me) = me.upgrade() {
                    me.icon_arrived(url, icon);
                    me.next_icon_fetch();
                }
            });
            return;
        }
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
        let theme = entry
            .as_ref()
            .map_or(IconTheme::Default, |entry| entry.theme);
        let tabs: Vec<TabId> = {
            let mut bridge = self.bridge.lock();
            bridge.icons.settle(url, entry, Instant::now());
            bridge
                .icon_urls
                .iter()
                .filter(|(_, wanted)| wanted.as_str() == url)
                .map(|(tab, _)| tab.clone())
                .collect()
        };
        for tab in &tabs {
            self.set_icon_theme(tab, Some(theme));
        }
        for window in self.store.snapshot().window_order.iter() {
            self.touch(window.clone());
        }
        self.wake();
    }
}
