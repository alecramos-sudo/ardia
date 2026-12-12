use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ardia_shell::HostModule;
use ardia_ui::host::{LinkedProgram, OfficialPlugin, OfficialPluginState, PluginDetail};
use ardia_ui::plugins::disclosure::{AccessToggle, reviewed};
use ardia_ui::plugins::model::{PluginPrograms, ProgramsStatus, RemovalIdentity};

use super::super::host::{self, PluginCtx};
use super::super::manifest::ManifestV3;
use super::super::migrate;
use super::super::official::{self, Receipt, TAMPERED_OFFICIAL};
use super::super::programs::{
    FILES_UNREADABLE, LinkState, Linker, Request, files_now, holds_files, pins_files,
};
use super::Manager;
use crate::plugins::folders::PinEntry;
use crate::plugins::official::Download;
use crate::plugins::programs::Places;

impl Manager {
    pub fn programs(&self) -> &Arc<Linker> {
        &self.programs
    }

    pub fn set_program_places(&self, places: Result<Places, String>) {
        self.programs.set_places(places);
    }

    pub fn official_catalog(&self) -> Vec<PinEntry> {
        self.programs.catalog()
    }

    pub fn set_official_catalog(&self, catalog: Vec<PinEntry>) {
        self.programs.set_catalog(catalog);
    }

    pub fn set_official_transport(&self, transport: Option<Arc<dyn Download>>) {
        *self.official_transport.lock() = transport;
    }

    pub fn official_root(&self) -> PathBuf {
        self.roots()[1].0.clone()
    }

    pub fn is_verified_official(&self, id: &str) -> bool {
        let Some(dir) = self.folder(id) else {
            return false;
        };
        official::verified(
            &self.official_catalog(),
            &official::read_receipts(&self.config.data_dir),
            &self.official_root(),
            id,
            &dir,
        )
    }

    pub fn program_status(&self, id: &str) -> Option<serde_json::Value> {
        let manifest = self.manifest(id)?;
        Some(self.programs.status(id, &manifest))
    }

    pub(super) fn pins(&self, id: &str, claims: bool) -> bool {
        claims || official::read_receipts(&self.config.data_dir).contains_key(id)
    }

    pub(super) fn link_programs(&self, id: &str) -> Option<LinkState> {
        let manifest = self.manifest(id)?;
        if manifest.contributions.programs.is_empty() {
            self.programs.unlink(id, false);
            return None;
        }
        let dir = self.folder(id)?;
        let official = self.pins(id, manifest.official);
        let grants = self.book.lock().get(id)?.clone();
        self.programs.link(Request {
            id: id.to_owned(),
            dir,
            manifest,
            official,
            approved_hash: grants.approved,
            approved_files: grants.files,
        })
    }

    pub(super) fn files_to_approve(&self, id: &str) -> Result<Option<String>, String> {
        let Some(manifest) = self.manifest(id) else {
            return Ok(None);
        };
        if !self.programs.pins_here() || !pins_files(&manifest, self.pins(id, manifest.official)) {
            return Ok(None);
        }
        let dir = self.folder(id).ok_or_else(|| FILES_UNREADABLE.to_owned())?;
        files_now(&dir)
            .map(Some)
            .map_err(|reason| format!("{FILES_UNREADABLE}: {reason}"))
    }

    fn files_still_approved(&self, id: &str) -> bool {
        let Ok(files) = self.files_to_approve(id) else {
            return false;
        };
        files.is_none()
            || self
                .book
                .lock()
                .get(id)
                .is_some_and(|grants| grants.files == files)
    }

    pub(super) fn runtime_manifest(
        &self,
        id: &str,
        dir: &Path,
        manifest: ManifestV3,
    ) -> Result<ManifestV3, String> {
        if !self.pins(id, manifest.official) {
            return Ok(manifest);
        }
        let verified = (dir == self.official_root().join(id))
            .then(|| {
                official::verified_manifest(
                    &self.official_catalog(),
                    &official::read_receipts(&self.config.data_dir),
                    id,
                    dir,
                )
            })
            .flatten();
        verified.ok_or_else(|| {
            self.unlink_programs(id, false);
            TAMPERED_OFFICIAL.to_owned()
        })
    }

