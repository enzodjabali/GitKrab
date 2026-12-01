use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use image::DynamicImage;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::avatars::{ACCEPTED_FORMATS, decode};
use crate::git::Remote;

const GITHUB_NOREPLY_DOMAIN: &str = "users.noreply.github.com";
const GITHUB_AVATARS: &str = "https://avatars.githubusercontent.com";
const GITHUB_API: &str = "https://api.github.com";
const GRAVATAR: &str = "https://gravatar.com/avatar";
const REQUESTED_SIDE: u32 = 128;
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(10 * 60);
const RATE_LIMIT_PAUSE: Duration = Duration::from_secs(60 * 60);
const PREFERRED_REMOTE: &str = "origin";
const PLACEHOLDER_MARKERS: [&str; 3] = ["gravatar.com/", "avatar_default", "no_avatar"];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Forge {
    GitHub {
        owner: String,
        repository: String,
    },
    GitLab {
        base: String,
    },
    Gitea {
        base: String,
        owner: String,
        repository: String,
    },
}

impl Forge {
    pub fn of_remotes(remotes: &[Remote]) -> Option<Forge> {
        let preferred = remotes
            .iter()
            .find(|remote| remote.name == PREFERRED_REMOTE);
        preferred
            .into_iter()
            .chain(remotes.iter())
            .find_map(|remote| Self::from_url(&remote.url))
    }

    pub fn from_url(url: &str) -> Option<Forge> {
        let (base, host, path) = split_remote_url(url)?;
        let labels: Vec<&str> = host.split('.').collect();
        let named = |prefix: &str| labels.iter().any(|label| label.starts_with(prefix));
        let owner_and_repository = || match path.as_slice() {
            [.., owner, repository] => Some((owner.clone(), repository.clone())),
            _ => None,
        };
        if matches!(
            host.as_str(),
            "github.com" | "www.github.com" | "ssh.github.com"
        ) {
            let (owner, repository) = owner_and_repository()?;
            return Some(Forge::GitHub { owner, repository });
        }
        if named("gitlab") {
            return Some(Forge::GitLab { base });
        }
        if matches!(host.as_str(), "codeberg.org" | "gitea.com")
            || named("gitea")
            || named("forgejo")
        {
            let (owner, repository) = owner_and_repository()?;
            let prefix = &path[..path.len() - 2];
            let base = prefix
                .iter()
                .fold(base, |base, segment| format!("{base}/{segment}"));
            return Some(Forge::Gitea {
                base,
                owner,
                repository,
            });
        }
        None
    }

    pub fn describe(&self) -> String {
        match self {
            Forge::GitHub { owner, repository } => format!("github {owner}/{repository}"),
            Forge::GitLab { base } => format!("gitlab {base}"),
            Forge::Gitea {
                base,
                owner,
                repository,
            } => format!("gitea {base} {owner}/{repository}"),
        }
    }
}

fn split_remote_url(url: &str) -> Option<(String, String, Vec<String>)> {
    let url = url.trim();
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => {
            let (authority, path) = url.split_once(':')?;
            if authority.contains('/') || authority.len() < 2 {
                return None;
            }
            return assemble("https", authority, path, false);
        }
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    match scheme.as_str() {
        "http" | "https" => assemble(&scheme, authority, path, true),
        "ssh" | "git" | "git+ssh" | "ssh+git" => assemble("https", authority, path, false),
        _ => None,
    }
}

fn assemble(
    scheme: &str,
    authority: &str,
    path: &str,
    keep_port: bool,
) -> Option<(String, String, Vec<String>)> {
    let host_and_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = host_and_port
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if host.is_empty() || !host.contains('.') {
        return None;
    }
    let shown = if keep_port {
        host_and_port.to_ascii_lowercase()
    } else {
        host.clone()
    };
    let segments: Vec<String> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| segment.trim_end_matches(".git").to_string())
        .filter(|segment| !segment.is_empty())
        .collect();
    Some((format!("{scheme}://{shown}"), host, segments))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubAccount {
    Id(u64),
    Login(String),
}

