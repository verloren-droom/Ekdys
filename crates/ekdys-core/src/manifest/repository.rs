//! Repository homepages and bounded coordinates for the GitHub downloader.

const PREFIX: &str = "https://github.com/";

/// Public download location. Fragment options are parsed locally, never sent to the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repository<'a> {
    pub url: &'a str,
    pub branch: Option<&'a str>,
    pub path: Option<&'a str>,
}

impl<'a> Repository<'a> {
    pub fn parse(value: &'a str) -> Option<Self> {
        let (url, options) = value
            .split_once('#')
            .map_or((value, None), |(url, options)| (url, Some(options)));
        if !valid_repository_url(url) {
            return None;
        }
        let mut source = Self {
            url,
            branch: None,
            path: None,
        };
        if let Some(options) = options {
            for option in options.split('&') {
                let (name, value) = option.split_once('=')?;
                match name {
                    "branch"
                        if source.branch.is_none()
                            && source.path.is_none()
                            && valid_branch(value) =>
                    {
                        source.branch = Some(value)
                    }
                    "path"
                        if source.path.is_none()
                            && !value.is_empty()
                            && GithubSource::valid_directory(value) =>
                    {
                        source.path = Some(value)
                    }
                    _ => return None,
                }
            }
        }
        Some(source)
    }

    pub fn github(self) -> Option<GithubSource> {
        Some(GithubSource {
            github: GithubSource::repository_name(self.url)?.into(),
            branch: self.branch.map(str::to_owned),
            path: self.path.map(str::to_owned),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubSource {
    pub github: String,
    pub branch: Option<String>,
    pub path: Option<String>,
}

impl GithubSource {
    /// A pasted GitHub URL may select a branch or an exact commit for initial installation.
    pub fn from_url(url: &str) -> Option<Self> {
        if url.contains('#') {
            return Repository::parse(url)?.github();
        }
        let mut parts = url.strip_prefix(PREFIX)?.splitn(5, '/');
        let github = format!("{}/{}", parts.next()?, parts.next()?);
        let (branch, path) = match parts.next() {
            None => (None, None),
            Some("tree") => (
                Some(parts.next()?.to_owned()),
                parts.next().map(str::to_owned),
            ),
            Some(_) => return None,
        };
        let source = Self {
            github,
            branch,
            path,
        };
        source.valid_location().then_some(source)
    }

    pub fn repository_name(url: &str) -> Option<&str> {
        let name = url.strip_prefix(PREFIX)?;
        valid_github_name(name).then_some(name)
    }

    pub fn repository_url(&self) -> String {
        format!("{PREFIX}{}", self.github)
    }

    pub fn directory(&self) -> &str {
        self.path.as_deref().unwrap_or_default()
    }

    fn valid_location(&self) -> bool {
        valid_github_name(&self.github)
            && self
                .branch
                .as_deref()
                .is_none_or(|name| valid_branch(name) || self.pinned_commit().is_some())
            && self
                .path
                .as_deref()
                .is_none_or(|path| !path.is_empty() && Self::valid_directory(path))
    }

    pub fn valid_directory(directory: &str) -> bool {
        directory.is_empty()
            || directory.len() <= 256
                && directory
                    .split('/')
                    .enumerate()
                    .all(|(index, name)| index < 8 && segment(name, 64))
    }

    pub fn pinned_commit(&self) -> Option<&str> {
        self.branch
            .as_deref()
            .filter(|name| name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit()))
    }
}

pub(super) fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('-')
        && !name.contains("..")
        && !(name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit()))
        && name
            .split('/')
            .all(|part| segment(part, 64) && !part.ends_with('.') && !part.ends_with(".lock"))
}

pub(super) fn valid_repository_url(url: &str) -> bool {
    let Some((host, path)) = url
        .strip_prefix("https://")
        .and_then(|value| value.split_once('/'))
    else {
        return false;
    };
    if url.len() > 512
        || !host.contains('.')
        || host.len() > 253
        || !host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return false;
    }
    if host == "github.com" {
        return valid_github_name(path);
    }
    !path.ends_with(".git")
        && path
            .split('/')
            .enumerate()
            .all(|(i, part)| i < 8 && segment(part, 100))
}

fn valid_github_name(name: &str) -> bool {
    name.split_once('/').is_some_and(|(owner, repo)| {
        segment(owner, 100) && segment(repo, 100) && !repo.ends_with(".git")
    })
}

fn segment(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && !value.starts_with('.')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
