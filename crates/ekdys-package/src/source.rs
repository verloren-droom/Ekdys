//! Public package coordinates; neither a repository nor a commit grants trust.

use ekdys_core::GithubSource;

/// A public GitHub repository at one full SHA-1 commit and built-package path.
/// Branches, tags, credentials and escapes are deliberately unsupported.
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
    Github(Github),
    GithubTracked(Github),
    GithubArchive {
        source: Github,
        sha256: String,
    },
}

impl Github {
    pub fn commit(&self) -> &str {
        &self.commit
    }

    pub fn repository_root(url: &str) -> Result<&str, &'static str> {
        GithubSource::repository_name(url).ok_or("package_source_invalid")
    }

    pub fn parse_tree(url: &str) -> Result<Self, &'static str> {
        let source = GithubSource::from_url(url).ok_or("package_source_invalid")?;
        Self::parse(
            &source.repository_url(),
            source.pinned_commit().ok_or("package_source_invalid")?,
            source.directory(),
        )
    }

    pub fn parse(repository: &str, commit: &str, directory: &str) -> Result<Self, &'static str> {
        let path = Self::repository_root(repository)?;
        if ekdys_core::encoding::parse_hex::<20>(commit).is_none()
            || !GithubSource::valid_directory(directory)
        {
            return Err("package_source_invalid");
        }
        Ok(Self {
            repository: path.into(),
            commit: commit.into(),
            directory: directory.into(),
        })
    }

    /// Exact HTTPS origin; callers must verify its certificate and server name.
    pub fn host(&self) -> &'static str {
        "raw.githubusercontent.com"
    }

    /// Fixed package files only, all at the same commit.
    pub fn path(&self, file: &str) -> Result<String, &'static str> {
        if !matches!(
            file,
            crate::PLUGIN_MANIFEST_FILE | ekdys_core::PLUGIN_RESOURCES_FILE
        ) && ekdys_core::PluginEntry::from_filename(file).is_none()
        {
            return Err("package_source_invalid");
        }
        Ok(self.file_path(file))
    }

    /// Built artifact at this exact commit/directory, never a repository tarball.
    pub fn archive_path(&self) -> String {
        self.file_path("ekdys-plugin.tar.gz")
    }

    fn file_path(&self, file: &str) -> String {
        format!(
            "/{}/{}/{}{}{}",
            self.repository,
            self.commit,
            self.directory,
            if self.directory.is_empty() { "" } else { "/" },
            file
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fixed_public_coordinates_produce_two_bounded_file_targets() {
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let normal = Github::parse("https://github.com/ekdys/plugin", commit, "dist/app").unwrap();
        assert_eq!(
            Github::parse_tree(&format!(
                "https://github.com/ekdys/plugin/tree/{commit}/dist/app"
            )),
            Ok(normal.clone()),
        );
        for url in [
            "https://github.com/ekdys/plugin",
            "https://github.com/ekdys/plugin/tree/main/dist/app",
            "https://github.com.example/ekdys/plugin/tree/0123456789abcdef0123456789abcdef01234567",
            "https://github.com/ekdys/plugin/tree/0123456789abcdef0123456789abcdef01234567/../app",
        ] {
            assert!(Github::parse_tree(url).is_err());
        }
        assert_eq!(normal.host(), "raw.githubusercontent.com");
        assert_eq!(
            normal.path("plugin.js").unwrap(),
            format!("/ekdys/plugin/{commit}/dist/app/plugin.js")
        );
        assert_eq!(
            normal.archive_path(),
            format!("/ekdys/plugin/{commit}/dist/app/ekdys-plugin.tar.gz")
        );
        for path in [
            "https://github.com/x/y/",
            "https://user@github.com/x/y",
            "http://github.com/x/y",
            "https://github.com/x/y.git",
            "https://github.com/x/y?token=x",
            "https://github.com/x/../y",
        ] {
            assert!(Github::parse(path, commit, "").is_err());
        }
        for path in ["../x", "a/../b", "a//b", "/a", "a/", "a%2fb", "a\\b"] {
            assert!(Github::parse("https://github.com/x/y", commit, path).is_err());
        }
        assert!(Github::parse("https://github.com/x/y", "main", "").is_err());
        assert!(normal.path("../plugin.js").is_err());
        let root = Github::parse("https://github.com/x/y", commit, "").unwrap();
        assert_eq!(
            root.path("plugin.json").unwrap(),
            format!("/x/y/{commit}/plugin.json")
        );
        assert_eq!(
            root.archive_path(),
            format!("/x/y/{commit}/ekdys-plugin.tar.gz")
        );
        assert!(Github::parse("https://github.com/x/y", commit, "a/b/c/d/e/f/g/h").is_ok());
        assert!(Github::parse("https://github.com/x/y", commit, "a/b/c/d/e/f/g/h/i").is_err());
        assert!(
            Github::parse(
                &format!("https://github.com/{}/y", "x".repeat(100)),
                commit,
                &"a".repeat(64)
            )
            .is_ok()
        );
        assert!(
            Github::parse(
                &format!("https://github.com/{}/y", "x".repeat(101)),
                commit,
                ""
            )
            .is_err()
        );
        assert!(Github::parse("https://github.com/x/y", commit, &"a".repeat(65)).is_err());
    }
}
