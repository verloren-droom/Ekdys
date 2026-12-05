//! The mechanical publisher is available in the default Unix build. Its input
//! contains only the wrapper; no database, storage root or new grant is needed.

use super::*;
use ekdys_server::bootstrap::snapshot::{StartupCredentials, StartupCredentialsPlan};
use zeroize::Zeroizing;

const SOURCE_ROOT: [u8; 32] = [101; 32];
const TARGET_ROOT: [u8; 32] = [102; 32];

struct Publication {
    fixture: StartupCredentialsFixture,
    candidate: PathBuf,
    old_hash: String,
    new_hash: String,
}

impl Publication {
    fn new() -> Self {
        let fixture = StartupCredentialsFixture::new();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(fixture.startup.0.join("selected-custody"))
            .unwrap();
        let candidate = fixture.startup.0.join("selected-custody/startup.enc");
        let store = |path: &Path, pin: &[u8; 32], root| {
            StartupCredentialsPlan::from_hex(
                fixture.startup.trusted_key(),
                fixture.startup.configuration_hash(),
                &hex(&STATE_ID),
                &fixture.state_hash,
                &hex(&DEPLOYMENT),
            )
            .unwrap()
            .with_storage_reference(&hex(pin))
            .unwrap()
            .store(
                path,
                &ekdys_server::authorization::sealed::AuthorizationKey::new(Zeroizing::new(
                    WRAPPING_KEY,
                )),
                Zeroizing::new(DATA_KEY),
                Some(Zeroizing::new(root)),
            )
            .unwrap()
        };
        let old_hash = store(&fixture.credentials, &[103; 32], SOURCE_ROOT);
        let new_hash = store(&candidate, &[104; 32], TARGET_ROOT);
        Self {
            fixture,
            candidate,
            old_hash,
            new_hash,
        }
    }

    fn arguments(&self) -> Vec<OsString> {
        vec![
            "--publish-startup-storage".into(),
            self.fixture.credentials.as_os_str().to_owned(),
            self.old_hash.clone().into(),
            self.candidate.as_os_str().to_owned(),
            self.new_hash.clone().into(),
            hex(&DEPLOYMENT).into(),
            self.fixture.state.as_os_str().to_owned(),
            self.fixture
                .startup
                .0
                .join("credentials.json")
                .into_os_string(),
            self.fixture.startup.checkpoint_path().into_os_string(),
        ]
    }

    fn run(
        &self,
        arguments: &[OsString],
        input: Option<&[u8]>,
        close: bool,
        stdout: OutputMode,
    ) -> Output {
        let (output, _) = self.fixture.run(arguments, input, close, stdout);
        for bytes in [&output.stdout, &output.stderr] {
            for key in [WRAPPING_KEY, DATA_KEY, SOURCE_ROOT, TARGET_ROOT] {
                let raw = Zeroizing::new(key);
                let encoded = Zeroizing::new(hex(raw.as_slice()));
                let uppercase = Zeroizing::new(encoded.to_ascii_uppercase());
                for secret in [raw.as_slice(), encoded.as_bytes(), uppercase.as_bytes()] {
                    assert!(
                        !bytes.windows(secret.len()).any(|value| value == secret),
                        "storage_publication_secret_disclosed"
                    );
                }
            }
        }
        output
    }

    fn refuse(&self, arguments: &[OsString], input: Option<&[u8]>, close: bool, error: &str) {
        let paths = [
            self.fixture.credentials.clone(),
            self.candidate.clone(),
            self.fixture.state.clone(),
            self.fixture.startup.0.join("credentials.json"),
            self.fixture.startup.checkpoint_path(),
        ];
        let identities: Vec<_> = paths.iter().map(|path| file_identity(path)).collect();
        let output = self.run(arguments, input, close, OutputMode::Capture);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, format!("{error}\n").as_bytes());
        for (path, expected) in paths.iter().zip(identities) {
            assert_eq!(file_identity(path), expected);
        }
    }
}

#[test]
fn storage_publication_cli_requires_exact_wrapper_input_and_confirms_a_lost_receipt_without_rewriting()
 {
    let publication = Publication::new();
    let arguments = publication.arguments();
    for count in [arguments.len() - 1, arguments.len() + 1] {
        let mut malformed = arguments.clone();
        malformed.push("extra".into());
        malformed.truncate(count);
        let output = publication.run(&malformed, Some(&[]), false, OutputMode::Capture);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(output.stderr.starts_with(b"usage: ekdys-server "));
        assert!(output.stderr.len() <= 1024);
    }
    for (index, value, error) in [
        (2, "invalid".to_owned(), "invalid_startup_credentials_hash"),
        (4, "invalid".to_owned(), "invalid_startup_credentials_hash"),
        (5, hex(&[0; 16]), "invalid_startup_credentials_deployment"),
    ] {
        let mut malformed = arguments.clone();
        malformed[index] = value.into();
        publication.refuse(&malformed, Some(&[]), false, error);
    }
    for length in [0, 31] {
        publication.refuse(
            &arguments,
            Some(&WRAPPING_KEY[..length]),
            true,
            "invalid_startup_provider_response",
        );
    }
    let mut excess = Zeroizing::new(Vec::from(WRAPPING_KEY));
    excess.push(0);
    publication.refuse(
        &arguments,
        Some(&excess),
        false,
        "invalid_startup_provider_response",
    );
    publication.refuse(&arguments, None, true, "startup_provider_requires_pipe");
    let mut wrong = Zeroizing::new(WRAPPING_KEY);
    wrong[0] ^= 1;
    publication.refuse(
        &arguments,
        Some(wrong.as_slice()),
        true,
        "startup_credentials_integrity",
    );

    let state = file_identity(&publication.fixture.state);
    let candidate = file_identity(&publication.candidate);
    let lost = publication.run(
        &arguments,
        Some(&WRAPPING_KEY),
        true,
        OutputMode::Disconnected,
    );
    assert_eq!(lost.status.code(), Some(1));
    assert!(lost.stdout.is_empty());
    assert_eq!(lost.stderr, b"startup_credentials_unknown\n");
    let installed = file_identity(&publication.fixture.credentials);
    assert_eq!(installed.0, candidate.0);
    assert_eq!(installed.4 & 0o777, 0o600);
    assert_eq!(installed.5, 1);
    let confirmed = publication.run(&arguments, Some(&WRAPPING_KEY), true, OutputMode::Capture);
    assert_eq!(confirmed.status.code(), Some(0));
    assert!(confirmed.stderr.is_empty());
    assert_eq!(
        confirmed.stdout,
        format!("startup_storage_published {}\n", publication.new_hash).as_bytes()
    );
    assert_eq!(file_identity(&publication.fixture.credentials), installed);
    assert_eq!(file_identity(&publication.candidate), candidate);
    assert_eq!(file_identity(&publication.fixture.state), state);
    let key =
        ekdys_server::authorization::sealed::AuthorizationKey::new(Zeroizing::new(WRAPPING_KEY));
    assert_eq!(
        StartupCredentials::load(
            &publication.fixture.credentials,
            &publication.old_hash,
            &hex(&DEPLOYMENT),
            &key
        )
        .err(),
        Some("startup_credentials_mismatch")
    );
    assert_eq!(
        StartupCredentials::load(
            &publication.fixture.credentials,
            &publication.new_hash,
            &hex(&DEPLOYMENT),
            &key
        )
        .unwrap()
        .into_parts()
        .4
        .unwrap()
        .reference_hash(),
        hex(&[104; 32])
    );
}
