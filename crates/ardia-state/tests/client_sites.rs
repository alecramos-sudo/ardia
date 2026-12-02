use ardia_state::client_sites::{
    CLIENT_SITES_FILE, CLIENT_SITES_PROVIDER, ClientSite, ClientSiteGroup, ClientSitesNote,
    ClientSitesNotes, ClientSitesRead, DEV_STORE_LABEL, IDLE_ROWS, TOTAL_ROWS, TYPED_ROWS,
    client_site_groups, host_name, idle_client_site_rows, is_client_site_row, parse_client_sites,
    read_client_sites, typed_client_site_rows, with_client_site_rows,
};
use ardia_state::omnibox::suggest::Suggestion;
use serde_json::{Value, json};

fn site(name: &str, domain: Option<&str>, shop: &str, dev: bool) -> Value {
    json!({"name": name, "domain": domain, "shop": shop, "dev": dev})
}

fn doc() -> Value {
    json!({
        "version": 1,
        "groups": [
            {"id": "north", "name": "North", "sites": [
                site("Zephyr Goods", Some("zephyr.example.com"), "example-zephyr-goods.myshopify.com", false),
                site("Acorn Dev", None, "example-acorn-dev.myshopify.com", true),
                site("Acorn Supply", Some("acorn.example"), "example-acorn-supply.myshopify.com", false),
            ]},
            {"id": "south", "name": "South", "sites": [
                site("Birch Home", Some("birch.example.org"), "example-birch-home.myshopify.com", false),
                site("Cedar Lab", None, "example-cedar-lab.myshopify.com", false),
                site("North Star Coffee", Some("northstar.example"), "example-north-star.myshopify.com", false),
            ]},
        ],
    })
}

fn groups() -> Vec<ClientSiteGroup> {
    client_site_groups(&doc()).expect("the document reads")
}

fn titles(rows: &[Suggestion]) -> Vec<String> {
    rows.iter()
        .map(|row| match row {
            Suggestion::Provider { title, .. } => title.clone(),
            other => format!("{other:?}"),
        })
        .collect()
}

fn typed(text: &str) -> Vec<String> {
    titles(&typed_client_site_rows(&groups(), text, TYPED_ROWS))
}

fn search(query: &str) -> Suggestion {
    Suggestion::Search {
        query: query.into(),
        url: format!("https://search.example/?q={}", query.replace(' ', "+")),
        engine: "Search".into(),
        suggested: false,
        bang: false,
    }
}

#[test]
fn a_document_reads_into_groups_in_order_live_stores_by_name_and_dev_stores_last() {
    let read: Vec<(String, String, Vec<String>)> = groups()
        .into_iter()
        .map(|g| (g.id, g.name, g.sites.into_iter().map(|s| s.name).collect()))
        .collect();
    assert_eq!(
        read,
        vec![
            (
                "north".into(),
                "North".into(),
                vec![
                    "Acorn Supply".into(),
                    "Zephyr Goods".into(),
                    "Acorn Dev".into()
                ]
            ),
            (
                "south".into(),
                "South".into(),
                vec![
                    "Birch Home".into(),
                    "Cedar Lab".into(),
                    "North Star Coffee".into()
                ]
            ),
        ]
    );
}

#[test]
fn anything_that_isnt_a_document_of_groups_reads_as_nothing() {
    for bad in [
        json!(null),
        json!("x"),
        json!([]),
        json!({"groups": "no"}),
        json!(3),
    ] {
        assert_eq!(client_site_groups(&bad), None, "{bad}");
    }
    assert_eq!(client_site_groups(&json!({"groups": []})), Some(Vec::new()));
}

#[test]
fn the_saved_document_needs_its_version() {
    let mut saved = doc();
    assert_eq!(
        parse_client_sites(&saved.to_string()).map(|g| g.len()),
        Some(2)
    );
    saved["version"] = json!(99);
    assert_eq!(parse_client_sites(&saved.to_string()), None);
    saved.as_object_mut().expect("object").remove("version");
    assert_eq!(parse_client_sites(&saved.to_string()), None);
    assert_eq!(parse_client_sites("{not json"), None);
    assert_eq!(parse_client_sites("[]"), None);
    assert_eq!(
        parse_client_sites(&json!({"groups": "x", "version": 1}).to_string()),
        None
    );
}