pub fn github_noreply(email: &str) -> Option<GitHubAccount> {
    let (user, domain) = email.trim().rsplit_once('@')?;
    if !domain.eq_ignore_ascii_case(GITHUB_NOREPLY_DOMAIN) {
        return None;
    }
    if let Some((id, login)) = user.split_once('+') {
        let valid = !login.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit());
        return id.parse().ok().filter(|_| valid).map(GitHubAccount::Id);
    }
    let valid = !user.is_empty()
        && user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    valid.then(|| GitHubAccount::Login(user.to_string()))
}

pub fn normalized_email(email: &str) -> String {
    email.trim().to_lowercase()
}

pub fn email_hash(email: &str) -> String {
    hex(&Sha256::digest(normalized_email(email).as_bytes()))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    GitHubAccount(GitHubAccount),
    GitLab {
        base: String,
    },
    Gitea {
        base: String,
        owner: String,
        repository: String,
        commit: String,
    },
    GitHubCommits {
        owner: String,
        repository: String,
    },
    Gravatar,
}

pub fn sources(email: &str, forge: Option<&Forge>, commit: Option<&str>) -> Vec<Source> {
    let mut sources = Vec::new();
    sources.extend(github_noreply(email).map(Source::GitHubAccount));
    let commit = commit.filter(|commit| is_commit_id(commit));
    match forge {
        Some(Forge::GitLab { base }) => sources.push(Source::GitLab { base: base.clone() }),
        Some(Forge::Gitea {
            base,
            owner,
            repository,
        }) => sources.extend(commit.map(|commit| Source::Gitea {
            base: base.clone(),
            owner: owner.clone(),
            repository: repository.clone(),
            commit: commit.to_string(),
        })),
        Some(Forge::GitHub { owner, repository }) => sources.push(Source::GitHubCommits {
            owner: owner.clone(),
            repository: repository.clone(),
        }),
        None => {}
    }
    sources.push(Source::Gravatar);
    sources
}

fn is_commit_id(commit: &str) -> bool {
    matches!(commit.len(), 40 | 64) && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    pub rate_limit_left: Option<u64>,
    pub rate_limit_reset: Option<u64>,
}

pub trait Fetch: Send + Sync {
    fn get(&self, url: &str, json: bool) -> Option<Reply>;
}

pub enum Outcome {
    Found(DynamicImage),
    Missing,
    Unsure(Duration),
}

enum Step {
    Image(DynamicImage),
    Nothing,
    Unsure(Duration),
}

#[derive(Default)]
struct GitHubLimits {
    paused_until: Option<SystemTime>,
    private: HashSet<(String, String)>,
}

pub struct Resolver<F> {
    fetch: F,
    github: Mutex<GitHubLimits>,
}

impl<F: Fetch> Resolver<F> {
    pub fn new(fetch: F) -> Self {
        Self {
            fetch,
            github: Mutex::default(),
        }
    }

    pub fn resolve(
        &self,
        email: &str,
        forge: Option<&Forge>,
        commit: Option<&str>,
        now: SystemTime,
    ) -> Outcome {
        let mut retry: Option<Duration> = None;
        for source in sources(email, forge, commit) {
            match self.try_source(&source, email, now) {
                Step::Image(image) => return Outcome::Found(image),
                Step::Nothing => {}
                Step::Unsure(after) => retry = Some(retry.map_or(after, |known| known.min(after))),
            }
        }
        retry.map_or(Outcome::Missing, Outcome::Unsure)
    }

