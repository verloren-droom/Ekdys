//! Public coordinates recorded for verified plugin packages.

/// Previously recorded branch coordinates. The original receipt remains readable
/// so an installed package can migrate to a release without losing its identity.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Github {
    repository: String,
    commit: String,
    directory: String,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "coordinate", rename_all = "snake_case")]
pub enum Origin {
    Local,
    Archive {
        sha256: String,
    },
    SignedArchive {
        sha256: String,
        release_sha256: String,
        sequence: u64,
    },
    GithubRelease {
        repository: String,
        tag: String,
        sha256: String,
    },
    Github(Github),
    GithubTracked(Github),
    GithubArchive {
        source: Github,
        sha256: String,
    },
}
