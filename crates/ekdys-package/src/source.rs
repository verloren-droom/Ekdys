//! Public coordinates recorded for verified plugin packages.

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
    Https {
        url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        archive_sha256: Option<String>,
    },
}
