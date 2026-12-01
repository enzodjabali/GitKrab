use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::avatars::remote::{Forge, email_hash, hex, normalized_email};

const FOUND_LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MISSING_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
const FOUND_EXTENSION: &str = "png";
const MISSING_EXTENSION: &str = "missing";

#[derive(Debug, PartialEq, Eq)]
pub enum Cached {
    Found(Vec<u8>),
    Missing,
}

#[derive(Clone)]
pub struct DiskCache {
    directory: PathBuf,
}

impl DiskCache {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    pub fn read(&self, email: &str, forge: Option<&Forge>, now: SystemTime) -> Option<Cached> {
        let found = self.found_path(email);
        if is_fresh(&found, FOUND_LIFETIME, now)
            && let Ok(png) = std::fs::read(&found)
        {
            return Some(Cached::Found(png));
        }
        is_fresh(&self.missing_path(email, forge), MISSING_LIFETIME, now).then_some(Cached::Missing)
    }

    pub fn keep_found(&self, email: &str, png: &[u8]) {
        let path = self.found_path(email);
        let temporary = path.with_extension("tmp");
        let written = std::fs::create_dir_all(&self.directory)
            .and_then(|_| std::fs::write(&temporary, png))
            .and_then(|_| std::fs::rename(&temporary, &path));
        if written.is_err() {
            std::fs::remove_file(&temporary).ok();
        }
    }

    pub fn keep_missing(&self, email: &str, forge: Option<&Forge>) {
        std::fs::create_dir_all(&self.directory)
            .and_then(|_| std::fs::write(self.missing_path(email, forge), []))
            .ok();
    }

    pub fn prune(&self, now: SystemTime) {
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            let lifetime = match path.extension().and_then(|extension| extension.to_str()) {
                Some(FOUND_EXTENSION) => FOUND_LIFETIME,
                Some(MISSING_EXTENSION) => MISSING_LIFETIME,
                _ => continue,
            };
            if !is_fresh(&path, lifetime, now) {
                std::fs::remove_file(path).ok();
            }
        }
    }

    fn found_path(&self, email: &str) -> PathBuf {
        self.directory
            .join(format!("{}.{FOUND_EXTENSION}", email_hash(email)))
    }

    fn missing_path(&self, email: &str, forge: Option<&Forge>) -> PathBuf {
        let context = forge.map(Forge::describe).unwrap_or_default();
        let key = hex(&Sha256::digest(
            format!("{}\n{context}", normalized_email(email)).as_bytes(),
        ));
        self.directory.join(format!("{key}.{MISSING_EXTENSION}"))
    }
}

fn is_fresh(path: &PathBuf, lifetime: Duration, now: SystemTime) -> bool {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .is_ok_and(|modified| {
            now.duration_since(modified)
                .map_or(true, |age| age < lifetime)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(name: &str) -> DiskCache {
        let directory = std::env::temp_dir().join(format!(
            "gitrsui-avatar-cache-{name}-{}",
            std::process::id()
        ));
        std::fs::remove_dir_all(&directory).ok();
        DiskCache::new(directory)
    }

    #[test]
    fn keeps_found_images_for_about_a_week() {
        let cache = cache("found");
        let now = SystemTime::now();
        cache.keep_found("Ada@Example.com", b"png");

        assert_eq!(
            cache.read("ada@example.com ", None, now),
            Some(Cached::Found(b"png".to_vec()))
        );
        assert_eq!(
            cache.read(
                "ada@example.com",
                None,
                now + Duration::from_secs(6 * 24 * 3600)
            ),
            Some(Cached::Found(b"png".to_vec()))
        );
        assert_eq!(
            cache.read(
                "ada@example.com",
                None,
                now + Duration::from_secs(8 * 24 * 3600)
            ),
            None
        );
        assert_eq!(cache.read("bob@example.com", None, now), None);

        cache.keep_missing("bob@example.com", None);
        cache.prune(now + Duration::from_secs(2 * 24 * 3600));
        assert!(cache.found_path("ada@example.com").exists());
        assert!(!cache.missing_path("bob@example.com", None).exists());
        cache.prune(now + Duration::from_secs(8 * 24 * 3600));
        assert!(!cache.found_path("ada@example.com").exists());
        std::fs::remove_dir_all(&cache.directory).unwrap();
    }

    #[test]
    fn remembers_a_missing_avatar_for_about_a_day_and_per_forge() {
        let cache = cache("missing");
        let now = SystemTime::now();
        let gitlab = Forge::GitLab {
            base: "https://gitlab.com".to_string(),
        };
        cache.keep_missing("ada@example.com", Some(&gitlab));

        assert_eq!(
            cache.read("ada@example.com", Some(&gitlab), now),
            Some(Cached::Missing)
        );
        assert_eq!(cache.read("ada@example.com", None, now), None);
        assert_eq!(
            cache.read(
                "ada@example.com",
                Some(&gitlab),
                now + Duration::from_secs(25 * 3600)
            ),
            None
        );

        cache.keep_found("ada@example.com", b"png");
        assert_eq!(
            cache.read("ada@example.com", Some(&gitlab), now),
            Some(Cached::Found(b"png".to_vec()))
        );
        std::fs::remove_dir_all(&cache.directory).unwrap();
    }

    #[test]
    fn names_files_by_hash_only() {
        let cache = cache("names");
        let found = cache.found_path("ada@example.com");
        let missing = cache.missing_path("ada@example.com", None);
        for path in [found, missing] {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            assert!(!name.contains("ada"), "{name}");
            assert_eq!(name.split('.').next().unwrap().len(), 64);
        }
    }
}