#[test]
fn bad_rows_and_duplicate_or_empty_groups_are_dropped() {
    let read = client_site_groups(&json!({
        "groups": [
            {"id": "north", "name": "North", "sites": [
                site("Good", Some("good.example"), "example-good.myshopify.com", false),
                site("Bad Shop", Some("bad.example"), "not a host", false),
                site("Bad Domain", Some("javascript:alert(1)"), "example-bad-domain.myshopify.com", false),
                {"name": "", "shop": "example-blank.myshopify.com"},
                "row",
                {"name": "Tab\u{0007}Name", "shop": "example-tab.myshopify.com"},
                {"name": "x".repeat(81), "shop": "example-long.myshopify.com"},
            ]},
            {"id": "north", "name": "Again", "sites": [site("Dup", None, "example-dup.myshopify.com", false)]},
            {"id": "Upper Case", "name": "Bad Id", "sites": [site("X", None, "example-x.myshopify.com", false)]},
            {"id": "empty", "name": "Empty", "sites": []},
        ]
    }))
    .expect("readable");
    let names: Vec<(String, Vec<String>)> = read
        .into_iter()
        .map(|g| (g.id, g.sites.into_iter().map(|s| s.name).collect()))
        .collect();
    assert_eq!(
        names,
        vec![("north".into(), vec!["Good".into(), "TabName".into()])]
    );
}

#[test]
fn host_names_follow_dns_rules() {
    assert_eq!(
        host_name(" Shop.Example.COM "),
        Some("shop.example.com".into())
    );
    for bad in [
        "localhost",
        "-a.com",
        "a.c",
        "a.c0m",
        "a b.com",
        "javascript:alert(1)",
        "",
    ] {
        assert_eq!(host_name(bad), None, "{bad}");
    }
    assert_eq!(host_name(&format!("{}.com", "a".repeat(64))), None);
}

#[test]
fn a_row_opens_the_primary_domain_or_the_myshopify_domain_and_marks_dev_stores() {
    let rows = idle_client_site_rows(&groups(), IDLE_ROWS);
    let find = |title: &str| {
        rows.iter()
            .find(|r| matches!(r, Suggestion::Provider { title: t, .. } if t == title))
            .cloned()
            .expect("the row")
    };
    assert_eq!(
        find("Acorn Supply"),
        Suggestion::Provider {
            provider_id: CLIENT_SITES_PROVIDER.into(),
            provider: "North".into(),
            title: "Acorn Supply".into(),
            url: "https://acorn.example/".into(),
            subtitle: None,
            icon: None,
        }
    );
    let dev = find("Acorn Dev");
    assert_eq!(dev.url(), Some("https://example-acorn-dev.myshopify.com/"));
    assert!(matches!(&dev, Suggestion::Provider { subtitle: Some(s), .. } if s == DEV_STORE_LABEL));
    assert_eq!(
        find("Cedar Lab").url(),
        Some("https://example-cedar-lab.myshopify.com/")
    );
    assert!(rows.iter().all(is_client_site_row));
}

#[test]
fn the_empty_field_lists_every_group_in_order_eight_rows_at_most() {
    let stores: Vec<Value> = (0..20)
        .map(|i| {
            site(
                &format!("Store {i:02}"),
                None,
                &format!("store-{i}.myshopify.com"),
                false,
            )
        })
        .collect();
    let big =
        client_site_groups(&json!({"groups": [{"id": "big", "name": "Big", "sites": stores}]}))
            .expect("readable");
    assert_eq!(idle_client_site_rows(&big, IDLE_ROWS).len(), 8);
    assert_eq!(
        titles(&idle_client_site_rows(&groups(), IDLE_ROWS)),
        vec![
            "Acorn Supply",
            "Zephyr Goods",
            "Acorn Dev",
            "Birch Home",
            "Cedar Lab",
            "North Star Coffee"
        ]
    );
    assert!(idle_client_site_rows(&[], IDLE_ROWS).is_empty());
}

#[test]
fn a_short_empty_list_shares_its_rows_fairly_between_groups() {
    assert_eq!(
        titles(&idle_client_site_rows(&groups(), 4)),
        vec!["Acorn Supply", "Zephyr Goods", "Birch Home", "Cedar Lab"]
    );
    assert_eq!(
        titles(&idle_client_site_rows(&groups(), 5)),
        vec![
            "Acorn Supply",
            "Zephyr Goods",
            "Acorn Dev",
            "Birch Home",
            "Cedar Lab"
        ]
    );
    let mut lopsided = groups();
    lopsided[1] = ClientSiteGroup {
        id: "tiny".into(),
        name: "Tiny".into(),
        sites: vec![ClientSite {
            name: "Solo".into(),
            domain: None,
            shop: "example-solo.myshopify.com".into(),
            dev: false,
        }],
    };
    assert_eq!(
        titles(&idle_client_site_rows(&lopsided, 3)),
        vec!["Acorn Supply", "Zephyr Goods", "Solo"]
    );
}

#[test]
fn a_groups_name_narrows_to_that_group_dev_stores_last() {
    assert_eq!(
        typed("north"),
        vec!["Acorn Supply", "Zephyr Goods", "Acorn Dev"]
    );
    assert_eq!(
        typed("SOUTH "),
        vec!["Birch Home", "Cedar Lab", "North Star Coffee"]
    );
    assert_eq!(typed("north acorn"), vec!["Acorn Supply", "Acorn Dev"]);
}