    fn try_source(&self, source: &Source, email: &str, now: SystemTime) -> Step {
        match source {
            Source::GitHubAccount(GitHubAccount::Id(id)) => {
                self.image(&format!("{GITHUB_AVATARS}/u/{id}?s={REQUESTED_SIDE}"))
            }
            Source::GitHubAccount(GitHubAccount::Login(login)) => self.image(&format!(
                "{GITHUB_AVATARS}/{}?s={REQUESTED_SIDE}",
                encode(login)
            )),
            Source::GitLab { base } => {
                let url = format!(
                    "{base}/api/v4/avatar?email={}&size={REQUESTED_SIDE}",
                    encode(&normalized_email(email))
                );
                self.linked_image(&url, base, &["avatar_url"])
            }
            Source::Gitea {
                base,
                owner,
                repository,
                commit,
            } => {
                let url = format!(
                    "{base}/api/v1/repos/{}/{}/git/commits/{commit}?stat=false&verification=false&files=false",
                    encode(owner),
                    encode(repository)
                );
                self.linked_image(&url, base, &["author", "avatar_url"])
            }
            Source::GitHubCommits { owner, repository } => {
                self.github_commits(owner, repository, email, now)
            }
            Source::Gravatar => self.image(&format!(
                "{GRAVATAR}/{}?s={REQUESTED_SIDE}&d=404",
                email_hash(email)
            )),
        }
    }

    fn github_commits(&self, owner: &str, repository: &str, email: &str, now: SystemTime) -> Step {
        let repository_key = (owner.to_lowercase(), repository.to_lowercase());
        {
            let limits = self
                .github
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if let Some(until) = limits.paused_until
                && until > now
            {
                return Step::Unsure(until.duration_since(now).unwrap_or(RATE_LIMIT_PAUSE));
            }
            if limits.private.contains(&repository_key) {
                return Step::Nothing;
            }
        }
        let url = format!(
            "{GITHUB_API}/repos/{}/{}/commits?author={}&per_page=1",
            encode(owner),
            encode(repository),
            encode(&normalized_email(email))
        );
        let Some(reply) = self.fetch.get(&url, true) else {
            return Step::Unsure(RETRY_AFTER_FAILURE);
        };
        let refused = matches!(reply.status, 403 | 429);
        if refused || reply.rate_limit_left == Some(0) {
            let until = reply
                .rate_limit_reset
                .map(|reset| UNIX_EPOCH + Duration::from_secs(reset))
                .filter(|until| *until > now)
                .unwrap_or(now + RATE_LIMIT_PAUSE);
            let mut limits = self
                .github
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            limits.paused_until = Some(until);
            if refused {
                return Step::Unsure(until.duration_since(now).unwrap_or(RATE_LIMIT_PAUSE));
            }
        }
        match reply.status {
            200 => {}
            404 => {
                let mut limits = self
                    .github
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                limits.private.insert(repository_key);
                return Step::Nothing;
            }
            status if status >= 500 => return Step::Unsure(RETRY_AFTER_FAILURE),
            _ => return Step::Nothing,
        }
        let link = serde_json::from_slice::<Value>(&reply.body)
            .ok()
            .and_then(|value| {
                value
                    .get(0)?
                    .get("author")?
                    .get("avatar_url")?
                    .as_str()
                    .map(str::to_string)
            });
        match link.and_then(|link| usable_link(&link, GITHUB_AVATARS)) {
            Some(link) => self.image(&with_size(&link, "s")),
            None => Step::Nothing,
        }
    }

