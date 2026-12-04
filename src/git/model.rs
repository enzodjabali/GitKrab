use std::collections::HashSet;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: Arc<str>,
    pub parents: Box<[Arc<str>]>,
    pub author_name: Arc<str>,
    pub author_email: Arc<str>,
    pub author_time: i64,
    pub committer_name: Arc<str>,
    pub committer_email: Arc<str>,
    pub commit_time: i64,
    pub summary: Box<str>,
    pub body: Box<str>,
}

impl Commit {
    pub fn short_id(&self) -> &str {
        short_id(&self.id)
    }

    pub fn is_merge(&self) -> bool {
        self.parents.len() > 1
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SharedStrings {
    identities: HashSet<Arc<str>>,
    awaited_ids: HashSet<Arc<str>>,
}

impl SharedStrings {
    pub fn identity(&mut self, value: &str) -> Arc<str> {
        shared(&mut self.identities, value)
    }

    pub fn parent_id(&mut self, id: &str) -> Arc<str> {
        shared(&mut self.awaited_ids, id)
    }

    pub fn commit_id(&mut self, id: &str) -> Arc<str> {
        self.awaited_ids.take(id).unwrap_or_else(|| Arc::from(id))
    }

    pub fn await_again(&mut self, id: Arc<str>) {
        self.awaited_ids.insert(id);
    }
}

fn shared(values: &mut HashSet<Arc<str>>, value: &str) -> Arc<str> {
    if let Some(shared) = values.get(value) {
        return shared.clone();
    }
    let shared: Arc<str> = Arc::from(value);
    values.insert(shared.clone());
    shared
}

pub fn short_id(id: &str) -> &str {
    const SHORT_ID_LENGTH: usize = 7;
    id.get(..SHORT_ID_LENGTH).unwrap_or(id)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Head {
    Branch(String),
    Detached(String),
    Unborn(String),
}

impl Head {
    pub fn branch_name(&self) -> Option<&str> {
        match self {
            Head::Branch(name) | Head::Unborn(name) => Some(name),
            Head::Detached(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub target: String,
    pub upstream: Option<String>,
    pub upstream_gone: bool,
    pub ahead: usize,
    pub behind: usize,
    pub is_head: bool,
}

impl Branch {
    pub fn reference(&self) -> String {
        format!("refs/heads/{}", self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteBranch {
    pub remote: String,
    pub name: String,
    pub target: String,
}

impl RemoteBranch {
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.remote, self.name)
    }

    pub fn reference(&self) -> String {
        format!("refs/remotes/{}/{}", self.remote, self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub target: String,
    pub annotated: bool,
}

impl Tag {
    pub fn reference(&self) -> String {
        format!("refs/tags/{}", self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    pub index: usize,
    pub id: String,
    pub parents: Vec<String>,
    pub message: String,
    pub time: i64,
}

impl Stash {
    pub fn reference(&self) -> String {
        format!("stash@{{{}}}", self.index)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct References {
    pub branches: Vec<Branch>,
    pub remote_branches: Vec<RemoteBranch>,
    pub tags: Vec<Tag>,
    pub replacements: Vec<Replacement>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replacement {
    pub original: String,
    pub replacement: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Conflicted,
}

impl ChangeKind {
    pub fn from_status_letter(letter: char) -> Option<Self> {
        match letter {
            'A' => Some(ChangeKind::Added),
            'M' => Some(ChangeKind::Modified),
            'D' => Some(ChangeKind::Deleted),
            'R' => Some(ChangeKind::Renamed),
            'C' => Some(ChangeKind::Copied),
            'T' => Some(ChangeKind::TypeChanged),
            'U' => Some(ChangeKind::Conflicted),
            '?' => Some(ChangeKind::Untracked),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            ChangeKind::Added => "added",
            ChangeKind::Modified => "modified",
            ChangeKind::Deleted => "deleted",
            ChangeKind::Renamed => "renamed",
            ChangeKind::Copied => "copied",
            ChangeKind::TypeChanged => "type changed",
            ChangeKind::Untracked => "untracked",
            ChangeKind::Conflicted => "conflicted",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub old_path: Option<String>,
    pub kind: ChangeKind,
}

impl FileChange {
    pub fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    pub fn directory(&self) -> &str {
        match self.path.rfind('/') {
            Some(index) => &self.path[..=index],
            None => "",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkingStatus {
    pub staged: Vec<FileChange>,
    pub unstaged: Vec<FileChange>,
    pub conflicted: Vec<FileChange>,
}

impl WorkingStatus {
    pub fn is_clean(&self) -> bool {
        self.staged.is_empty() && self.unstaged.is_empty() && self.conflicted.is_empty()
    }

    pub fn change_count(&self) -> usize {
        self.staged.len() + self.unstaged.len() + self.conflicted.len()
    }
}
