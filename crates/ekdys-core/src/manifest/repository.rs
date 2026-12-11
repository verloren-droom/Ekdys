//! Repository homepages and plugin release identifiers.

const PREFIX: &str = "https://github.com/";

/// Public repository with an optional plugin release identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repository<'a> {
    pub url: &'a str,
    pub release: Option<&'a str>,
}

impl<'a> Repository<'a> {
    pub fn parse(value: &'a str) -> Option<Self> {
        let (url, release) = match value.split_once('#') {
            Some((url, fragment)) => {
                let slug = fragment.strip_prefix("release=")?;
                (url, Some(slug))
            }
            None => (value, None),
        };
        (valid_repository_url(url) && release.is_none_or(Self::valid_release_slug))
            .then_some(Self { url, release })
    }

    pub fn github_name(self) -> Option<&'a str> {
        Self::github_repository_name(self.url)
    }

    pub fn github_repository_name(url: &str) -> Option<&str> {
        let name = url.strip_prefix(PREFIX)?;
        valid_github_name(name).then_some(name)
    }

    pub fn valid_release_slug(value: &str) -> bool {
        value.len() <= 80
            && value.split('-').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
    }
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