    fn linked_image(&self, url: &str, base: &str, path: &[&str]) -> Step {
        let Some(reply) = self.fetch.get(url, true) else {
            return Step::Unsure(RETRY_AFTER_FAILURE);
        };
        match reply.status {
            200 => {}
            status if status == 429 || status >= 500 => return Step::Unsure(RETRY_AFTER_FAILURE),
            _ => return Step::Nothing,
        }
        let link = serde_json::from_slice::<Value>(&reply.body)
            .ok()
            .and_then(|value| {
                path.iter()
                    .try_fold(&value, |value, key| value.get(key))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
        match link.and_then(|link| usable_link(&link, base)) {
            Some(link) => self.image(&link),
            None => Step::Nothing,
        }
    }

    fn image(&self, url: &str) -> Step {
        let Some(reply) = self.fetch.get(url, false) else {
            return Step::Unsure(RETRY_AFTER_FAILURE);
        };
        match reply.status {
            200 => match decode(&reply.body, &ACCEPTED_FORMATS) {
                Ok(image) => Step::Image(image),
                Err(_) => Step::Nothing,
            },
            status if status == 429 || status >= 500 => Step::Unsure(RETRY_AFTER_FAILURE),
            _ => Step::Nothing,
        }
    }
}

fn usable_link(link: &str, base: &str) -> Option<String> {
    let link = link.trim();
    if link.is_empty()
        || PLACEHOLDER_MARKERS
            .iter()
            .any(|marker| link.contains(marker))
    {
        return None;
    }
    if link.starts_with("https://") || link.starts_with("http://") {
        Some(link.to_string())
    } else if link.starts_with('/') && !link.starts_with("//") {
        Some(format!("{}{link}", base.trim_end_matches('/')))
    } else {
        None
    }
}

fn with_size(link: &str, parameter: &str) -> String {
    let separator = if link.contains('?') { '&' } else { '?' };
    format!("{link}{separator}{parameter}={REQUESTED_SIDE}")
}

pub struct HttpFetch {
    agent: ureq::Agent,
    enabled: Arc<AtomicBool>,
}

const IMAGE_SIZE_LIMIT: u64 = 2 * 1024 * 1024;
const JSON_SIZE_LIMIT: u64 = 256 * 1024;
const TOTAL_TIMEOUT: Duration = Duration::from_secs(6);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REDIRECT_LIMIT: u32 = 4;

impl HttpFetch {
    pub fn new(user_agent: String, enabled: Arc<AtomicBool>) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(TOTAL_TIMEOUT))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .http_status_as_error(false)
            .max_redirects(REDIRECT_LIMIT)
            .user_agent(user_agent)
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
            enabled,
        }
    }
}

