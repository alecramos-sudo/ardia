mod common;

use ardia_state::actions::{Action, ActionError, Outcome};
use ardia_state::ids::{ProfileId, WindowId};
use ardia_state::shopify_preview::PreviewKept;
use ardia_state::windows::WindowKind;
use common::{World, check_invariants};

const SHOP: &str = "https://shop.example.com/collections/gifts";

fn counted(outcome: &Outcome, field: &str) -> u64 {
    outcome
        .counts
        .iter()
        .filter(|(name, _)| *name == field)
        .map(|(_, by)| by)
        .sum()
}

fn private_windows(w: &World) -> Vec<WindowId> {
    w.state
        .windows
        .values()
        .filter(|win| win.kind == WindowKind::Incognito)
        .map(|win| win.id.clone())
        .collect()
}

fn little(w: &mut World, profile: &ProfileId, url: &str) -> WindowId {
    w.act(Action::OpenWindow {
        kind: WindowKind::LittleArdia,
        profile: Some(profile.clone()),
        url: Some(url.into()),
        frame: None,
    })
    .window
    .expect("a Little Ardia window")
}

#[test]
fn a_page_opens_as_a_new_load_in_a_private_window_of_its_profile_and_the_tab_stays() {
    let mut w = World::new();
    let main = w.open();
    let tab = w.open_tab(&main, SHOP);
    let personal = w.default_profile();
    let url = format!("{SHOP}?preview_theme_id=77");
    let outcome = w.act(Action::OpenInIncognito {
        tab: tab.clone(),
        url: url.clone(),
        preview: PreviewKept::Theme,
    });
    let opened = private_windows(&w);
    assert_eq!(opened.len(), 1);
    let private = &w.state.windows[&opened[0]];
    assert!(private.profile_id.is_incognito());
    assert_eq!(private.profile_id.incognito_original(), personal);
    assert_eq!(w.urls(&opened[0]), vec![url]);
    assert_ne!(
        w.order(&opened[0]),
        vec![tab.clone()],
        "a new load, never the moved tab"
    );
    assert_eq!(w.state.tabs[&tab].window_id, main);
    assert_eq!(w.state.tabs[&tab].url, SHOP);
    assert_eq!(w.state.focus_order[0], opened[0]);
    assert_eq!(outcome.window.as_ref(), Some(&opened[0]));
    assert_eq!(counted(&outcome, "open_in_incognito"), 1);
    assert_eq!(counted(&outcome, "open_in_incognito_preview_theme"), 1);
    assert_eq!(counted(&outcome, "open_in_incognito_from_little_ardia"), 0);
    check_invariants(&w.state);
}

#[test]
fn little_ardia_closes_after_its_page_opens_privately_and_leaves_nothing_in_recently_closed() {
    let mut w = World::new();
    w.open();
    let personal = w.default_profile();
    let small = little(&mut w, &personal, SHOP);
    let tab = w.active(&small);
    let closed_before = w.state.closed.tabs.len();
    let outcome = w.act(Action::OpenInIncognito {
        tab,
        url: SHOP.into(),
        preview: PreviewKept::None,
    });
    assert!(!w.state.windows.contains_key(&small));
    let opened = private_windows(&w);
    assert_eq!(opened.len(), 1);
    assert_eq!(w.urls(&opened[0]), vec![SHOP.to_owned()]);
    assert_eq!(w.state.closed.tabs.len(), closed_before);
    assert_eq!(counted(&outcome, "open_in_incognito"), 1);
    assert_eq!(counted(&outcome, "open_in_incognito_from_little_ardia"), 1);
    assert_eq!(counted(&outcome, "open_in_incognito_preview_none"), 1);
    check_invariants(&w.state);
}

#[test]
fn only_web_pages_outside_private_windows_open_in_incognito() {
    let mut w = World::new();
    let main = w.open();
    let tab = w.open_tab(&main, SHOP);
    assert!(matches!(
        w.try_act(Action::OpenInIncognito {
            tab: tab.clone(),
            url: "ardia://settings".into(),
            preview: PreviewKept::None,
        }),
        Err(ActionError::Invalid(_))
    ));
    let private = w
        .act(Action::OpenWindow {
            kind: WindowKind::Incognito,
            profile: None,
            url: Some(SHOP.into()),
            frame: None,
        })
        .window
        .expect("a private window");
    let private_tab = w.active(&private);
    assert!(matches!(
        w.try_act(Action::OpenInIncognito {
            tab: private_tab,
            url: SHOP.into(),
            preview: PreviewKept::None,
        }),
        Err(ActionError::Invalid(_))
    ));
    assert_eq!(private_windows(&w), vec![private]);
}
