use ardia_state::client_sites::{CLIENT_SITES_PROVIDER, ClientSiteGroup, client_site_groups};
use ardia_state::omnibox::suggest::Suggestion;
use ardia_state::windows::WindowKind;
use gpui::{MouseButton, TestAppContext, VisualTestContext};
use serde_json::json;

use super::support::{Browser, CLICK_REACH, tab_row};
use crate::mock::HostCall;

fn groups() -> Vec<ClientSiteGroup> {
    let site = |name: &str, domain: Option<&str>, shop: &str, dev: bool| json!({"name": name, "domain": domain, "shop": shop, "dev": dev});
    let mut north: Vec<serde_json::Value> = (0..6)
        .map(|i| {
            site(
                &format!("North {i}"),
                None,
                &format!("north-{i}.myshopify.com"),
                false,
            )
        })
        .collect();
    north.push(site(
        "Acorn Supply",
        Some("acorn.example"),
        "example-acorn-supply.myshopify.com",
        false,
    ));
    north.push(site(
        "Acorn Dev",
        None,
        "example-acorn-dev.myshopify.com",
        true,
    ));
    client_site_groups(&json!({"groups": [
        {"id": "north", "name": "North", "sites": north},
        {"id": "south", "name": "South", "sites": [
            site("Birch Home", Some("birch.example.org"), "example-birch-home.myshopify.com", false),
            site("Cedar Lab", None, "example-cedar-lab.myshopify.com", false),
        ]},
    ]}))
    .expect("the sample reads")
}

fn private_browser(cx: &mut TestAppContext) -> Browser {
    Browser::open_kind(cx, WindowKind::Incognito, |host| {
        host.set_client_sites(groups())
    })
}

fn client_titles(browser: &Browser, cx: &mut TestAppContext) -> Vec<String> {
    browser.view(cx, |view| {
        view.panel
            .result
            .items
            .iter()
            .filter_map(|item| match item {
                Suggestion::Provider {
                    provider_id, title, ..
                } if provider_id == CLIENT_SITES_PROVIDER => Some(title.clone()),
                _ => None,
            })
            .collect()
    })
}

fn navigated(browser: &Browser) -> Option<String> {
    browser
        .host
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            HostCall::Navigate { input, .. } => Some(input),
            _ => None,
        })
}

#[gpui::test]
fn a_private_windows_empty_bar_lists_client_sites_shared_between_groups(cx: &mut TestAppContext) {
    let browser = private_browser(cx);
    browser.keys(cx, "cmd-l");
    browser.keys(cx, "backspace");
    assert_eq!(
        client_titles(&browser, cx),
        [
            "Acorn Supply",
            "North 0",
            "North 1",
            "North 2",
            "North 3",
            "North 4",
            "Birch Home",
            "Cedar Lab"
        ],
        "eight rows at most, shared between the groups"
    );
}

#[gpui::test]
fn a_new_tab_in_a_private_window_lists_client_sites_under_its_open_tabs(cx: &mut TestAppContext) {
    let browser = private_browser(cx);
    browser.keys(cx, "cmd-t");
    let titles = client_titles(&browser, cx);
    assert_eq!(titles.len(), 8);
    assert_eq!(titles.first().map(String::as_str), Some("Acorn Supply"));
}

#[gpui::test]
fn typing_in_a_private_window_finds_client_sites_and_dev_finds_dev_stores(cx: &mut TestAppContext) {
    let browser = private_browser(cx);
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "acorn");
    assert_eq!(client_titles(&browser, cx), ["Acorn Supply", "Acorn Dev"]);
    browser.keys(cx, "cmd-a");
    browser.typed(cx, "dev");
    assert_eq!(client_titles(&browser, cx), ["Acorn Dev"]);
    browser.keys(cx, "cmd-a");
    browser.typed(cx, "south");
    assert_eq!(client_titles(&browser, cx), ["Birch Home", "Cedar Lab"]);
}

#[gpui::test]
fn picking_a_client_site_opens_its_primary_domain_and_is_counted(cx: &mut TestAppContext) {
    let sharing = super::sharing::on("client-site-pick");
    let browser = private_browser(cx);
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "birch");
    let at = browser.view(cx, |view| {
        view.panel.result.items.iter().position(|item| {
            matches!(item, Suggestion::Provider { provider_id, .. } if provider_id == CLIENT_SITES_PROVIDER)
        })
    });
    let at = at.expect("the Birch Home row");
    for _ in 0..at {
        browser.keys(cx, "down");
    }
    browser.keys(cx, "enter");
    assert_eq!(
        navigated(&browser).as_deref(),
        Some("https://birch.example.org/")
    );
    assert_eq!(sharing.taken("client_site_picks"), 1);
}

#[gpui::test]
fn a_regular_window_never_lists_client_sites(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| host.set_client_sites(groups()));
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "acorn");
    assert!(client_titles(&browser, cx).is_empty());
    browser.keys(cx, "cmd-a");
    browser.keys(cx, "backspace");
    assert!(client_titles(&browser, cx).is_empty());
}

fn open_tab_menu(browser: &Browser, cx: &mut TestAppContext, tab: &ardia_state::TabId) {
    browser.settle_rows(cx);
    let row = tab_row(browser, cx, tab);
    cx.executor().advance_clock(CLICK_REACH);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(row.center(), MouseButton::Right, gpui::Modifiers::none());
    visual.simulate_mouse_up(row.center(), MouseButton::Right, gpui::Modifiers::none());
    visual.run_until_parked();
}

fn incognito_asks(browser: &Browser) -> Vec<ardia_state::TabId> {
    browser
        .host
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            HostCall::OpenInIncognito(tab) => Some(tab),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn the_tab_menus_open_in_incognito_asks_for_the_page_in_a_private_window(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.new_tab(cx, "https://shop.example.com/collections/gifts");
    open_tab_menu(&browser, cx, &tab);
    browser.click(cx, "menu-item:openInIncognito");
    assert_eq!(incognito_asks(&browser), vec![tab.clone()]);
    assert_eq!(
        browser
            .state()
            .tab(tab.as_str())
            .map(|t| t.window_id.clone()),
        Some(browser.window.clone()),
        "the tab stays where it was"
    );
}

#[gpui::test]
fn a_page_off_the_web_cant_open_in_incognito(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.new_tab(cx, "about:blank");
    open_tab_menu(&browser, cx, &tab);
    browser.click(cx, "menu-item:openInIncognito");
    assert!(incognito_asks(&browser).is_empty());
}

#[gpui::test]
fn a_private_windows_tab_menu_has_no_open_in_incognito(cx: &mut TestAppContext) {
    let browser = Browser::open_kind(cx, WindowKind::Incognito, |_| {});
    let tab = browser.active();
    open_tab_menu(&browser, cx, &tab);
    assert!(
        browser.bounds(cx, "menu-item:duplicate").is_some(),
        "the menu is open"
    );
    assert!(browser.bounds(cx, "menu-item:openInIncognito").is_none());
}
