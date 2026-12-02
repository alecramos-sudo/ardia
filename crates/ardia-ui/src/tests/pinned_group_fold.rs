use ardia_state::{Action, GroupId, TabId};
use gpui::TestAppContext;

use super::support::{Browser, tab_row_selector};

struct Folder {
    browser: Browser,
    group: GroupId,
    awake: Vec<TabId>,
    sleeping: TabId,
}

fn pinned_folder_with_an_open_and_a_sleeping_tab(cx: &mut TestAppContext) -> Folder {
    let browser = Browser::open(cx);
    let outside = browser.active();
    let tabs: Vec<TabId> = (0..3)
        .map(|i| browser.new_tab(cx, &format!("https://kept{i}.test/")))
        .collect();
    browser.settle_rows(cx);
    browser.act(
        cx,
        Action::GroupTabs {
            tabs: tabs.clone(),
            name: "Pinned".into(),
            pinned: true,
        },
    );
    let group = browser
        .state()
        .group_of(tabs[0].as_str())
        .expect("a pinned group")
        .id
        .clone();
    browser.act(cx, Action::ActivateTab { tab: outside });
    browser.act(
        cx,
        Action::SleepTabs {
            tabs: vec![tabs[2].clone()],
        },
    );
    assert!(
        browser
            .state()
            .tab(tabs[2].as_str())
            .is_some_and(|t| t.page.is_asleep())
    );
    browser.redraw(cx);
    browser.settle_rows(cx);
    Folder {
        browser,
        group,
        awake: tabs[..2].to_vec(),
        sleeping: tabs[2].clone(),
    }
}

fn row_shown(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) -> bool {
    browser.bounds(cx, tab_row_selector(tab)).is_some()
}

#[gpui::test]
fn clicking_a_pinned_group_header_folds_it_over_every_open_tab(cx: &mut TestAppContext) {
    let folder = pinned_folder_with_an_open_and_a_sleeping_tab(cx);
    let browser = &folder.browser;
    let group = browser.state().groups[&folder.group].clone();
    assert!(group.pinned && !group.collapsed, "{group:?}");
    browser.click(cx, "group-header");
    browser.settle_rows(cx);
    let folded = browser.state().groups[&folder.group].clone();
    assert!(folded.collapsed, "the click folds the pinned group");
    assert_eq!(
        folded.shown_tab_ids.as_deref(),
        Some(&folder.awake[..]),
        "every open tab stays under the header"
    );
    for tab in &folder.awake {
        assert!(row_shown(browser, cx, tab), "{tab:?} keeps its row");
    }
    assert!(
        !row_shown(browser, cx, &folder.sleeping),
        "the sleeping tab folds away"
    );
    browser.click(cx, "group-header");
    browser.settle_rows(cx);
    let hidden = browser.state().groups[&folder.group].clone();
    assert!(
        hidden.collapsed,
        "a click on the kept rows' header hides them first"
    );
    assert_eq!(hidden.shown_tab_ids, None);
    for tab in &folder.awake {
        assert!(!row_shown(browser, cx, tab), "{tab:?} folds away");
    }
    browser.click(cx, "group-header");
    browser.settle_rows(cx);
    let opened = browser.state().groups[&folder.group].clone();
    assert!(!opened.collapsed);
    assert_eq!(opened.shown_tab_ids, None);
    assert!(row_shown(browser, cx, &folder.sleeping));
}
