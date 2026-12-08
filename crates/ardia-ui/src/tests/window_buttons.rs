use ardia_state::downloads::{Download, DownloadState};
use ardia_state::settings::SettingsPatch;
use ardia_state::shortcuts::Platform;
use ardia_state::{Action, DownloadId, ProfilePatch};
use ardia_theme::ProfileColor;
use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext};

use super::support::Browser;
use crate::UiHost;
use crate::window::caption_buttons::draw_as;

const LIGHT: f32 = 14.0;
const LIGHT_PITCH: f32 = 23.0;

struct DrawnAsLinux;

impl DrawnAsLinux {
    fn on() -> DrawnAsLinux {
        draw_as(Some(Platform::Linux));
        DrawnAsLinux
    }
}

impl Drop for DrawnAsLinux {
    fn drop(&mut self) {
        draw_as(None);
    }
}

fn set(browser: &Browser, cx: &mut TestAppContext, key: &str, value: &str) {
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set(key, value),
            from_sync: false,
        },
    );
    browser.redraw(cx);
}

const CAPTIONS: [&str; 3] = ["caption-minimize", "caption-maximize", "caption-close"];
const LIGHTS: [&str; 3] = [
    "traffic-light-close",
    "traffic-light-minimize",
    "traffic-light-zoom",
];
const NAV: [&str; 3] = ["arc-back", "arc-forward", "arc-reload"];

struct Row<'a> {
    browser: &'a Browser,
    case: String,
}

