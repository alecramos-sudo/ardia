use serde_json::Value;

pub const PREVIEW_THEME_PARAM: &str = "preview_theme_id";
const THEME_ID_MAX: usize = 20;
const LIVE_ROLE: &str = "main";

pub const THEME_PROBE: &str = r#"const shop = window.Shopify;
const theme = shop && typeof shop === "object" ? shop.theme : null;
post("result", JSON.stringify(theme && typeof theme === "object" ? { id: String(theme.id), role: String(theme.role) } : null));"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedTheme {
    pub id: String,
    pub role: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewKept {
    Url,
    Theme,
    None,
}

impl PreviewKept {
    pub const fn count_field(self) -> &'static str {
        match self {
            PreviewKept::Url => "open_in_incognito_preview_url",
            PreviewKept::Theme => "open_in_incognito_preview_theme",
            PreviewKept::None => "open_in_incognito_preview_none",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncognitoUrl {
    pub url: String,
    pub preview: PreviewKept,
}

pub fn is_web_page(url: &str) -> bool {
    let rest = ["https://", "http://"].iter().find_map(|scheme| {
        url.get(..scheme.len())
            .filter(|head| head.eq_ignore_ascii_case(scheme))
            .map(|_| &url[scheme.len()..])
    });
    rest.and_then(|rest| rest.chars().next())
        .is_some_and(|c| !matches!(c, '/' | '?' | '#') && !c.is_whitespace())
}

struct Parts<'a> {
    base: &'a str,
    params: Vec<&'a str>,
    hash: &'a str,
}

fn parts_of(url: &str) -> Parts<'_> {
    let (before_hash, hash) = match url.find('#') {
        Some(at) => url.split_at(at),
        None => (url, ""),
    };
    match before_hash.split_once('?') {
        Some((base, query)) => Parts {
            base,
            params: query.split('&').filter(|p| !p.is_empty()).collect(),
            hash,
        },
        None => Parts {
            base: before_hash,
            params: Vec::new(),
            hash,
        },
    }
}

fn key_of(param: &str) -> &str {
    param.split('=').next().unwrap_or(param)
}

fn value_of(param: &str) -> &str {
    param.split_once('=').map_or("", |(_, value)| value)
}

pub fn preview_theme_in_url(url: &str) -> Option<&str> {
    parts_of(url)
        .params
        .into_iter()
        .find(|p| key_of(p) == PREVIEW_THEME_PARAM && !value_of(p).is_empty())
        .map(value_of)
}

