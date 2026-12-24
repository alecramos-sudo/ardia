#[cfg(test)]
use ardia_state::model::PageEngine;
pub use ardia_webkit::telemetry::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_need_consent_and_reset_when_taken() {
        let _started = crate::telemetry::test_client::start(true);
        let take = || take_for(ardia_telemetry::consent_now().as_ref());
        set_allowed(false);
        note_site_move(SiteMoveOutcome::Moved, true);
        set_allowed(true);
        let _ = take();
        note_site_move(SiteMoveOutcome::Moved, true);
        note_engine_swap(
            PageEngine::Webkit,
            EngineSwap {
                ms: 120.4,
                scroll: true,
                ..EngineSwap::default()
            },
        );
        note_engine_swap(
            PageEngine::Chromium,
            EngineSwap {
                ms: 300.0,
                ..EngineSwap::default()
            },
        );
        note_cookies_carried(PageEngine::Webkit, 4);
        note_webkit_count("errorPageRetry");
        note_webkit_count("blockerStrictBlocked");
        note_webkit_count("unknownName");
        note_protected_video_refusal(Some("licence"), true, false);
        note_webkit_media_fault("media_error_decode", true, false);
        note_webkit_media_fault("made_up", true, true);
        let taken = take();
        assert_eq!(taken["engine_site_moves"], 1);
        assert_eq!(taken["engine_site_moves_opened_tabs"], 1);
        assert_eq!(taken["engine_switches"], 2);
        assert_eq!(taken["engine_switches_to_webkit"], 1);
        assert_eq!(taken["engine_switch_ms_total"], 420);
        assert_eq!(taken["engine_switch_ms_max"], 300);
        assert_eq!(taken["engine_switch_scroll_carried"], 1);
        assert_eq!(taken["engine_switch_cookies_to_webkit"], 4);
        assert_eq!(taken["webkit_error_page_retries"], 1);
        assert_eq!(taken["webkit_blocker_strict_blocks"], 1);
        assert_eq!(taken["drm_refusals_licence"], 1);
        assert_eq!(taken["webkit_fault_media_error_decode"], 1);
        assert_eq!(taken["webkit_faults_muted"], 1);
        assert!(!taken.contains_key("webkit_faults_blocker_active"));
        assert_eq!(take()["engine_switches"], 0);
        assert_eq!(media_fault_reasons().len(), 42);
        set_allowed(false);
    }
}