impl Row<'_> {
    fn at(&self, cx: &mut TestAppContext, selector: &'static str) -> Bounds<Pixels> {
        self.browser
            .bounds(cx, selector)
            .unwrap_or_else(|| panic!("{}: {selector} is drawn", self.case))
    }

    fn absent(&self, cx: &mut TestAppContext, selectors: &[&'static str]) {
        for selector in selectors {
            assert!(
                self.browser.bounds(cx, selector).is_none(),
                "{}: no {selector}",
                self.case
            );
        }
    }

    fn left_to_right(&self, cx: &mut TestAppContext, selectors: &[&'static str]) -> Pixels {
        let placed: Vec<_> = selectors.iter().map(|s| self.at(cx, s)).collect();
        for (pair, names) in placed.windows(2).zip(selectors.windows(2)) {
            let (a, b) = (pair[0], pair[1]);
            assert!(
                a.right() <= b.left(),
                "{}: {} {a:?} ends before {} {b:?}",
                self.case,
                names[0],
                names[1]
            );
            assert!(
                (a.center().y - b.center().y).abs() < gpui::px(1.0),
                "{}: {} and {} share a row",
                self.case,
                names[0],
                names[1]
            );
        }
        placed[0].center().y
    }
}

fn middle(browser: &Browser, cx: &mut TestAppContext) -> Pixels {
    browser
        .handle
        .update(cx, |_, window, _| window.viewport_size().width / 2.0)
        .expect("the window is open")
}

fn sidebar_right(browser: &Browser, cx: &mut TestAppContext) -> Pixels {
    browser
        .bounds(cx, "sidebar-header")
        .expect("the sidebar header is drawn")
        .right()
}

#[gpui::test]
fn linux_sidebar_top_row_follows_each_window_buttons_style(cx: &mut TestAppContext) {
    let _linux = DrawnAsLinux::on();
    let browser = Browser::open(cx);
    browser.new_tab(cx, "https://example.com/");
    set(&browser, cx, "addressBar", "sidebar");
    let row = |style: &str| Row {
        browser: &browser,
        case: format!("address in the sidebar, {style}"),
    };

    set(&browser, cx, "windowButtons", "hidden");
    let hidden = row("hidden");
    hidden.absent(cx, &CAPTIONS);
    hidden.absent(cx, &LIGHTS);
    hidden.left_to_right(
        cx,
        &[
            "arc-sidebar-toggle",
            "arc-back",
            "arc-forward",
            "arc-reload",
            "app-menu",
        ],
    );
    let toggle = hidden.at(cx, "arc-sidebar-toggle");
    assert!(
        toggle.left() < gpui::px(20.0),
        "the toggle takes the far left: {toggle:?}"
    );
    let menu = hidden.at(cx, "app-menu");
    assert!(
        sidebar_right(&browser, cx) - menu.right() < gpui::px(16.0),
        "the menu sits at the far right: {menu:?}"
    );

    set(&browser, cx, "windowButtons", "native");
    let native = row("native");
    native.absent(cx, &LIGHTS);
    let captions_y = native.left_to_right(
        cx,
        &[
            "app-menu",
            "caption-minimize",
            "caption-maximize",
            "caption-close",
        ],
    );
    let nav_y = native.left_to_right(
        cx,
        &[
            "arc-sidebar-toggle",
            "arc-back",
            "arc-forward",
            "arc-reload",
        ],
    );
    assert!(
        captions_y < nav_y,
        "the window buttons get their own row above the toggle and nav"
    );
    let menu = native.at(cx, "app-menu");
    assert!(menu.left() < gpui::px(20.0), "{menu:?}");

    set(&browser, cx, "windowButtons", "trafficLights");
    let lights = row("traffic lights");
    lights.absent(cx, &CAPTIONS);
    let lights_y = lights.left_to_right(
        cx,
        &[
            "traffic-light-close",
            "traffic-light-minimize",
            "traffic-light-zoom",
            "app-menu",
        ],
    );
    let nav_y = lights.left_to_right(
        cx,
        &[
            "arc-sidebar-toggle",
            "arc-back",
            "arc-forward",
            "arc-reload",
        ],
    );
    assert!(
        lights_y < nav_y,
        "the lights and menu get their own row above the toggle and nav"
    );
    let menu = lights.at(cx, "app-menu");
    assert!(sidebar_right(&browser, cx) - menu.right() < gpui::px(16.0));
    let scale = crate::scale::current();
    let placed: Vec<_> = LIGHTS.iter().map(|s| lights.at(cx, s)).collect();
    for (index, light) in placed.iter().enumerate() {
        assert!((f32::from(light.size.width) / scale - LIGHT).abs() < 0.01);
        if index > 0 {
            let step = f32::from(light.center().x - placed[index - 1].center().x) / scale;
            assert!((step - LIGHT_PITCH).abs() < 0.01, "{step}");
        }
    }
}

#[gpui::test]
fn linux_reload_stays_in_the_sidebar_at_its_default_width(cx: &mut TestAppContext) {
    let _linux = DrawnAsLinux::on();
    let browser = Browser::open(cx);
    browser.new_tab(cx, "https://example.com/");
    set(&browser, cx, "addressBar", "sidebar");
    set(
        &browser,
        cx,
        "sidebarWidth",
        &ardia_theme::layout::DEFAULT_SIDEBAR_WIDTH.to_string(),
    );
    for style in ["hidden", "native", "trafficLights"] {
        set(&browser, cx, "windowButtons", style);
        for selector in NAV {
            assert!(
                browser.bounds(cx, selector).is_some(),
                "{style}: {selector} fits at the default width"
            );
        }
    }
}

#[gpui::test]
fn linux_toolbar_and_top_tabs_follow_each_window_buttons_style(cx: &mut TestAppContext) {
    let _linux = DrawnAsLinux::on();
    let browser = Browser::open(cx);
    for layout in ["sidebar", "top"] {
        set(&browser, cx, "tabLayout", layout);
        let middle = middle(&browser, cx);
        let row = |style: &str| Row {
            browser: &browser,
            case: format!("{layout}, {style}"),
        };

        set(&browser, cx, "windowButtons", "native");
        let native = row("native");
        native.absent(cx, &LIGHTS);
        native.left_to_right(
            cx,
            &[
                "app-menu",
                "caption-minimize",
                "caption-maximize",
                "caption-close",
            ],
        );
        let corner = native.at(cx, "caption-corner");
        assert!(
            corner.left() > middle,
            "{layout}: at the top right {corner:?}"
        );
        for selector in CAPTIONS {
            assert!(corner.contains(&native.at(cx, selector).center()));
        }

        set(&browser, cx, "windowButtons", "trafficLights");
        let lights = row("traffic lights");
        lights.absent(cx, &CAPTIONS);
        lights.left_to_right(cx, &LIGHTS);
        assert!(lights.at(cx, "traffic-light-zoom").right() < middle);
        let menu = lights.at(cx, "app-menu");
        if layout == "sidebar" {
            assert!(
                sidebar_right(&browser, cx) - menu.right() < gpui::px(16.0),
                "{layout}: the menu ends the sidebar header {menu:?}"
            );
        } else {
            assert!(menu.left() > middle, "{layout}: {menu:?}");
        }

        set(&browser, cx, "windowButtons", "hidden");
        let hidden = row("hidden");
        hidden.absent(cx, &CAPTIONS);
        hidden.absent(cx, &LIGHTS);
        let menu = hidden.at(cx, "app-menu");
        if layout == "sidebar" {
            assert!(
                sidebar_right(&browser, cx) - menu.right() < gpui::px(16.0),
                "{layout}: no menu in the traffic-light slot {menu:?}"
            );
        } else {
            assert!(menu.left() > middle, "{layout}: {menu:?}");
        }
    }
}

fn press(browser: &Browser, cx: &mut TestAppContext, selector: &'static str) {
    browser.click(cx, selector);
}

fn window_state(browser: &Browser, cx: &mut TestAppContext) -> (bool, usize) {
    let maximized = browser
        .handle
        .update(cx, |_, window, _| window.is_maximized())
        .expect("the window is open");
    let visual = VisualTestContext::from_window(browser.handle.into(), cx);
    (maximized, visual.window_minimizes())
}

#[gpui::test]
fn linux_window_buttons_minimize_maximize_and_close_the_window(cx: &mut TestAppContext) {
    let _linux = DrawnAsLinux::on();
    for (style, minimize, maximize, close) in [
        (
            "native",
            "caption-minimize",
            "caption-maximize",
            "caption-close",
        ),
        (
            "trafficLights",
            "traffic-light-minimize",
            "traffic-light-zoom",
            "traffic-light-close",
        ),
    ] {
        let browser = Browser::open(cx);
        set(&browser, cx, "windowButtons", style);
        let (maximized, minimizes) = window_state(&browser, cx);
        assert!(!maximized, "{style}");
        press(&browser, cx, maximize);
        assert_eq!(
            window_state(&browser, cx),
            (true, minimizes),
            "{style}: maximize"
        );
        if style == "native" {
            assert!(
                browser.bounds(cx, "caption-restore").is_some(),
                "a maximized window offers Restore Down"
            );
            press(&browser, cx, "caption-restore");
        } else {
            press(&browser, cx, maximize);
        }
        assert_eq!(
            window_state(&browser, cx),
            (false, minimizes),
            "{style}: restore"
        );
        press(&browser, cx, minimize);
        assert_eq!(
            window_state(&browser, cx),
            (false, minimizes + 1),
            "{style}: minimize"
        );
        browser.host.take_calls();
        press(&browser, cx, close);
        let calls = browser.host.take_calls();
        assert!(
            calls.iter().any(|call| matches!(
                call,
                crate::mock::HostCall::CloseWindow(window) if window == &browser.window
            )),
            "{style}: close closes the window: {calls:?}"
        );
    }
}

fn add_download(browser: &Browser, cx: &mut TestAppContext) {
    let download = Box::new(Download {
        id: DownloadId::new("d-1"),
        url: "https://example.com/file.zip".into(),
        filename: "file.zip".into(),
        path: "/tmp/file.zip".into(),
        state: DownloadState::Downloading,
        paused: false,
        dangerous: None,
        received: 5e6,
        total: 1e7,
        speed: 1e6,
        mime_type: "application/zip".into(),
        profile: None,
        off_the_record: None,
        staging: None,
        start_time: None,
        file: None,
        extra: Default::default(),
    });
    browser.act(cx, Action::UpsertDownload { download });
}

fn two_profiles(cx: &mut TestAppContext, name: &str) -> Browser {
    let name = name.to_owned();
    Browser::open_with(cx, move |host| {
        host.dispatch(Action::CreateProfile {
            name: "Markets".into(),
            color: Some(ProfileColor::Blue),
            icon: None,
        });
        let first = host.store().snapshot().profile_order[0].clone();
        host.dispatch(Action::UpdateProfile {
            profile: first,
            patch: ProfilePatch {
                name: Some(name),
                ..Default::default()
            },
        });
    })
}

fn apart(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    a.right() <= b.left() || b.right() <= a.left()
}

#[gpui::test]
fn linux_header_menu_keeps_inside_the_sidebar_beside_profile_and_downloads(
    cx: &mut TestAppContext,
) {
    let _linux = DrawnAsLinux::on();
    for (width, name, downloads) in [
        (160.0, "Work", true),
        (190.0, "A rather long profile name for the header", false),
    ] {
        let browser = two_profiles(cx, name);
        set(&browser, cx, "addressBar", "toolbar");
        set(&browser, cx, "sidebarWidth", &width.to_string());
        if downloads {
            add_download(&browser, cx);
        }
        for side in ["left", "right"] {
            set(&browser, cx, "sidebarSide", side);
            for style in ["hidden", "trafficLights"] {
                set(&browser, cx, "windowButtons", style);
                let case = format!("{width} pt, {side}, {style}, downloads {downloads}");
                let sidebar = browser.bounds(cx, "sidebar").expect("the sidebar");
                let menu = browser
                    .bounds(cx, "app-menu")
                    .unwrap_or_else(|| panic!("{case}: the menu is drawn"));
                assert!(
                    menu.left() >= sidebar.left() && menu.right() <= sidebar.right(),
                    "{case}: {menu:?} inside {sidebar:?}"
                );
                for neighbour in ["profile-indicator", "downloads-button"] {
                    if let Some(other) = browser.bounds(cx, neighbour) {
                        assert!(
                            apart(menu, other),
                            "{case}: {neighbour} {other:?} clear of {menu:?}"
                        );
                    }
                }
                if downloads {
                    assert!(
                        browser.bounds(cx, "downloads-button").is_some(),
                        "{case}: downloads still show"
                    );
                }
            }
        }
    }
}

#[gpui::test]
#[cfg(not(target_os = "macos"))]
fn linux_keyboard_opens_the_header_menu_under_its_button(cx: &mut TestAppContext) {
    use crate::msg::{MenuTarget, Msg};
    let _linux = DrawnAsLinux::on();
    let browser = Browser::open(cx);
    set(&browser, cx, "addressBar", "toolbar");
    for side in ["right", "left"] {
        set(&browser, cx, "sidebarSide", side);
        for style in ["hidden", "native"] {
            set(&browser, cx, "windowButtons", style);
            let button = browser.bounds(cx, "app-menu").expect("the menu button");
            browser
                .handle
                .update(cx, |view, window, cx| window.focus(&view.focus, cx))
                .expect("the window is open");
            cx.run_until_parked();
            let mut anchor = None;
            for _ in 0..40 {
                browser.keys(cx, "tab");
                browser.keys(cx, "enter");
                let menu = browser.view(cx, |view| view.ui.menu.clone());
                if let Some((MenuTarget::App, at)) = menu {
                    anchor = Some(at);
                    break;
                }
                if menu.is_some() {
                    browser
                        .handle
                        .update(cx, |view, window, cx| {
                            view.handle(Msg::Menu(None), window, cx)
                        })
                        .expect("the window is open");
                    browser.redraw(cx);
                }
            }
            let anchor = anchor.unwrap_or_else(|| panic!("{side} {style}: Tab reaches the menu"));
            assert!(
                (anchor.x - button.left()).abs() < gpui::px(1.0)
                    && (anchor.y - button.bottom()).abs() < gpui::px(1.0),
                "{side} {style}: the menu hangs from {button:?}, not {anchor:?}"
            );
            browser
                .handle
                .update(cx, |view, window, cx| {
                    view.handle(Msg::Menu(None), window, cx)
                })
                .expect("the window is open");
            browser.redraw(cx);
        }
    }
}
