use std::collections::HashSet;
use std::path::Path;

use parking_lot::Mutex;
use serde_json::{Map, Value};

use crate::omnibox::suggest::Suggestion;

pub const CLIENT_SITES_FILE: &str = "client-sites.json";
pub const CLIENT_SITES_VERSION: u64 = 1;
pub const CLIENT_SITES_PROVIDER: &str = "client-sites";
pub const DEV_STORE_LABEL: &str = "Dev store";
pub const IDLE_ROWS: usize = 8;
pub const TYPED_ROWS: usize = 9;
pub const TOTAL_ROWS: usize = 10;
const NAME_MAX: usize = 80;
const GROUP_ID_MAX: usize = 32;
const DEV_WORD: &str = "dev";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientSite {
    pub name: String,
    pub domain: Option<String>,
    pub shop: String,
    pub dev: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientSiteGroup {
    pub id: String,
    pub name: String,
    pub sites: Vec<ClientSite>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientSitesRead {
    Missing,
    Unreadable,
    Groups(Vec<ClientSiteGroup>),
}

impl ClientSitesRead {
    pub fn into_groups(self) -> Vec<ClientSiteGroup> {
        match self {
            ClientSitesRead::Groups(groups) => groups,
            ClientSitesRead::Missing | ClientSitesRead::Unreadable => Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientSitesNote {
    Missing,
    Unreadable,
}

#[derive(Default)]
pub struct ClientSitesNotes(Mutex<Option<ClientSitesNote>>);

impl ClientSitesNotes {
    pub const fn new() -> Self {
        ClientSitesNotes(Mutex::new(None))
    }

    pub fn note(&self, read: &ClientSitesRead) -> Option<ClientSitesNote> {
        let now = match read {
            ClientSitesRead::Missing => Some(ClientSitesNote::Missing),
            ClientSitesRead::Unreadable => Some(ClientSitesNote::Unreadable),
            ClientSitesRead::Groups(_) => None,
        };
        let mut last = self.0.lock();
        let changed = *last != now;
        *last = now;
        now.filter(|_| changed)
    }
}

pub fn read_client_sites(dir: &Path) -> ClientSitesRead {
    match std::fs::read_to_string(dir.join(CLIENT_SITES_FILE)) {
        Ok(text) => {
            parse_client_sites(&text).map_or(ClientSitesRead::Unreadable, ClientSitesRead::Groups)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ClientSitesRead::Missing,
        Err(_) => ClientSitesRead::Unreadable,
    }
}

pub fn parse_client_sites(text: &str) -> Option<Vec<ClientSiteGroup>> {
    let doc: Value = serde_json::from_str(text).ok()?;
    let doc = doc.as_object()?;
    if doc.get("version").and_then(Value::as_u64) != Some(CLIENT_SITES_VERSION) {
        return None;
    }
    groups_in(doc)
}

pub fn client_site_groups(doc: &Value) -> Option<Vec<ClientSiteGroup>> {
    groups_in(doc.as_object()?)
}

fn groups_in(doc: &Map<String, Value>) -> Option<Vec<ClientSiteGroup>> {
    let groups = doc.get("groups")?.as_array()?;
    let mut ids = HashSet::new();
    let mut out = Vec::new();
    for group in groups.iter().filter_map(Value::as_object) {
        let id = group
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| group_id(id));
        let name = group.get("name").and_then(clean_text);
        let sites = group.get("sites").and_then(Value::as_array);
        let (Some(id), Some(name), Some(sites)) = (id, name, sites) else {
            continue;
        };
        if !ids.insert(id.to_owned()) {
            continue;
        }
        let sites: Vec<ClientSite> = sites.iter().filter_map(read_site).collect();
        if !sites.is_empty() {
            out.push(ClientSiteGroup {
                id: id.to_owned(),
                name,
                sites: sorted_sites(sites),
            });
        }
    }
    Some(out)
}

fn group_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= GROUP_ID_MAX
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn clean_text(value: &Value) -> Option<String> {
    let text: String = value
        .as_str()?
        .chars()
        .filter(|c| !matches!(*c as u32, 0x00..=0x1f | 0x7f..=0x9f))
        .collect();
    let trimmed = text.trim();
    (!trimmed.is_empty() && trimmed.encode_utf16().count() <= NAME_MAX).then(|| trimmed.to_owned())
}

pub fn host_name(value: &str) -> Option<String> {
    let lower = value.trim().to_ascii_lowercase();
    if lower.is_empty() || lower.len() > 253 {
        return None;
    }
    let labels: Vec<&str> = lower.split('.').collect();
    let (tld, rest) = labels.split_last()?;
    let label_ok = |l: &&str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let tld_ok = (2..=63).contains(&tld.len()) && tld.bytes().all(|b| b.is_ascii_lowercase());
    (!rest.is_empty() && rest.iter().all(label_ok) && tld_ok).then_some(lower)
}

fn read_site(value: &Value) -> Option<ClientSite> {
    let site = value.as_object()?;
    let name = site.get("name").and_then(clean_text)?;
    let shop = site
        .get("shop")
        .and_then(Value::as_str)
        .and_then(host_name)?;
    let domain = match site.get("domain") {
        None | Some(Value::Null) => None,
        Some(domain) => Some(domain.as_str().and_then(host_name)?),
    };
    Some(ClientSite {
        name,
        domain,
        shop,
        dev: site.get("dev") == Some(&Value::Bool(true)),
    })
}

fn sorted_sites(sites: Vec<ClientSite>) -> Vec<ClientSite> {
    let (mut dev, mut live): (Vec<_>, Vec<_>) = sites.into_iter().partition(|s| s.dev);
    let by_name =
        |a: &ClientSite, b: &ClientSite| a.name.to_lowercase().cmp(&b.name.to_lowercase());
    live.sort_by(by_name);
    dev.sort_by(by_name);
    live.extend(dev);
    live
}

pub fn client_site_url(site: &ClientSite) -> String {
    format!("https://{}/", site.domain.as_deref().unwrap_or(&site.shop))
}

pub fn client_site_row(group: &ClientSiteGroup, site: &ClientSite) -> Suggestion {
    Suggestion::Provider {
        provider_id: CLIENT_SITES_PROVIDER.to_owned(),
        provider: group.name.clone(),
        title: site.name.clone(),
        url: client_site_url(site),
        subtitle: site.dev.then(|| DEV_STORE_LABEL.to_owned()),
        icon: None,
    }
}

pub fn is_client_site_row(row: &Suggestion) -> bool {
    matches!(row, Suggestion::Provider { provider_id, .. } if provider_id == CLIENT_SITES_PROVIDER)
}

fn shares(sizes: &[usize], limit: usize) -> Vec<usize> {
    let mut out = vec![0; sizes.len()];
    let mut left = limit;
    while left > 0 {
        let mut gave = false;
        for (taken, size) in out.iter_mut().zip(sizes) {
            if left > 0 && *taken < *size {
                *taken += 1;
                left -= 1;
                gave = true;
            }
        }
        if !gave {
            break;
        }
    }
    out
}

pub fn idle_client_site_rows(groups: &[ClientSiteGroup], limit: usize) -> Vec<Suggestion> {
    let sizes: Vec<usize> = groups.iter().map(|g| g.sites.len()).collect();
    groups
        .iter()
        .zip(shares(&sizes, limit))
        .flat_map(|(group, take)| {
            group
                .sites
                .iter()
                .take(take)
                .map(move |site| client_site_row(group, site))
        })
        .collect()
}

fn bare_token(token: &str) -> &str {
    let token = token
        .strip_prefix("https://")
        .or_else(|| token.strip_prefix("http://"))
        .unwrap_or(token);
    token
        .strip_prefix("www.")
        .unwrap_or(token)
        .trim_end_matches('/')
}

fn words(value: &str) -> Vec<&str> {
    value
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|w| !w.is_empty())
        .collect()
}

fn domain_words(domain: &str) -> Vec<&str> {
    let labels: Vec<&str> = domain.split('.').collect();
    labels[..labels.len().saturating_sub(1)]
        .iter()
        .filter(|label| **label != "myshopify")
        .flat_map(|label| label.split('-'))
        .collect()
}

fn site_score(site: &ClientSite, group: &ClientSiteGroup, tokens: &[&str], with_group: bool) -> u8 {
    let name = site.name.to_lowercase();
    let name_words = words(&name);
    let domains: Vec<&str> = match &site.domain {
        Some(domain) => vec![domain.as_str(), site.shop.as_str()],
        None => vec![site.shop.as_str()],
    };
    let group_name = group.name.to_lowercase();
    let group_words: Vec<&str> = if with_group {
        std::iter::once(group.id.as_str())
            .chain(words(&group_name))
            .collect()
    } else {
        Vec::new()
    };
    let in_name = |t: &str| name_words.iter().any(|w| w.starts_with(t)) || name.starts_with(t);
    let in_domain = |t: &str| {
        domains
            .iter()
            .any(|d| d.starts_with(t) || domain_words(d).iter().any(|w| w.starts_with(t)))
    };
    let in_group = |t: &str| group_words.iter().any(|w| w.starts_with(t));
    let is_dev = |t: &str| site.dev && DEV_WORD.starts_with(t);
    if !tokens
        .iter()
        .all(|t| in_name(t) || in_domain(t) || in_group(t) || is_dev(t))
    {
        return 0;
    }
    let Some(first) = tokens.first() else {
        return 0;
    };
    if name.starts_with(first) {
        4
    } else if in_name(first) {
        3
    } else if in_domain(first) {
        2
    } else {
        1
    }
}

fn names_group(group: &ClientSiteGroup, token: &str) -> bool {
    token == group.id || token == group.name.to_lowercase()
}

pub fn typed_client_site_rows(
    groups: &[ClientSiteGroup],
    typed: &str,
    limit: usize,
) -> Vec<Suggestion> {
    let lower = typed.trim().to_lowercase();
    let tokens: Vec<&str> = lower
        .split_whitespace()
        .map(bare_token)
        .filter(|t| !t.is_empty())
        .collect();
    let Some(first) = tokens.first() else {
        return Vec::new();
    };
    let named = groups.iter().find(|g| names_group(g, first));
    let within: Vec<&ClientSiteGroup> = match named {
        Some(group) => vec![group],
        None => groups.iter().collect(),
    };
    let rest = if named.is_some() {
        &tokens[1..]
    } else {
        &tokens[..]
    };
    if rest.is_empty() {
        return within
            .iter()
            .flat_map(|g| g.sites.iter().map(move |site| client_site_row(g, site)))
            .take(limit)
            .collect();
    }
    let mut scored: Vec<(u8, usize, Suggestion)> = Vec::new();
    let mut at = 0;
    for group in &within {
        for site in &group.sites {
            let score = site_score(site, group, rest, named.is_none());
            if score > 0 {
                scored.push((score, at, client_site_row(group, site)));
            }
            at += 1;
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, row)| row)
        .collect()
}

fn page_of(url: &str) -> &str {
    url.split('#').next().unwrap_or(url).trim_end_matches('/')
}

fn kept_beside(item: &Suggestion, taken: &HashSet<&str>) -> bool {
    match item {
        Suggestion::Search { .. } => true,
        other => other.url().is_none_or(|url| !taken.contains(page_of(url))),
    }
}

pub fn with_client_site_rows(
    items: Vec<Suggestion>,
    rows: Vec<Suggestion>,
    total: usize,
) -> Vec<Suggestion> {
    if rows.is_empty() {
        return items;
    }
    let taken_urls: Vec<String> = rows
        .iter()
        .filter_map(Suggestion::url)
        .map(|url| page_of(url).to_owned())
        .collect();
    let taken: HashSet<&str> = taken_urls.iter().map(String::as_str).collect();
    let mut items = items.into_iter();
    let lead: Vec<Suggestion> = items
        .next()
        .filter(|first| kept_beside(first, &taken))
        .into_iter()
        .collect();
    let others: Vec<Suggestion> = items.filter(|item| kept_beside(item, &taken)).collect();
    let keep = total.max(lead.len() + rows.len());
    lead.into_iter()
        .chain(rows)
        .chain(others)
        .take(keep)
        .collect()
}
