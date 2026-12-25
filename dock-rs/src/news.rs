//! Sezione «Novità» in stile Raycast: legge release e ultimi commit di
//! `MrFranz2010/nokk-dock` dalle API pubbliche di GitHub.
//!
//! La logica (confronto versioni, parsing delle risposte, cache e token) sta
//! qui senza interfaccia e si prova con `cargo test` anche senza rete. La rete
//! gira sempre su un thread: l'interfaccia riceve la lista pronta.
//!
//! La cache sta in `novita-cache.json` accanto a `dock.json` e vale 30 minuti:
//! aprendo il launcher o la scheda più volte di seguito GitHub non si richiama.
//! Senza rete si mostra l'ultima lista salvata.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

/// Repository letto da GitHub.
pub const REPO: &str = "MrFranz2010/nokk-dock";
/// Versione del dock in esecuzione (dal `Cargo.toml`).
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Pagina GitHub delle release, per aprire il link quando serve.
pub const RELEASES_PAGE: &str = "https://github.com/MrFranz2010/nokk-dock/releases";
const RELEASES_URL: &str =
    "https://api.github.com/repos/MrFranz2010/nokk-dock/releases?per_page=10";
const COMMITS_URL: &str =
    "https://api.github.com/repos/MrFranz2010/nokk-dock/commits?sha=main&per_page=10";
/// Quanto vale la lista scaricata prima di richiedere GitHub.
pub const CACHE_TTL: Duration = Duration::from_secs(30 * 60);
const USER_AGENT: &str = "nokk-dock-rs/0.1";

// ---------------------------------------------------------------- dati

#[derive(Clone, Debug, PartialEq, Default)]
pub struct News {
    pub releases: Vec<ReleaseInfo>,
    pub commits: Vec<CommitInfo>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ReleaseInfo {
    /// Tag della release, per esempio `v1.2.3`.
    pub version: String,
    pub title: String,
    /// Prima riga del testo della release, senza markdown.
    pub body: String,
    /// Data `AAAA-MM-GG`.
    pub date: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct CommitInfo {
    /// SHA completo.
    pub sha: String,
    /// Prima riga del messaggio di commit.
    pub title: String,
    pub date: String,
    pub url: String,
}

impl CommitInfo {
    pub fn short_sha(&self) -> &str {
        &self.sha[..self.sha.len().min(7)]
    }
}

impl News {
    /// Release più recente con una versione leggibile.
    pub fn latest_release(&self) -> Option<&ReleaseInfo> {
        self.releases
            .iter()
            .find(|release| parse_version(&release.version).is_some())
    }

    pub fn is_empty(&self) -> bool {
        self.releases.is_empty() && self.commits.is_empty()
    }
}

/// Esito del confronto fra l'ultima release e la versione in esecuzione.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStatus {
    /// C'è una release più recente del binario.
    Available { latest: String, current: String },
    /// La versione in esecuzione è la più recente (o più nuova).
    UpToDate { current: String },
    /// Nessuna release pubblicata o tag non leggibile.
    Unknown,
}

impl UpdateStatus {
    pub fn message(&self) -> String {
        match self {
            Self::Available { latest, current } => format!(
                "Nuova versione disponibile: v{} (hai v{})",
                clean_version(latest),
                clean_version(current)
            ),
            Self::UpToDate { .. } => "Sei aggiornato".to_owned(),
            Self::Unknown => "Nessuna release pubblicata".to_owned(),
        }
    }