impl Fetch for HttpFetch {
    fn get(&self, url: &str, json: bool) -> Option<Reply> {
        if !self.enabled.load(Ordering::Relaxed) {
            return None;
        }
        let accept = if json {
            "application/json"
        } else {
            "image/png, image/jpeg, image/gif, image/webp, image/*;q=0.8"
        };
        let mut response = self.agent.get(url).header("Accept", accept).call().ok()?;
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse::<u64>().ok())
        };
        let rate_limit_left = header("x-ratelimit-remaining");
        let rate_limit_reset = header("x-ratelimit-reset");
        let status = response.status().as_u16();
        let limit = if json {
            JSON_SIZE_LIMIT
        } else {
            IMAGE_SIZE_LIMIT
        };
        let body = if status == 200 {
            response
                .body_mut()
                .with_config()
                .limit(limit)
                .read_to_vec()
                .ok()?
        } else {
            Vec::new()
        };
        Some(Reply {
            status,
            body,
            rate_limit_left,
            rate_limit_reset,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    use crate::avatars::encode_png;
    use image::{Rgba, RgbaImage};

    fn remote(name: &str, url: &str) -> Remote {
        Remote {
            name: name.to_string(),
            url: url.to_string(),
        }
    }

    #[test]
    fn reads_both_forms_of_github_noreply_addresses() {
        assert_eq!(
            github_noreply("583231+octocat@users.noreply.github.com"),
            Some(GitHubAccount::Id(583231))
        );
        assert_eq!(
            github_noreply("49699333+dependabot[bot]@users.noreply.github.com"),
            Some(GitHubAccount::Id(49699333))
        );
        assert_eq!(
            github_noreply(" Octocat@Users.NoReply.GitHub.com"),
            Some(GitHubAccount::Login("Octocat".to_string()))
        );
        for other in [
            "octocat@github.com",
            "abc+octocat@users.noreply.github.com",
            "+octocat@users.noreply.github.com",
            "12+@users.noreply.github.com",
            "@users.noreply.github.com",
            "octo cat@users.noreply.github.com",
            "octocat@users.noreply.github.com.example.org",
        ] {
            assert_eq!(github_noreply(other), None, "{other}");
        }
    }

    #[test]
    fn recognises_known_forges_from_remote_urls() {
        let github = Some(Forge::GitHub {
            owner: "octocat".to_string(),
            repository: "Hello-World".to_string(),
        });
        for url in [
            "https://github.com/octocat/Hello-World.git",
            "git@github.com:octocat/Hello-World.git",
            "ssh://git@ssh.github.com:443/octocat/Hello-World",
            "https://token:secret@github.com/octocat/Hello-World/",
        ] {
            assert_eq!(Forge::from_url(url), github, "{url}");
        }
        assert_eq!(
            Forge::from_url("git@gitlab.gnome.org:GNOME/gtk.git"),
            Some(Forge::GitLab {
                base: "https://gitlab.gnome.org".to_string()
            })
        );
        assert_eq!(
            Forge::from_url("https://gitlab.example.com:8443/group/sub/project.git"),
            Some(Forge::GitLab {
                base: "https://gitlab.example.com:8443".to_string()
            })
        );
        assert_eq!(
            Forge::from_url("ssh://git@codeberg.org:2222/forgejo/forgejo.git"),
            Some(Forge::Gitea {
                base: "https://codeberg.org".to_string(),
                owner: "forgejo".to_string(),
                repository: "forgejo".to_string(),
            })
        );
        assert_eq!(
            Forge::from_url("http://gitea.example.org/code/team/app"),
            Some(Forge::Gitea {
                base: "http://gitea.example.org/code".to_string(),
                owner: "team".to_string(),
                repository: "app".to_string(),
            })
        );
        for other in [
            "/home/dev/repos/origin.git",
            "file:///srv/git/app.git",
            "https://example.com/team/app.git",
            "git@github.com:lonely",
            "C:/repos/app",
        ] {
            assert_eq!(Forge::from_url(other), None, "{other}");
        }
    }

    #[test]
    fn prefers_the_origin_remote() {
        let remotes = [
            remote("fork", "git@gitlab.com:someone/app.git"),
            remote("origin", "https://github.com/team/app.git"),
        ];
        assert!(matches!(
            Forge::of_remotes(&remotes),
            Some(Forge::GitHub { .. })
        ));
        assert!(matches!(
            Forge::of_remotes(&remotes[..1]),
            Some(Forge::GitLab { .. })
        ));
        assert_eq!(Forge::of_remotes(&[remote("origin", "/srv/app.git")]), None);
    }

    #[test]
    fn hashes_and_encodes_emails() {
        assert_eq!(
            email_hash(" Support@Gravatar.com "),
            hex(&Sha256::digest(b"support@gravatar.com"))
        );
        assert_eq!(email_hash("a@b.c").len(), 64);
        assert_eq!(encode("ada+git@example.com"), "ada%2Bgit%40example.com");
    }

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn orders_the_sources_from_the_most_specific() {
        let github = Forge::GitHub {
            owner: "o".to_string(),
            repository: "r".to_string(),
        };
        assert_eq!(
            sources(
                "1+octocat@users.noreply.github.com",
                Some(&github),
                Some(COMMIT)
            ),
            vec![
                Source::GitHubAccount(GitHubAccount::Id(1)),
                Source::GitHubCommits {
                    owner: "o".to_string(),
                    repository: "r".to_string()
                },
                Source::Gravatar,
            ]
        );
        let gitea = Forge::Gitea {
            base: "https://codeberg.org".to_string(),
            owner: "o".to_string(),
            repository: "r".to_string(),
        };
        assert_eq!(
            sources("ada@example.com", Some(&gitea), None),
            vec![Source::Gravatar]
        );
        assert_eq!(
            sources("ada@example.com", Some(&gitea), Some(COMMIT)).len(),
            2
        );
        let gitlab = Forge::GitLab {
            base: "https://gitlab.com".to_string(),
        };
        assert_eq!(
            sources("ada@example.com", Some(&gitlab), None),
            vec![
                Source::GitLab {
                    base: "https://gitlab.com".to_string()
                },
                Source::Gravatar
            ]
        );
        assert_eq!(
            sources("ada@example.com", None, None),
            vec![Source::Gravatar]
        );
    }

    #[derive(Default)]
    struct FakeWeb {
        pages: HashMap<String, (u16, Vec<u8>)>,
        asked: Mutex<Vec<String>>,
        rate_limit_left: Option<u64>,
    }

    impl FakeWeb {
        fn with(mut self, url: &str, status: u16, body: Vec<u8>) -> Self {
            self.pages.insert(url.to_string(), (status, body));
            self
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Fetch for &FakeWeb {
        fn get(&self, url: &str, _json: bool) -> Option<Reply> {
            self.asked.lock().unwrap().push(url.to_string());
            let (status, body) = self.pages.get(url).cloned()?;
            Some(Reply {
                status,
                body,
                rate_limit_left: self.rate_limit_left,
                rate_limit_reset: None,
            })
        }
    }

    fn png() -> Vec<u8> {
        encode_png(&RgbaImage::from_pixel(4, 4, Rgba([10, 20, 30, 255]))).unwrap()
    }

    fn gravatar(email: &str) -> String {
        format!("{GRAVATAR}/{}?s=128&d=404", email_hash(email))
    }

    fn found(outcome: Outcome) -> bool {
        matches!(outcome, Outcome::Found(_))
    }

    #[test]
    fn stops_at_the_first_source_with_an_image() {
        let email = "1+octocat@users.noreply.github.com";
        let web = FakeWeb::default().with(&format!("{GITHUB_AVATARS}/u/1?s=128"), 200, png());
        let github = Forge::GitHub {
            owner: "o".to_string(),
            repository: "r".to_string(),
        };
        let resolver = Resolver::new(&web);

        assert!(found(resolver.resolve(
            email,
            Some(&github),
            None,
            SystemTime::now()
        )));
        assert_eq!(web.asked(), vec![format!("{GITHUB_AVATARS}/u/1?s=128")]);
    }

    #[test]
    fn falls_through_the_forge_to_gravatar_without_its_placeholder() {
        let email = "ada@example.com";
        let lookup = format!(
            "https://gitlab.com/api/v4/avatar?email={}&size=128",
            encode(email)
        );
        let web = FakeWeb::default()
            .with(
                &lookup,
                200,
                br#"{"avatar_url":"https://secure.gravatar.com/avatar/x?s=128&d=identicon"}"#
                    .to_vec(),
            )
            .with(&gravatar(email), 200, png());
        let gitlab = Forge::GitLab {
            base: "https://gitlab.com".to_string(),
        };

        assert!(found(Resolver::new(&web).resolve(
            email,
            Some(&gitlab),
            None,
            SystemTime::now()
        )));
        assert_eq!(web.asked(), vec![lookup, gravatar(email)]);
    }

    #[test]
    fn follows_a_gitea_account_avatar() {
        let email = "ada@example.com";
        let lookup = format!(
            "https://codeberg.org/api/v1/repos/o/r/git/commits/{COMMIT}?stat=false&verification=false&files=false"
        );
        let web = FakeWeb::default()
            .with(
                &lookup,
                200,
                br#"{"author":{"avatar_url":"/avatars/abc"}}"#.to_vec(),
            )
            .with("https://codeberg.org/avatars/abc", 200, png());
        let gitea = Forge::Gitea {
            base: "https://codeberg.org".to_string(),
            owner: "o".to_string(),
            repository: "r".to_string(),
        };

        assert!(found(Resolver::new(&web).resolve(
            email,
            Some(&gitea),
            Some(COMMIT),
            SystemTime::now()
        )));
        assert_eq!(web.asked().len(), 2);
    }

    #[test]
    fn stops_asking_github_after_a_refusal_or_a_private_repository() {
        let github = Forge::GitHub {
            owner: "o".to_string(),
            repository: "r".to_string(),
        };
        let commits = |email: &str| {
            format!(
                "{GITHUB_API}/repos/o/r/commits?author={}&per_page=1",
                encode(email)
            )
        };
        let now = SystemTime::now();
        let refusing = FakeWeb::default().with(&commits("a@example.com"), 403, Vec::new());
        let resolver = Resolver::new(&refusing);
        assert!(matches!(
            resolver.resolve("a@example.com", Some(&github), None, now),
            Outcome::Unsure(_)
        ));
        assert!(matches!(
            resolver.resolve("b@example.com", Some(&github), None, now),
            Outcome::Unsure(_)
        ));
        assert_eq!(
            refusing.asked(),
            vec![
                commits("a@example.com"),
                gravatar("a@example.com"),
                gravatar("b@example.com")
            ]
        );
        assert!(matches!(
            resolver.resolve(
                "c@example.com",
                Some(&github),
                None,
                now + RATE_LIMIT_PAUSE * 2
            ),
            Outcome::Unsure(_)
        ));
        assert!(refusing.asked().contains(&commits("c@example.com")));

        let private = FakeWeb::default()
            .with(&commits("a@example.com"), 404, Vec::new())
            .with(&gravatar("a@example.com"), 404, Vec::new())
            .with(&gravatar("b@example.com"), 404, Vec::new());
        let resolver = Resolver::new(&private);
        assert!(matches!(
            resolver.resolve("a@example.com", Some(&github), None, now),
            Outcome::Missing
        ));
        assert!(matches!(
            resolver.resolve("b@example.com", Some(&github), None, now),
            Outcome::Missing
        ));
        assert!(!private.asked().contains(&commits("b@example.com")));
    }

    #[test]
    fn reads_the_avatar_of_the_author_of_a_public_github_commit() {
        let email = "octocat@nowhere.com";
        let commits = format!(
            "{GITHUB_API}/repos/octocat/Hello-World/commits?author={}&per_page=1",
            encode(email)
        );
        let web = FakeWeb::default()
            .with(
                &commits,
                200,
                br#"[{"author":{"avatar_url":"https://avatars.githubusercontent.com/u/583231?v=4"}}]"#
                    .to_vec(),
            )
            .with(
                "https://avatars.githubusercontent.com/u/583231?v=4&s=128",
                200,
                png(),
            );
        let web = FakeWeb {
            rate_limit_left: Some(0),
            ..web
        };
        let github = Forge::GitHub {
            owner: "octocat".to_string(),
            repository: "Hello-World".to_string(),
        };
        let resolver = Resolver::new(&web);
        let now = SystemTime::now();

        assert!(found(resolver.resolve(email, Some(&github), None, now)));
        assert!(matches!(
            resolver.resolve("someone@example.com", Some(&github), None, now),
            Outcome::Unsure(_)
        ));
        assert_eq!(web.asked().len(), 3);
        assert_eq!(web.asked()[2], gravatar("someone@example.com"));
    }

    #[test]
    fn a_silent_network_is_not_remembered_as_a_missing_avatar() {
        let web = FakeWeb::default();
        assert!(matches!(
            Resolver::new(&web).resolve("ada@example.com", None, None, SystemTime::now()),
            Outcome::Unsure(RETRY_AFTER_FAILURE)
        ));
        let web = FakeWeb::default().with(&gravatar("ada@example.com"), 404, Vec::new());
        assert!(matches!(
            Resolver::new(&web).resolve("ada@example.com", None, None, SystemTime::now()),
            Outcome::Missing
        ));
    }
}