fn theme_id(id: &str) -> bool {
    (1..=THEME_ID_MAX).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

pub fn read_rendered_theme(value: &Value) -> Option<RenderedTheme> {
    let theme = value.as_object()?;
    let id = match theme.get("id")? {
        Value::Number(n) => n.as_u64()?.to_string(),
        Value::String(s) => s.clone(),
        _ => return None,
    };
    let role = theme.get("role")?.as_str().filter(|r| !r.is_empty())?;
    theme_id(&id).then(|| RenderedTheme {
        id,
        role: role.to_owned(),
    })
}

pub fn with_preview_theme(url: &str, id: &str) -> String {
    let Parts { base, params, hash } = parts_of(url);
    let theme = format!("{PREVIEW_THEME_PARAM}={id}");
    let query: Vec<&str> = params
        .into_iter()
        .filter(|p| key_of(p) != PREVIEW_THEME_PARAM)
        .chain(std::iter::once(theme.as_str()))
        .collect();
    format!("{base}?{}{hash}", query.join("&"))
}

pub fn incognito_url(url: &str, theme: Option<&RenderedTheme>) -> IncognitoUrl {
    if preview_theme_in_url(url).is_some() {
        return IncognitoUrl {
            url: url.to_owned(),
            preview: PreviewKept::Url,
        };
    }
    match theme {
        Some(theme) if theme.role != LIVE_ROLE && is_web_page(url) => IncognitoUrl {
            url: with_preview_theme(url, &theme.id),
            preview: PreviewKept::Theme,
        },
        _ => IncognitoUrl {
            url: url.to_owned(),
            preview: PreviewKept::None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SHOP: &str = "https://shop.example.com/collections/gifts";

    fn theme(id: &str, role: &str) -> RenderedTheme {
        RenderedTheme {
            id: id.into(),
            role: role.into(),
        }
    }

    #[test]
    fn a_url_that_names_its_preview_theme_opens_as_it_is_with_query_and_fragment_kept() {
        let url = format!("{SHOP}?sort_by=price&preview_theme_id=111222333#top");
        let kept = IncognitoUrl {
            url: url.clone(),
            preview: PreviewKept::Url,
        };
        assert_eq!(incognito_url(&url, None), kept);
        assert_eq!(
            incognito_url(&url, Some(&theme("999", "unpublished"))),
            kept
        );
        assert_eq!(preview_theme_in_url(&url), Some("111222333"));
    }

    #[test]
    fn a_page_showing_an_unpublished_theme_without_the_param_gets_it_added_with_other_params_kept()
    {
        assert_eq!(
            incognito_url(SHOP, Some(&theme("190000000001", "unpublished"))),
            IncognitoUrl {
                url: format!("{SHOP}?preview_theme_id=190000000001"),
                preview: PreviewKept::Theme,
            }
        );
        assert_eq!(
            incognito_url(
                &format!("{SHOP}?page=2&sort_by=price#grid"),
                Some(&theme("42", "development"))
            ),
            IncognitoUrl {
                url: format!("{SHOP}?page=2&sort_by=price&preview_theme_id=42#grid"),
                preview: PreviewKept::Theme,
            }
        );
    }

    #[test]
    fn the_live_theme_no_theme_or_a_page_off_the_web_opens_the_plain_url() {
        let plain = |url: &str| IncognitoUrl {
            url: url.into(),
            preview: PreviewKept::None,
        };
        let paged = format!("{SHOP}?page=2");
        assert_eq!(
            incognito_url(&paged, Some(&theme("42", "main"))),
            plain(&paged)
        );
        assert_eq!(incognito_url(SHOP, None), plain(SHOP));
        assert_eq!(
            incognito_url("ardia://newtab", Some(&theme("42", "unpublished"))),
            plain("ardia://newtab")
        );
    }

    #[test]
    fn an_empty_preview_param_counts_as_none_and_adding_the_theme_replaces_it() {
        let url = format!("{SHOP}?preview_theme_id=&page=2");
        assert_eq!(preview_theme_in_url(&url), None);
        assert_eq!(
            with_preview_theme(&url, "7"),
            format!("{SHOP}?page=2&preview_theme_id=7")
        );
        assert_eq!(
            preview_theme_in_url(&format!("{SHOP}?xpreview_theme_id=5")),
            None
        );
    }

    #[test]
    fn only_a_numeric_theme_id_with_a_role_is_read_from_the_page() {
        assert_eq!(
            read_rendered_theme(&json!({"id": 190737055972_u64, "role": "unpublished"})),
            Some(theme("190737055972", "unpublished"))
        );
        assert_eq!(
            read_rendered_theme(&json!({"id": "12", "role": "main"})),
            Some(theme("12", "main"))
        );
        for bad in [
            json!(null),
            json!("x"),
            json!([]),
            json!({"id": "12"}),
            json!({"id": "1&evil=1", "role": "unpublished"}),
            json!({"id": 1.5, "role": "unpublished"}),
            json!({"id": "12", "role": ""}),
            json!({"id": "undefined", "role": "undefined"}),
            json!({"id": "123456789012345678901", "role": "unpublished"}),
        ] {
            assert_eq!(read_rendered_theme(&bad), None, "{bad}");
        }
    }

    #[test]
    fn only_http_and_https_pages_count_as_web_pages() {
        assert!(is_web_page(SHOP));
        assert!(is_web_page("http://a.test"));
        assert!(is_web_page("HTTPS://A.TEST/x"));
        for url in [
            "ardia://settings",
            "file:///tmp/x.html",
            "about:blank",
            "https://",
            "https:///path",
            "javascript:alert(1)",
            "",
        ] {
            assert!(!is_web_page(url), "{url}");
        }
    }

    #[test]
    fn the_probe_posts_its_answer_as_text() {
        assert!(THEME_PROBE.contains(r#"post("result", JSON.stringify("#));
    }
}