    /// Vero solo quando c'è davvero una versione nuova da scaricare.
    pub fn has_update(&self) -> bool {
        matches!(self, Self::Available { .. })
    }
}

// ---------------------------------------------------------------- versioni

/// «v1.2.3» → `1.2.3`: senza prefisso, senza suffissi (`-beta`).
pub fn clean_version(text: &str) -> &str {
    let trimmed = text.trim();
    let trimmed = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    trimmed.split(['-', '+']).next().unwrap_or(trimmed)
}

/// `v1.2.3` → `(1, 2, 3)`; accetta anche `1.2` (patch 0). `None` se non è
/// una versione numerica.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let clean = clean_version(text);
    if clean.is_empty() {
        return None;
    }
    let mut parts = clean.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Confronto numerico fra due versioni; `None` se una delle due non si legge.
pub fn compare_versions(left: &str, right: &str) -> Option<Ordering> {
    Some(parse_version(left)?.cmp(&parse_version(right)?))
}

/// Vero se `latest` è più recente di `current`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    matches!(compare_versions(latest, current), Some(Ordering::Greater))
}

/// Stato rispetto all'ultima release pubblicata.
pub fn update_status(news: &News, current: &str) -> UpdateStatus {
    let Some(release) = news.latest_release() else {
        return UpdateStatus::Unknown;
    };
    match compare_versions(&release.version, current) {
        Some(Ordering::Greater) => UpdateStatus::Available {
            latest: release.version.clone(),
            current: current.to_owned(),
        },
        Some(_) => UpdateStatus::UpToDate {
            current: current.to_owned(),
        },
        None => UpdateStatus::Unknown,
    }
}

// ---------------------------------------------------------------- token