#[test]
fn typing_matches_a_name_the_primary_domain_or_the_myshopify_domain() {
    assert_eq!(typed("birch"), vec!["Birch Home"]);
    assert_eq!(typed("zephyr.exam"), vec!["Zephyr Goods"]);
    assert_eq!(typed("example-cedar-lab.mysh"), vec!["Cedar Lab"]);
    assert_eq!(typed("https://www.birch.example.org/"), vec!["Birch Home"]);
    assert_eq!(typed("star"), vec!["North Star Coffee"]);
    assert!(typed("nothing-like-it").is_empty());
    assert!(typed("   ").is_empty());
}

#[test]
fn a_name_that_starts_with_the_text_ranks_above_one_that_only_contains_it() {
    assert_eq!(typed("co"), vec!["North Star Coffee"]);
    assert_eq!(typed("a")[..2], ["Acorn Supply", "Acorn Dev"]);
}

#[test]
fn the_word_dev_finds_dev_stores_alone_or_after_a_groups_name() {
    assert_eq!(typed("dev"), vec!["Acorn Dev"]);
    assert_eq!(typed("north dev"), vec!["Acorn Dev"]);
    assert!(typed("south dev").is_empty());
}

#[test]
fn a_partial_group_name_matches_that_groups_stores() {
    assert_eq!(
        typed("sou"),
        vec!["Birch Home", "Cedar Lab", "North Star Coffee"]
    );
}

#[test]
fn rows_go_after_the_first_suggestion_and_the_rest_fill_the_list_up_to_its_size() {
    let lead = search("acorn");
    let rest: Vec<Suggestion> = (0..12).map(|i| search(&format!("acorn {i}"))).collect();
    let rows = typed_client_site_rows(&groups(), "acorn", TYPED_ROWS);
    let all: Vec<Suggestion> = std::iter::once(lead.clone()).chain(rest.clone()).collect();
    let merged = with_client_site_rows(all.clone(), rows.clone(), TOTAL_ROWS);
    assert_eq!(merged[0], lead);
    assert_eq!(merged[1..3], rows[..]);
    assert_eq!(merged.len(), 10);
    assert_eq!(merged[3..], rest[..7]);
    assert_eq!(with_client_site_rows(vec![lead], rows, 2).len(), 3);
    assert_eq!(
        with_client_site_rows(all.clone(), Vec::new(), TOTAL_ROWS),
        all
    );
}

#[test]
fn a_suggestion_for_the_same_page_as_a_row_gives_way_to_the_row() {
    let rows = typed_client_site_rows(&groups(), "acorn.example", TYPED_ROWS);
    let page = Suggestion::Page {
        url: "https://acorn.example/".into(),
        title: String::new(),
        favicon: None,
        tab_id: None,
        bookmarked: false,
        visited: false,
    };
    let lookup = search("acorn.example");
    let merged = with_client_site_rows(vec![page, lookup.clone()], rows.clone(), TOTAL_ROWS);
    let mut wanted = rows;
    wanted.push(lookup);
    assert_eq!(merged, wanted);
}

#[test]
fn the_document_in_the_data_folder_reads_into_groups() {
    let dir = tempfile::tempdir().expect("dir");
    std::fs::write(dir.path().join(CLIENT_SITES_FILE), doc().to_string()).expect("write");
    assert_eq!(read_client_sites(dir.path()).into_groups(), groups());
}

#[test]
fn a_missing_document_lists_nothing_and_is_noted_once() {
    let dir = tempfile::tempdir().expect("dir");
    let notes = ClientSitesNotes::new();
    let read = read_client_sites(dir.path());
    assert_eq!(read, ClientSitesRead::Missing);
    assert_eq!(notes.note(&read), Some(ClientSitesNote::Missing));
    assert_eq!(notes.note(&read_client_sites(dir.path())), None);
    assert!(read.into_groups().is_empty());
}

#[test]
fn an_unreadable_or_newer_document_lists_nothing_and_is_noted_once() {
    for bad in [
        "{not json".to_owned(),
        json!({"groups": "x", "version": 1}).to_string(),
        json!({"groups": [], "version": 99}).to_string(),
        "[]".to_owned(),
    ] {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join(CLIENT_SITES_FILE), &bad).expect("write");
        let notes = ClientSitesNotes::new();
        let read = read_client_sites(dir.path());
        assert_eq!(read, ClientSitesRead::Unreadable, "{bad}");
        assert_eq!(notes.note(&read), Some(ClientSitesNote::Unreadable));
        assert_eq!(notes.note(&read), None);
    }
}

#[test]
fn a_good_read_after_a_bad_one_notes_the_next_break_again() {
    let notes = ClientSitesNotes::new();
    assert_eq!(
        notes.note(&ClientSitesRead::Unreadable),
        Some(ClientSitesNote::Unreadable)
    );
    assert_eq!(notes.note(&ClientSitesRead::Groups(groups())), None);
    assert_eq!(
        notes.note(&ClientSitesRead::Unreadable),
        Some(ClientSitesNote::Unreadable)
    );
}