    pub(super) fn reconcile_programs_at_start(&self) {
        let installed: BTreeSet<String> = self.ids().into_iter().collect();
        let eligible: BTreeSet<String> = installed
            .iter()
            .filter(|id| {
                self.manifest(id).is_some_and(|manifest| {
                    !manifest.contributions.programs.is_empty()
                        && self.files_verified_at_start(id, &manifest)
                }) && self
                    .effective(id)
                    .is_some_and(|effective| effective.enabled)
            })
            .cloned()
            .collect();
        let handoffs = self.official_handoffs(&eligible);
        self.programs.reconcile(&eligible, &installed, &handoffs);
    }

    fn official_handoffs(&self, eligible: &BTreeSet<String>) -> BTreeMap<String, BTreeSet<String>> {
        let catalog = self.official_catalog();
        let receipts = official::read_receipts(&self.config.data_dir);
        eligible
            .iter()
            .filter_map(|id| {
                let dir = self
                    .folder(id)
                    .filter(|dir| *dir == self.official_root().join(id))?;
                let verified = official::verified_manifest(&catalog, &receipts, id, &dir)?;
                let names = verified
                    .contributions
                    .programs
                    .iter()
                    .map(|program| program.name.clone())
                    .collect();
                Some((id.clone(), names))
            })
            .collect()
    }

    fn files_verified_at_start(&self, id: &str, manifest: &ManifestV3) -> bool {
        if !pins_files(manifest, self.pins(id, manifest.official)) {
            return true;
        }
        let Some(dir) = self.folder(id) else {
            return false;
        };
        let files = self
            .book
            .lock()
            .get(id)
            .and_then(|grants| grants.files.clone());
        self.programs.pins_here()
            && holds_files(&dir, files.as_deref())
            && self.programs.installed_holds(id, files.as_deref())
    }

    pub fn recheck_programs(&self, id: &str) {
        if self.programs.recheck(id).is_some() {
            self.env.changed();
        }
    }

    pub(super) fn migrate_at_start(self: &Arc<Self>) {
        let receipts = official::read_receipts(&self.config.data_dir);
        for id in self.ids() {
            if !receipts.contains_key(&id) || self.book.lock().get(&id).is_some() {
                continue;
            }
            match self.migrate_official_v2(&id) {
                Ok(outcome) => {
                    log::info!(target: "ardia_app::plugins::v3", "{id} migration: {outcome:?}")
                }
                Err(problem) => {
                    log::warn!(target: "ardia_app::plugins::v3", "{id} didn't migrate: {problem}")
                }
            }
        }
    }

    pub fn awaiting_v3_upgrade(&self, name: &str) -> bool {
        official::entry(&self.official_catalog(), name).is_some_and(|entry| entry.v3)
            && !official::read_receipts(&self.config.data_dir).contains_key(name)
            && migrate::legacy_installed(&self.config.data_dir, name)
    }

    pub fn legacy_upgrades_due(&self) -> Vec<String> {
        self.official_catalog()
            .into_iter()
            .filter(|entry| entry.v3)
            .map(|entry| entry.name)
            .filter(|name| {
                self.awaiting_v3_upgrade(name)
                    && migrate::legacy_enabled(&self.config.data_dir, name)
            })
            .collect()
    }

    pub fn upgrade_legacy_officials(self: &Arc<Self>) -> BTreeMap<String, Result<(), String>> {
        let Some(transport) = self.official_transport.lock().clone() else {
            return BTreeMap::new();
        };
        let mut upgraded = BTreeMap::new();
        for name in self.legacy_upgrades_due() {
            if self.closing() {
                break;
            }
            let delivered = self.deliver_official(&name, transport.as_ref()).map(|_| ());
            if let Err(problem) = &delivered {
                log::warn!(target: "ardia_app::plugins::v3", "{name} didn't move to its manifest 3 copy: {problem}");
            }
            upgraded.insert(name, delivered);
        }
        if !upgraded.is_empty() {
            self.env.changed();
        }
        upgraded
    }

