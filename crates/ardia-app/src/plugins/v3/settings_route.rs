use std::collections::BTreeSet;
use std::sync::Arc;

use ardia_ui::host::{LinkedProgram, PluginDetail};
use ardia_ui::plugins::PluginHost;
use ardia_ui::plugins::disclosure::AccessToggle;
use ardia_ui::plugins::model::{ConsentOwner, PluginPrograms, PluginRemoval, RemovalIdentity};

use super::Manager;
use crate::plugins::PluginService;

pub trait LegacyPlugins {
    fn detail(&self, name: &str) -> Option<PluginDetail>;
    fn removal_identity(&self, name: &str) -> Option<RemovalIdentity>;
    fn remove_confirmed(&self, name: &str, confirmed: &RemovalIdentity) -> PluginRemoval;
    fn linked_programs(&self, name: &str) -> Vec<LinkedProgram>;
    fn turn_off(&self, name: &str) {
        let _ = name;
    }
    fn turn_on(&self, name: &str) {
        let _ = name;
    }
    fn plugin_programs(&self) -> Vec<PluginPrograms> {
        Vec::new()
    }
    fn relink_programs(&self, name: &str) -> Result<(), String> {
        let _ = name;
        Err("This plugin has no programs.".to_owned())
    }
}

impl LegacyPlugins for PluginService {
    fn detail(&self, name: &str) -> Option<PluginDetail> {
        self.settings_detail(name)
    }

    fn removal_identity(&self, name: &str) -> Option<RemovalIdentity> {
        PluginService::removal_identity(self, name)
    }

    fn remove_confirmed(&self, name: &str, confirmed: &RemovalIdentity) -> PluginRemoval {
        PluginService::remove_confirmed(self, name, confirmed)
    }

    fn linked_programs(&self, name: &str) -> Vec<LinkedProgram> {
        PluginService::linked_programs(self, name)
    }

    fn turn_off(&self, name: &str) {
        PluginService::turn_plugin_off(self, name);
    }

    fn turn_on(&self, name: &str) {
        if !PluginHost::turn_on_approved(self, name) {
            PluginHost::ask_consent(self, name, ConsentOwner::Settings);
        }
    }

    fn plugin_programs(&self) -> Vec<PluginPrograms> {
        PluginHost::plugin_programs(self)
    }

    fn relink_programs(&self, name: &str) -> Result<(), String> {
        PluginHost::relink_programs(self, name)
    }
}

pub struct Route<'a> {
    pub v3: Option<&'a Arc<Manager>>,
    pub legacy: Option<&'a dyn LegacyPlugins>,
}

impl Route<'_> {
    fn owner(&self, name: &str) -> Option<&Arc<Manager>> {
        self.v3.filter(|manager| manager.owns_official(name))
    }

    pub fn detail(&self, name: &str) -> Option<PluginDetail> {
        match self.owner(name) {
            Some(manager) => manager.official_detail(name),
            None => self.legacy?.detail(name),
        }
    }

    pub fn removal_identity(&self, name: &str) -> Option<RemovalIdentity> {
        match self.owner(name) {
            Some(manager) => manager.removal_identity(name),
            None => self.legacy?.removal_identity(name),
        }
    }

    pub fn remove(&self, name: &str, confirmed: &RemovalIdentity) -> PluginRemoval {
        let Some(manager) = self.owner(name) else {
            return self
                .legacy
                .map(|legacy| legacy.remove_confirmed(name, confirmed))
                .unwrap_or_default();
        };
        let removal = manager.remove_confirmed_official(name, confirmed);
        if !removal.removed {
            return removal;
        }
        let Some((legacy, identity)) = self
            .legacy
            .and_then(|legacy| Some((legacy, legacy.removal_identity(name)?)))
            .filter(|(_, identity)| identity.official)
        else {
            return removal;
        };
        let leftover = legacy.remove_confirmed(name, &identity);
        PluginRemoval {
            removed: true,
            reason: leftover.reason.filter(|_| !leftover.removed),
        }
    }

    pub fn linked_programs(&self, name: &str) -> Vec<LinkedProgram> {
        match self.owner(name) {
            Some(manager) => manager.linked_programs(name),
            None => self
                .legacy
                .map(|legacy| legacy.linked_programs(name))
                .unwrap_or_default(),
        }
    }

    pub fn turn_off(&self, name: &str) {
        match self.owner(name) {
            Some(manager) => {
                manager.set_toggle(name, AccessToggle::Enabled, false, "");
            }
            None => {
                if let Some(legacy) = self.legacy {
                    legacy.turn_off(name);
                }
            }
        }
    }

    pub fn turn_on(&self, name: &str) {
        match self.owner(name) {
            Some(manager) => {
                manager.turn_on_approved(name);
            }
            None => {
                if let Some(legacy) = self.legacy {
                    legacy.turn_on(name);
                }
            }
        }
    }

    pub fn plugin_programs(&self) -> Vec<PluginPrograms> {
        let v3_entries = self
            .v3
            .map(|manager| manager.plugin_programs())
            .unwrap_or_default();
        let v3_names: BTreeSet<String> = v3_entries
            .iter()
            .map(|entry| entry.plugin.clone())
            .collect();
        let mut combined: Vec<PluginPrograms> = self
            .legacy
            .map(|legacy| legacy.plugin_programs())
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| {
                !v3_names.contains(&entry.plugin)
                    && self
                        .v3
                        .is_none_or(|manager| !manager.owns_official(&entry.plugin))
            })
            .collect();
        combined.extend(v3_entries);
        combined.sort_by(|left, right| left.plugin.cmp(&right.plugin));
        combined
    }

    pub fn relink_programs(&self, name: &str) -> Result<(), String> {
        if let Some(manager) = self.v3.filter(|manager| {
            manager.owns_official(name) || manager.programs().state(name).is_some()
        }) {
            return manager.relink_programs(name);
        }
        self.legacy.map_or_else(
            || Err("This plugin has no programs.".to_owned()),
            |legacy| legacy.relink_programs(name),
        )
    }
}
