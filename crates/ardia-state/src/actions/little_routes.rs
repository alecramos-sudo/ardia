use super::*;
use crate::air_traffic::{LinkSource, OpenAs, RoutedBy, page_site};
use crate::ids::RuleId;
use crate::link_habits::LearnedRoute;
use crate::windows::{ToastKind, next_toast_id};

pub const UNDO_LEARNED_ROUTE: &str = "undoLearnedRoute:";
pub const LEARNED_ROUTE_SYMBOL: &str = "link";
const LEARNED_ROUTE_TOAST_MS: Millis = 6_000;

impl Tx<'_> {
    pub(super) fn mark_link_from_app(
        &mut self,
        window: &WindowId,
        app: String,
    ) -> Result<(), ActionError> {
        if self.require_window(window)?.kind != WindowKind::LittleArdia {
            return Err(ActionError::Invalid(
                "only Little Ardia windows keep the app a link came from",
            ));
        }
        self.edit_window(window, Topics::CHROME, |w| w.chrome.link_app = Some(app))
            .map(|_| ())
    }

    pub(super) fn promote_little_learning(&mut self, window: &WindowId) -> Result<(), ActionError> {
        let sent = self.site_sent_from(window);
        self.promote_little(window)?;
        let Some(tab) = self.out.tab.clone() else {
            return Ok(());
        };
        let Some(sent) = sent else {
            return Ok(());
        };
        if let Some((profile, target)) = self
            .s
            .tabs
            .get(&tab)
            .map(|t| (t.profile_id.clone(), t.window_id.clone()))
        {
            self.learn_from_send(sent, &profile, &target);
        }
        Ok(())
    }

    pub(super) fn open_little_in_profile(
        &mut self,
        window: &WindowId,
        profile: &ProfileId,
    ) -> Result<(), ActionError> {
        let w = self.require_window(window)?;
        if w.kind != WindowKind::LittleArdia {
            return Err(ActionError::Invalid(
                "only Little Ardia windows open in a profile's window",
            ));
        }
        if profile.is_incognito() {
            return Err(ActionError::Invalid(
                "Little Ardia opens in a profile's own window, not a private one",
            ));
        }
        if !self.s.profiles.contains_key(profile) {
            return Err(ActionError::NoProfile(profile.to_string()));
        }
        if &w.profile_id == profile {
            return self.promote_little_learning(window);
        }
        let sent = self.site_sent_from(window);
        let url = self
            .s
            .active_tab(window.as_str())
            .map(|t| t.url.clone())
            .filter(|url| !url.is_empty());
        let shown_in = self.s.main_window_for(Some(profile)).cloned();
        let target = match shown_in {
            Some(target) => {
                if url.is_some() {
                    let tab = self.new_tab(
                        &target,
                        NewTab {
                            url,
                            profile: Some(profile.clone()),
                            ..NewTab::default()
                        },
                    )?;
                    self.activate(&tab);
                } else if &self.s.windows[&target].profile_id != profile {
                    self.switch_profile(&target, profile)?;
                }
                target
            }
            None => self.open_window(WindowKind::Main, Some(profile.clone()), url, None)?,
        };
        let tabs = self.s.windows[window].tab_ids.clone();
        self.remove_tabs(&tabs, false);
        self.close_window(window, false);
        self.focus_window(&target)?;
        self.out.window = Some(target.clone());
        self.out
            .counts
            .push(("little_ardia_opened_in_other_profile", 1));
        if let Some(sent) = sent {
            self.learn_from_send(sent, profile, &target);
        }
        Ok(())
    }

    pub(super) fn set_site_always_opens(
        &mut self,
        site: &str,
        profile: &ProfileId,
        on: bool,
    ) -> Result<(), ActionError> {
        if page_site(&format!("https://{site}/")).as_deref() != Some(site) {
            return Err(ActionError::Invalid("that isn't a site Ardia routes"));
        }
        if profile.is_incognito() {
            return Err(ActionError::Invalid("private windows have no link rules"));
        }
        if !self.s.profiles.contains_key(profile) {
            return Err(ActionError::NoProfile(profile.to_string()));
        }
        let rule = self
            .s
            .air_traffic
            .site_rule(site, profile, OpenAs::LittleArdia)
            .map(|r| r.id.clone());
        let mut config = (*self.s.air_traffic).clone();
        match (on, rule) {
            (true, Some(_)) | (false, None) => return Ok(()),
            (false, Some(rule)) => {
                config.remove(rule.as_str());
            }
            (true, None) => {
                config
                    .send_site(
                        RuleId::new(self.ids.next("r")),
                        site,
                        profile,
                        OpenAs::LittleArdia,
                    )
                    .map_err(|_| ActionError::Invalid("Link routing holds 100 rules already"))?;
            }
        }
        self.s.air_traffic = Arc::new(config);
        self.out.changes.note(Topics::AIR_TRAFFIC, false);
        self.out.counts.push((
            if on {
                "little_ardia_always_open_on"
            } else {
                "little_ardia_always_open_off"
            },
            1,
        ));
        Ok(())
    }

    pub(super) fn undo_learned_route(&mut self, rule: &RuleId) -> Result<(), ActionError> {
        let Some(learned) = self.s.link_habits.learned(rule.as_str()).cloned() else {
            return Err(ActionError::Invalid(
                "that learned route can't be undone now",
            ));
        };
        Arc::make_mut(&mut self.s.link_habits).take_learned(rule.as_str());
        let mut config = (*self.s.air_traffic).clone();
        if !config.put_back(rule.as_str(), &learned.replaced) {
            return Err(ActionError::Invalid(
                "that learned route was already changed",
            ));
        }
        self.s.air_traffic = Arc::new(config);
        self.out.changes.note(Topics::AIR_TRAFFIC, false);
        self.out.counts.push(("link_routes_learned_undos", 1));
        Ok(())
    }

    fn site_sent_from(&self, window: &WindowId) -> Option<String> {
        let w = self.s.windows.get(window)?;
        if w.kind != WindowKind::LittleArdia || w.chrome.link_app.is_none() {
            return None;
        }
        page_site(&self.s.active_tab(window.as_str())?.url)
    }

    fn learn_from_send(&mut self, site: String, profile: &ProfileId, shown_in: &WindowId) {
        if !self.s.settings.learn_link_routes
            || profile.is_incognito()
            || self
                .s
                .air_traffic
                .site_rule(&site, profile, OpenAs::Tab)
                .is_some()
        {
            return;
        }
        let learned = Arc::make_mut(&mut self.s.link_habits).note_send(&site, profile);
        self.out.changes.note(Topics::LINK_HABITS, false);
        if !learned {
            return;
        }
        let rule = RuleId::new(self.ids.next("r"));
        let mut config = (*self.s.air_traffic).clone();
        let Ok(replaced) = config.send_site(rule.clone(), &site, profile, OpenAs::Tab) else {
            return;
        };
        let wins = config
            .route(
                &format!("https://{site}/"),
                &LinkSource::default(),
                |_, _| true,
            )
            .is_some_and(|route| route.by == RoutedBy::Rule(rule.clone()));
        if !wins {
            return;
        }
        self.s.air_traffic = Arc::new(config);
        self.out.changes.note(Topics::AIR_TRAFFIC, false);
        self.out.counts.push(("link_routes_learned", 1));
        let name = self
            .s
            .profiles
            .get(profile)
            .map_or_else(|| profile.to_string(), |p| p.name.clone());
        Arc::make_mut(&mut self.s.link_habits).remember(LearnedRoute {
            rule: rule.clone(),
            site: site.clone(),
            profile_id: profile.clone(),
            replaced,
        });
        let _ = self.push_toast(
            shown_in.clone(),
            Toast {
                id: next_toast_id(),
                kind: ToastKind::Undo,
                message: format!("Links to {site} now open in {name}"),
                action: Some(format!("{UNDO_LEARNED_ROUTE}{rule}")),
                icon: Some(LEARNED_ROUTE_SYMBOL.to_owned()),
                created_at: self.now,
                expires_at: Some(self.now + LEARNED_ROUTE_TOAST_MS),
            },
        );
    }
}