    pub fn notify_changed(&self) {
        self.env.changed();
    }

    pub(super) fn intact(&self, name: &str) -> bool {
        official::intact_copy(
            &official::read_receipts(&self.config.data_dir),
            name,
            &self.official_root().join(name),
        )
    }

    pub fn official_plugins(&self) -> Vec<OfficialPlugin> {
        let mut shown: Vec<OfficialPlugin> = self
            .official_catalog()
            .into_iter()
            .map(|entry| {
                let offered = entry.url.is_some();
                OfficialPlugin {
                    name: entry.name,
                    title: entry.title,
                    blurb: entry.blurb,
                    icon: entry.icon,
                    state: if offered {
                        OfficialPluginState::Available
                    } else {
                        OfficialPluginState::Unsupported
                    },
                    version: Some(entry.version).filter(|version| !version.is_empty()),
                    update: None,
                    example: entry.example.filter(|_| offered),
                }
            })
            .collect();
        for soon in crate::plugins::folders::bundled_coming_soon() {
            if !crate::plugins::folders::experiment_on(&soon.experiment)
                || shown.iter().any(|plugin| plugin.name == soon.name)
            {
                continue;
            }
            shown.push(OfficialPlugin {
                name: soon.name,
                title: soon.title,
                blurb: soon.blurb,
                icon: soon.icon,
                state: OfficialPluginState::ComingSoon,
                version: None,
                update: None,
                example: None,
            });
        }
        self.show_officials(&mut shown);
        shown
    }

    pub fn show_officials(&self, shown: &mut [OfficialPlugin]) {
        let catalog = self.official_catalog();
        let receipts = official::read_receipts(&self.config.data_dir);
        for plugin in shown {
            let newest = official::entry(&catalog, &plugin.name).map(|entry| entry.version.clone());
            match receipts.get(&plugin.name) {
                Some(receipt) if self.intact(&plugin.name) => {
                    plugin.state = OfficialPluginState::Installed;
                    plugin.version = Some(receipt.version.clone()).filter(|v| !v.is_empty());
                    plugin.update =
                        newest.filter(|_| !official::up_to_date(&catalog, &receipts, &plugin.name));
                }
                Some(_) => {
                    plugin.state = OfficialPluginState::Available;
                    plugin.version = None;
                    plugin.update = None;
                }
                None if self.awaiting_v3_upgrade(&plugin.name) => {
                    plugin.update = newest;
                }
                None => {}
            }
        }
    }

    pub fn official_receipt(&self, name: &str) -> Option<Receipt> {
        official::read_receipts(&self.config.data_dir).remove(name)
    }

    pub fn serves_official(&self, name: &str) -> bool {
        official::entry(&self.official_catalog(), name).is_some_and(|entry| entry.v3)
            || self.official_receipt(name).is_some()
    }

    pub fn owns_official(&self, name: &str) -> bool {
        self.official_receipt(name).is_some()
    }

    pub fn removal_identity(&self, name: &str) -> Option<RemovalIdentity> {
        self.official_receipt(name).map(|receipt| RemovalIdentity {
            official: true,
            folder_id: format!("v3:{}:{}", receipt.sha256, receipt.digest),
        })
    }

