use super::*;

pub(super) fn shoot_the_sidebar_extension_row() {
    let mut shot = Shot::open(|host, _| {
        host.set_extensions(
            ["Alpha", "Bravo", "Charlie"]
                .into_iter()
                .enumerate()
                .map(|(index, name)| ardia_ui::host_data::ExtensionItem {
                    id: format!("ext-{index}"),
                    name: name.into(),
                    enabled: true,
                    pinned: true,
                    pinned_index: Some(index as u32),
                    has_action: true,
                    ..ardia_ui::host_data::ExtensionItem::default()
                })
                .collect(),
        );
    });
    for (key, value) in [("addressBar", "sidebar"), ("addressBarButtons", "hover")] {
        shot.act(Action::UpdateSettings {
            patch: SettingsPatch::new().set(key, value),
            from_sync: false,
        });
    }
    shot.film_frame("sidebar-extension-row", 0, 240, 150);
    shot.pointer(Point {
        x: gpui::px(100.0),
        y: gpui::px(ardia_theme::layout::sidebar::HEADER + 17.0),
    });
    shot.film_frame("sidebar-extension-row", 1, 240, 150);
}
