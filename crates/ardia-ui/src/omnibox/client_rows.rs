use ardia_state::client_sites::{
    ClientSiteGroup, IDLE_ROWS, TOTAL_ROWS, TYPED_ROWS, idle_client_site_rows,
    typed_client_site_rows, with_client_site_rows,
};
use ardia_state::omnibox::suggest::SuggestionResult;

pub struct BarText<'a> {
    pub typed: &'a str,
    pub edited: bool,
    pub scoped: bool,
    pub idle: bool,
}

pub fn lists_client_sites(groups: &[ClientSiteGroup], text: &BarText<'_>) -> bool {
    !groups.is_empty() && !text.scoped && text.typed.trim().is_empty()
}

pub fn with_client_sites(
    groups: &[ClientSiteGroup],
    mut result: SuggestionResult,
    text: &BarText<'_>,
) -> SuggestionResult {
    if groups.is_empty() || text.scoped {
        return result;
    }
    if text.typed.trim().is_empty() {
        let rows = idle_client_site_rows(groups, IDLE_ROWS);
        if text.idle {
            result.items.extend(rows);
        } else {
            result.items = rows;
        }
        return result;
    }
    if !text.edited {
        return result;
    }
    let rows = typed_client_site_rows(groups, text.typed, TYPED_ROWS);
    result.items = with_client_site_rows(std::mem::take(&mut result.items), rows, TOTAL_ROWS);
    result
}
