use super::*;
use crate::shopify_preview::{PreviewKept, is_web_page};

impl Tx<'_> {
    pub(super) fn open_in_incognito(
        &mut self,
        tab: &TabId,
        url: String,
        preview: PreviewKept,
    ) -> Result<(), ActionError> {
        let source = self.require_tab(tab)?;
        let from = self.require_window(&source.window_id)?;
        if source.profile_id.is_incognito() || from.kind == WindowKind::Incognito {
            return Err(ActionError::Invalid("the page is already private"));
        }
        if !is_web_page(&url) {
            return Err(ActionError::Invalid(
                "only web pages open in a private window",
            ));
        }
        let opened = self.open_window(
            WindowKind::Incognito,
            Some(source.profile_id.clone()),
            Some(url),
            None,
        )?;
        if from.kind == WindowKind::LittleArdia {
            let tabs = from.tab_ids.clone();
            self.remove_tabs(&tabs, false);
            self.close_window(&from.id, false);
            self.out
                .counts
                .push(("open_in_incognito_from_little_ardia", 1));
        }
        self.focus_window(&opened)?;
        self.out.window = Some(opened);
        self.out.counts.push(("open_in_incognito", 1));
        self.out.counts.push((preview.count_field(), 1));
        Ok(())
    }
}