/// Token GitHub da `github.token` in `dock.json`, se c'è.
pub fn token_in_config(root: &Value) -> Option<String> {
    root.get("github")
        .and_then(|github| github.get("token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Token GitHub: prima `github.token` in `dock.json`, poi la variabile
/// d'ambiente `GITHUB_TOKEN`. Senza token le chiamate restano non
/// autenticate (limite pubblico di GitHub).
pub fn token_from(root: &Value) -> Option<String> {
    token_in_config(root).or_else(|| {
        std::env::var("GITHUB_TOKEN")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    })
}

// ---------------------------------------------------------------- parsing

fn text_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn short_date(text: &str) -> String {
    let clean = text.trim();
    if clean.len() >= 10 {
        clean[..10].to_owned()
    } else {
        clean.to_owned()
    }
}

/// Testo breve: prima riga senza markdown, al massimo 110 caratteri.
fn brief_body(text: &str) -> String {
    let line = text
        .lines()
        .map(|line| line.trim().trim_start_matches('#').trim())
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let flat = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= 110 {
        return flat;
    }
    let kept: String = flat.chars().take(109).collect();
    format!("{}…", kept.trim_end())
}

/// Legge la risposta di `/releases`: salta le bozze e le voci senza tag o URL.
pub fn parse_releases(payload: &Value) -> Vec<ReleaseInfo> {
    let Some(items) = payload.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter(|item| !item.get("draft").and_then(Value::as_bool).unwrap_or(false))
        .filter_map(|item| {
            let version = text_field(item, "tag_name");
            let url = text_field(item, "html_url");
            if version.is_empty() || url.is_empty() {
                return None;
            }
            let name = text_field(item, "name");
            let title = if name.is_empty() || name == version {
                version.clone()
            } else {
                name
            };
            let date = {
                let published = text_field(item, "published_at");
                if published.is_empty() {
                    short_date(&text_field(item, "created_at"))
                } else {
                    short_date(&published)
                }
            };
            Some(ReleaseInfo {
                version,
                title,
                body: brief_body(&text_field(item, "body")),
                date,
                url,
            })
        })
        .collect()
}

/// Legge la risposta di `/commits?sha=main`.
pub fn parse_commits(payload: &Value) -> Vec<CommitInfo> {
    let Some(items) = payload.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let sha = text_field(item, "sha");
            if sha.is_empty() {
                return None;
            }
            let commit = item.get("commit");
            let message = commit
                .and_then(|value| value.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let title = message
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("")
                .to_owned();
            let date = short_date(
                commit
                    .and_then(|value| value.get("author"))
                    .and_then(|author| author.get("date"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            );
            let mut url = text_field(item, "html_url");
            if url.is_empty() {
                url = format!("https://github.com/{REPO}/commit/{sha}");
            }
            Some(CommitInfo {
                sha,
                title: if title.is_empty() {
                    "Commit senza titolo".to_owned()
                } else {
                    title
                },
                date,
                url,
            })
        })
        .collect()
}

// ---------------------------------------------------------------- cache

/// Percorso della cache: `novita-cache.json` accanto a `dock.json`.
pub fn cache_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name("novita-cache.json")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cache {
    /// Secondi Unix dell'ultimo download riuscito.
    pub fetched_at: u64,
    pub news: News,
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0)
}

/// Vero se la lista scaricata vale ancora (meno di 30 minuti).
pub fn cache_is_fresh(fetched_at: u64, now: u64) -> bool {
    fetched_at > 0 && now.saturating_sub(fetched_at) < CACHE_TTL.as_secs()
}

fn news_to_json(news: &News) -> Value {
    json!({
        "releases": news.releases.iter().map(|release| json!({
            "tag_name": release.version,
            "name": release.title,
            "body": release.body,
            "published_at": release.date,
            "html_url": release.url,
        })).collect::<Vec<_>>(),
        "commits": news.commits.iter().map(|commit| json!({
            "sha": commit.sha,
            "html_url": commit.url,
            "commit": {
                "message": commit.title,
                "author": { "date": commit.date },
            },
        })).collect::<Vec<_>>(),
    })
}

pub fn save_cache(path: &Path, cache: &Cache) -> bool {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let payload = json!({
        "fetched_at": cache.fetched_at,
        "news": news_to_json(&cache.news),
    });
    match serde_json::to_string_pretty(&payload) {
        Ok(mut text) => {
            text.push('\n');
            std::fs::write(path, text).is_ok()
        }
        Err(_) => false,
    }
}

/// Legge la cache; `None` se manca o non è leggibile.
pub fn load_cache(path: &Path) -> Option<Cache> {
    let text = std::fs::read_to_string(path).ok()?;
    let payload: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let fetched_at = payload.get("fetched_at")?.as_u64()?;
    let news = payload.get("news")?;
    Some(Cache {
        fetched_at,
        news: News {
            releases: parse_releases(news.get("releases").unwrap_or(&Value::Null)),
            commits: parse_commits(news.get("commits").unwrap_or(&Value::Null)),
        },
    })
}

// ---------------------------------------------------------------- rete

fn github_get(agent: &ureq::Agent, url: &str, token: Option<&str>) -> Result<Value, String> {
    let mut request = agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", USER_AGENT);
    if let Some(token) = token {
        request = request.header("Authorization", &format!("Bearer {token}"));
    }
    let mut response = request
        .call()
        .map_err(|error| match error {
            ureq::Error::Timeout(_) => "GitHub non risponde in tempo.".to_owned(),
            other => format!("GitHub non risponde ({other})."),
        })?;
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    if status >= 400 {
        return Err(if status == 403 || status == 429 {
            format!("GitHub ha rifiutato la richiesta ({status}): limite di richieste raggiunto.")
        } else {
            format!("GitHub ha risposto {status}.")
        });
    }
    serde_json::from_str::<Value>(&text).map_err(|_| "Risposta di GitHub non leggibile.".to_owned())
}

/// Scarica release e commit da GitHub. Se i commit non arrivano ma le release
/// sì, la lista esce lo stesso.
pub fn fetch(token: Option<&str>) -> Result<News, String> {
    fetch_from(RELEASES_URL, COMMITS_URL, token)
}

fn fetch_from(releases_url: &str, commits_url: &str, token: Option<&str>) -> Result<News, String> {
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .new_agent();
    let releases = github_get(&agent, releases_url, token)?;
    let commits = github_get(&agent, commits_url, token).unwrap_or(Value::Null);
    Ok(News {
        releases: parse_releases(&releases),
        commits: parse_commits(&commits),
    })
}

// ---------------------------------------------------------------- righe

/// Riga pronta per l'interfaccia. `url: None` è il comando «Aggiorna».
#[derive(Clone, Debug, PartialEq)]
pub struct NewsRow {
    pub title: String,
    pub subtitle: String,
    pub icon: String,
    pub category: String,
    pub url: Option<String>,
    pub copy: Option<String>,
}

/// Righe comuni a launcher e scheda della dock: prima «Aggiorna», poi lo stato
/// della versione, le release e gli ultimi commit di `main`.
pub fn list_items(news: &News, current: &str) -> Vec<NewsRow> {
    let mut rows: Vec<NewsRow> = Vec::new();
    rows.push(NewsRow {
        title: "Aggiorna".to_owned(),
        subtitle: "Rileggi release e commit da GitHub · cache di 30 minuti".to_owned(),
        icon: "AG".to_owned(),
        category: "Novità".to_owned(),
        url: None,
        copy: None,
    });
    let status = update_status(news, current);
    let status_url = news
        .latest_release()
        .map(|release| release.url.clone())
        .unwrap_or_else(|| RELEASES_PAGE.to_owned());
    if news.is_empty() {
        rows.push(NewsRow {
            title: "Ancora nessuna novità caricata".to_owned(),
            subtitle: "Premi «Aggiorna» per leggere GitHub".to_owned(),
            icon: "NG".to_owned(),
            category: "Stato".to_owned(),
            url: Some(status_url),
            copy: None,
        });
    } else {
        let title = if status.has_update() {
            format!("● {}", status.message())
        } else {
            status.message()
        };
        rows.push(NewsRow {
            title,
            subtitle: format!(
                "Versione attuale: v{} · GitHub {REPO}",
                clean_version(current)
            ),
            icon: if status.has_update() { "↑".to_owned() } else { "OK".to_owned() },
            category: "Stato".to_owned(),
            url: Some(status_url),
            copy: Some(format!("v{}", clean_version(current))),
        });
    }
    for release in &news.releases {
        let version = clean_version(&release.version);
        let title = if release.title == release.version {
            format!("v{version}")
        } else {
            format!("v{version} · {}", release.title)
        };
        let subtitle = if release.body.is_empty() {
            if release.date.is_empty() {
                "Release su GitHub".to_owned()
            } else {
                release.date.clone()
            }
        } else if release.date.is_empty() {
            release.body.clone()
        } else {
            format!("{} · {}", release.date, release.body)
        };
        rows.push(NewsRow {
            title,
            subtitle,
            icon: "RL".to_owned(),
            category: "Release".to_owned(),
            url: Some(release.url.clone()),
            copy: Some(release.url.clone()),
        });
    }
    for commit in &news.commits {
        let subtitle = if commit.date.is_empty() {
            commit.short_sha().to_owned()
        } else {
            format!("{} · {}", commit.short_sha(), commit.date)
        };
        rows.push(NewsRow {
            title: commit.title.clone(),
            subtitle,
            icon: "CM".to_owned(),
            category: "Commit".to_owned(),
            url: Some(commit.url.clone()),
            copy: Some(commit.url.clone()),
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::sync::Arc;

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "nokk-news-{name}-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or_default()
        ))
    }

    #[test]
    fn versions_are_compared_numerically() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("0.1.0"), Some((0, 1, 0)));
        assert_eq!(parse_version("V2.5"), Some((2, 5, 0)));
        assert_eq!(parse_version("v1.2.3-beta.1"), Some((1, 2, 3)));
        assert_eq!(parse_version("banana"), None);
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(clean_version(" v1.2.3 "), "1.2.3");
        assert!(is_newer("v1.2.3", "0.1.0"));
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(is_newer("2.0", "1.9.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.2.0"));
        assert!(!is_newer("v0.1.0-beta", "0.1.0"));
        assert_eq!(compare_versions("v1.0", "1.0.0"), Some(Ordering::Equal));
        assert_eq!(compare_versions("x", "1.0.0"), None);
    }

    #[test]
    fn update_messages_name_both_versions() {
        let news = News {
            releases: vec![ReleaseInfo {
                version: "v1.2.3".to_owned(),
                ..ReleaseInfo::default()
            }],
            commits: Vec::new(),
        };
        let available = update_status(&news, "0.1.0");
        assert_eq!(
            available.message(),
            "Nuova versione disponibile: v1.2.3 (hai v0.1.0)"
        );
        assert!(available.has_update());

        let same = update_status(&news, "v1.2.3");
        assert_eq!(same.message(), "Sei aggiornato");
        assert!(!same.has_update());

        let older = update_status(&news, "2.0.0");
        assert_eq!(older.message(), "Sei aggiornato");
        assert!(!older.has_update());

        let none = update_status(&News::default(), "0.1.0");
        assert_eq!(none, UpdateStatus::Unknown);
        assert_eq!(none.message(), "Nessuna release pubblicata");
        assert!(!none.has_update());
    }

    #[test]
    fn github_release_payload_is_parsed() {
        let payload = json!([
            {
                "tag_name": "v0.3.0",
                "name": "Novità e correzioni",
                "draft": false,
                "prerelease": false,
                "body": "## Correzioni\n- Sistemata la scorciatoia\n- Altra riga",
                "published_at": "2026-12-20T10:30:00Z",
                "html_url": "https://github.com/MrFranz2010/nokk-dock/releases/tag/v0.3.0"
            },
            {
                "tag_name": "v0.4.0",
                "name": "Bozza",
                "draft": true,
                "body": "non deve uscire",
                "published_at": "2026-12-21T10:30:00Z",
                "html_url": "https://github.com/MrFranz2010/nokk-dock/releases/tag/v0.4.0"
            },
            {
                "tag_name": "",
                "html_url": "https://example.com"
            },
            {
                "tag_name": "v0.2.0",
                "name": "v0.2.0",
                "body": "",
                "created_at": "2026-11-01T08:00:00Z",
                "html_url": "https://github.com/MrFranz2010/nokk-dock/releases/tag/v0.2.0"
            }
        ]);
        let releases = parse_releases(&payload);
        assert_eq!(releases.len(), 2);
        assert_eq!(releases[0].version, "v0.3.0");
        assert_eq!(releases[0].title, "Novità e correzioni");
        assert_eq!(releases[0].body, "Correzioni");
        assert_eq!(releases[0].date, "2026-12-20");
        assert!(releases[0].url.ends_with("/v0.3.0"));
        assert_eq!(releases[1].title, "v0.2.0");
        assert_eq!(releases[1].body, "");
        assert_eq!(releases[1].date, "2026-11-01");
        // Una risposta che non è un elenco non rompe niente.
        assert!(parse_releases(&json!({"message": "Not Found"})).is_empty());
    }

    #[test]
    fn github_commit_payload_is_parsed() {
        let payload = json!([
            {
                "sha": "d77c97fbbbb8764fc2060aec9ab9bc613d523045",
                "html_url": "https://github.com/MrFranz2010/nokk-dock/commit/d77c97fbbbb8764fc2060aec9ab9bc613d523045",
                "commit": {
                    "message": "Registra la scorciatoia globale\n\nDettagli lunghi che non servono nella lista.",
                    "author": { "date": "2026-12-25T16:08:33Z" }
                }
            },
            {
                "sha": "abc1234",
                "commit": {
                    "message": "Senza link esplicito\nseconda riga",
                    "author": { "date": "2026-12-24T10:00:00Z" }
                }
            },
            { "sha": "" }
        ]);
        let commits = parse_commits(&payload);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].title, "Registra la scorciatoia globale");
        assert_eq!(commits[0].short_sha(), "d77c97f");
        assert_eq!(commits[0].date, "2026-12-25");
        assert!(commits[0].url.contains("/commit/d77c97f"));
        assert_eq!(commits[1].title, "Senza link esplicito");
        assert_eq!(
            commits[1].url,
            "https://github.com/MrFranz2010/nokk-dock/commit/abc1234"
        );
        assert!(parse_commits(&json!({})).is_empty());
    }

    #[test]
    fn cache_roundtrip_and_freshness() {
        let path = temp_file("cache");
        assert!(load_cache(&path).is_none());
        let cache = Cache {
            fetched_at: 1_000_000,
            news: News {
                releases: vec![ReleaseInfo {
                    version: "v0.2.0".to_owned(),
                    title: "Seconda".to_owned(),
                    body: "Testo breve".to_owned(),
                    date: "2026-12-20".to_owned(),
                    url: "https://github.com/MrFranz2010/nokk-dock/releases/tag/v0.2.0".to_owned(),
                }],
                commits: vec![CommitInfo {
                    sha: "d77c97fbbbb8764fc2060aec9ab9bc613d523045".to_owned(),
                    title: "Registra la scorciatoia globale".to_owned(),
                    date: "2026-12-25".to_owned(),
                    url: "https://github.com/MrFranz2010/nokk-dock/commit/d77c97f".to_owned(),
                }],
            },
        };
        assert!(save_cache(&path, &cache));
        let loaded = load_cache(&path).expect("cache salvata da rileggere");
        assert_eq!(loaded, cache);
        // Entro 30 minuti la cache vale, dopo no.
        assert!(cache_is_fresh(cache.fetched_at, cache.fetched_at + 29 * 60));
        assert!(!cache_is_fresh(cache.fetched_at, cache.fetched_at + 31 * 60));
        assert!(!cache_is_fresh(0, 12345));
        // File rotto: come se non ci fosse.
        std::fs::write(&path, "non è json").unwrap();
        assert!(load_cache(&path).is_none());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn github_token_comes_from_the_config() {
        assert_eq!(
            token_in_config(&json!({"github": {"token": " ghp_test "}})),
            Some("ghp_test".to_owned())
        );
        assert_eq!(token_in_config(&json!({"github": {"token": "  "}})), None);
        assert_eq!(token_in_config(&json!({})), None);
        assert_eq!(token_in_config(&json!({"github": "rotta"})), None);
    }

    /// Server usa-e-getta: registra le richieste e risponde con i JSON dati.
    fn serve(bodies: Vec<&'static str>) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        let bodies = Arc::new(bodies);
        std::thread::spawn(move || {
            for body in bodies.iter() {
                let Ok((stream, _)) = listener.accept() else {
                    return;
                };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    request.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                let _ = tx.send(request);
                let mut stream = stream;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        (format!("http://127.0.0.1:{port}"), rx)
    }

    #[test]
    fn fetch_uses_the_token_and_parses_both_lists() {
        let (base, requests) = serve(vec![
            r#"[{"tag_name":"v1.0.0","name":"Prima","body":"Novità","published_at":"2026-12-20T10:00:00Z","html_url":"https://github.com/MrFranz2010/nokk-dock/releases/tag/v1.0.0"}]"#,
            r#"[{"sha":"d77c97fbbbb8764fc2060aec9ab9bc613d523045","html_url":"https://github.com/MrFranz2010/nokk-dock/commit/d77c97f","commit":{"message":"Primo commit","author":{"date":"2026-12-25T16:08:33Z"}}}]"#,
        ]);
        let news = fetch_from(
            &format!("{base}/releases"),
            &format!("{base}/commits"),
            Some("ghp_segreto"),
        )
        .unwrap();
        assert_eq!(news.releases.len(), 1);
        assert_eq!(news.releases[0].version, "v1.0.0");
        assert_eq!(news.commits.len(), 1);
        assert_eq!(news.commits[0].title, "Primo commit");
        let first = requests.recv().unwrap();
        let lower = first.to_ascii_lowercase();
        assert!(lower.contains("authorization: bearer ghp_segreto"), "{first}");
        assert!(lower.contains("user-agent: nokk-dock-rs/0.1"), "{first}");
        let second = requests.recv().unwrap();
        assert!(second.contains("/commits"), "{second}");
        // Senza token nessun header Authorization.
        let (base, requests) = serve(vec![
            r#"[]"#,
            r#"[{"sha":"abc1234","commit":{"message":"Solo commit","author":{"date":"2026-12-24T10:00:00Z"}}}]"#,
        ]);
        let news = fetch_from(
            &format!("{base}/releases"),
            &format!("{base}/commits"),
            None,
        )
        .unwrap();
        assert!(news.releases.is_empty());
        assert_eq!(news.commits.len(), 1);
        let first = requests.recv().unwrap();
        assert!(!first.to_ascii_lowercase().contains("authorization:"), "{first}");
    }

    #[test]
    fn fetch_reports_github_errors() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                // Legge la richiesta prima di rispondere: se il server chiude
                // con dati non letti, Windows risponde con un reset e il
                // client non vede mai il 403.
                let mut request = [0u8; 1024];
                let _ = std::io::Read::read(&mut stream, &mut request);
                let _ = stream.write_all(
                    b"HTTP/1.1 403 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
                );
                let _ = std::io::Write::flush(&mut stream);
            }
        });
        let error = fetch_from(
            &format!("http://127.0.0.1:{port}/releases"),
            &format!("http://127.0.0.1:{port}/commits"),
            None,
        )
        .unwrap_err();
        assert!(error.contains("403"), "{error}");
        assert!(error.contains("limite di richieste"), "{error}");
        // Porta chiusa: GitHub non raggiungibile.
        let error = fetch_from(
            "http://127.0.0.1:1/releases",
            "http://127.0.0.1:1/commits",
            None,
        )
        .unwrap_err();
        assert!(error.starts_with("GitHub non risponde"), "{error}");
        assert_eq!(CACHE_TTL, Duration::from_secs(30 * 60));
    }

    #[test]
    fn list_items_shows_refresh_status_releases_and_commits() {
        let news = News {
            releases: vec![ReleaseInfo {
                version: "v1.2.0".to_owned(),
                title: "Novità".to_owned(),
                body: "Correzioni".to_owned(),
                date: "2026-12-20".to_owned(),
                url: "https://github.com/MrFranz2010/nokk-dock/releases/tag/v1.2.0".to_owned(),
            }],
            commits: vec![CommitInfo {
                sha: "d77c97fbbbb8764fc2060aec9ab9bc613d523045".to_owned(),
                title: "Registra la scorciatoia globale".to_owned(),
                date: "2026-12-25".to_owned(),
                url: "https://github.com/MrFranz2010/nokk-dock/commit/d77c97f".to_owned(),
            }],
        };
        let rows = list_items(&news, "0.1.0");
        assert_eq!(rows.len(), 4);
        // Prima riga: «Aggiorna» (nessun URL = azione di ricarica).
        assert_eq!(rows[0].title, "Aggiorna");
        assert_eq!(rows[0].url, None);
        // Stato con avviso e pallino.
        assert_eq!(
            rows[1].title,
            "● Nuova versione disponibile: v1.2.0 (hai v0.1.0)"
        );
        assert_eq!(rows[1].category, "Stato");
        // Release con data, testo breve e link.
        assert_eq!(rows[2].title, "v1.2.0 · Novità");
        assert_eq!(rows[2].subtitle, "2026-12-20 · Correzioni");
        assert!(rows[2].url.as_deref().unwrap().ends_with("/v1.2.0"));
        // Commit con sha breve e link.
        assert_eq!(rows[3].title, "Registra la scorciatoia globale");
        assert_eq!(rows[3].subtitle, "d77c97f · 2026-12-25");
        assert!(rows[3].url.as_deref().unwrap().contains("/commit/d77c97f"));

        let same = list_items(&news, "v1.2.0");
        assert_eq!(same[1].title, "Sei aggiornato");
        assert!(!same[1].title.contains('●'));
        assert_eq!(same[1].icon, "OK");

        let empty = list_items(&News::default(), "0.1.0");
        assert_eq!(empty.len(), 2);
        assert_eq!(empty[1].title, "Ancora nessuna novità caricata");
        assert_eq!(empty[1].url.as_deref(), Some(RELEASES_PAGE));
    }
}