    pub fn official_detail(&self, name: &str) -> Option<PluginDetail> {
        self.official_receipt(name)?;
        let manifest = self.manifest(name);
        let running = self.is_running(name);
        let enabled = self
            .effective(name)
            .is_some_and(|effective| effective.enabled);
        let mut problems = self
            .plugins
            .lock()
            .get(name)
            .map(|entry| entry.problems.clone())
            .unwrap_or_default();
        if !self.intact(name) && !problems.iter().any(|p| p == TAMPERED_OFFICIAL) {
            problems.push(TAMPERED_OFFICIAL.to_owned());
        }
        let needs_review = manifest
            .as_ref()
            .is_some_and(|m| super::super::grants::needs_review(m, self.book.lock().get(name)));
        Some(PluginDetail {
            name: name.to_owned(),
            title: manifest
                .as_ref()
                .map_or_else(|| name.to_owned(), |m| m.name.clone()),
            version: manifest
                .as_ref()
                .map(|m| m.version.clone())
                .filter(|v| !v.is_empty()),
            description: manifest
                .as_ref()
                .map(|m| m.description.clone())
                .unwrap_or_default(),
            icon: None,
            loads: manifest.is_some(),
            official: true,
            ignores_user_folder: false,
            active: running,
            enabled,
            needs_review,
            review: if needs_review {
                ardia_ui::host::PluginReview::Manifest
            } else {
                ardia_ui::host::PluginReview::None
            },
            status: running.then(|| "Running".to_owned()),
            program: None,
            programs: manifest
                .as_ref()
                .map(|m| {
                    m.contributions
                        .programs
                        .iter()
                        .map(|p| p.name.clone())
                        .collect()
                })
                .unwrap_or_default(),
            full_control: false,
            consent: Vec::new(),
            problems,
            password_manager: false,
            plugins_folder: self.official_root().display().to_string(),
            unsaved: false,
            auto_update: None,
        })
    }

    pub fn linked_programs(&self, name: &str) -> Vec<LinkedProgram> {
        let version = self
            .manifest(name)
            .map(|manifest| manifest.version)
            .filter(|version| !version.is_empty());
        match self.programs.state(name) {
            Some(LinkState::Linked { linked, .. }) => linked
                .into_iter()
                .map(|program| LinkedProgram {
                    program,
                    version: version.clone(),
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn plugin_programs(&self) -> Vec<PluginPrograms> {
        self.ids()
            .into_iter()
            .filter_map(|plugin| {
                let manifest = self.manifest(&plugin)?;
                if manifest.contributions.programs.is_empty() {
                    return None;
                }
                let status = match self.programs.state(&plugin)? {
                    LinkState::Linking => ProgramsStatus::Linking,
                    LinkState::Linked {
                        linked,
                        failed,
                        bin_dir,
                        ..
                    } => ProgramsStatus::Linked {
                        linked,
                        refused: failed.into_iter().collect(),
                        bin_dir,
                    },
                    LinkState::Failed(reason) => ProgramsStatus::Failed { reason },
                };
                Some(PluginPrograms {
                    plugin,
                    title: manifest.name,
                    programs: manifest
                        .contributions
                        .programs
                        .into_iter()
                        .map(|program| program.name)
                        .collect(),
                    status,
                })
            })
            .collect()
    }

    pub fn relink_programs(&self, id: &str) -> Result<(), String> {
        let result = self.programs.relink(id).map(|_| ());
        self.env.changed();
        result
    }

    pub fn turn_on_approved(self: &Arc<Self>, id: &str) -> bool {
        let Some(manifest) = self.manifest(id) else {
            return false;
        };
        let hash = manifest.capability_hash();
        let saved = self
            .book
            .lock()
            .get(id)
            .filter(|grants| grants.approved == hash)
            .map(|grants| reviewed(&hash, grants.files.as_deref()));
        saved.is_some_and(|reviewed| {
            self.files_still_approved(id)
                && self.set_toggle(id, AccessToggle::Enabled, true, &reviewed)
        })
    }

    pub(super) fn unlink_programs(&self, id: &str, uninstalled: bool) {
        self.programs.unlink(id, uninstalled);
    }

    pub(super) fn programs_module(&self, ctx: &Arc<PluginCtx>) -> Option<HostModule> {
        host::programs::wanted(ctx).then(|| host::programs::module(ctx, &self.programs))
    }
}
