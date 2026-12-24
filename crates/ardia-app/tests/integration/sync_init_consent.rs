use ardia_app::sync_engine::ui_bridge;
use ardia_ui::UiHost;
use serde_json::json;

use super::sync_init::{blocked_sync_doc, coordinator};
use crate::common::pump_until;

#[test]
fn a_cold_sync_start_begun_with_sharing_off_counts_nothing_after_sharing_turns_on() {
    let _scope = ardia_telemetry::scope::isolated();
    let telemetry_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        telemetry_dir.path().join("telemetry.json"),
        json!({"version": 2, "sharing": false, "installId": "11111111-2222-4333-8444-555555555555", "decidedAt": 1, "askDoneAt": 1, "epoch": "sync-init-off"}).to_string(),
    )
    .unwrap();
    let (client, _) = ardia_telemetry::client::start(ardia_telemetry::Config {
        data_dir: telemetry_dir.path().to_path_buf(),
        info: ardia_telemetry::AppInfo {
            isolated: true,
            ..ardia_telemetry::AppInfo::default()
        },
        url: None,
        poster: None,
        continuing: true,
        launch_props: serde_json::Map::new(),
    });
    assert!(ardia_telemetry::consent_now().is_none());
    let dir = tempfile::tempdir().unwrap();
    let (_, release) = blocked_sync_doc(dir.path());
    let app = coordinator(dir.path());
    app.sync_command(ardia_ui::host::SyncCommand::Refresh);
    app.pump();
    client.set_sharing(true, ardia_telemetry::SharingSource::Settings, None);
    let on = ardia_telemetry::consent_now();
    assert!(on.is_some());
    drop(release);
    pump_until(&app, |app| ui_bridge::running(app).is_some());
    let fields = ardia_telemetry::counts::take(on.as_ref());
    assert!(
        fields.get("sync_cold_inits").is_none() && fields.get("sync_cold_init_ms").is_none(),
        "a cold start begun with sharing off was counted after it turned on: {fields:?}"
    );
    app.begin_shutdown();
    ardia_telemetry::client::stop();
}
