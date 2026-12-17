use super::*;

struct Selection {
    fixture: ProtectedFixture,
    source: ProtectedSnapshot,
    target: CopyTarget,
    destination: PathBuf,
}

impl Selection {
    fn new() -> Self {
        let fixture = ProtectedFixture::new();
        let target = CopyTarget::new(&fixture.storage);
        let source = fixture.seal(
            "protected/startup.enc",
            Some((&fixture.storage.reference_hash, &fixture.storage.root)),
        );
        let destination = fixture
            .storage
            .startup
            .0
            .join("target-protected/startup.enc");
        Self {
            fixture,
            source,
            target,
            destination,
        }
    }

    fn arguments(&self) -> Vec<OsString> {
        self.fixture
            .update_storage_arguments(&self.source, &self.destination, &self.target)
    }

    fn input(&self) -> Zeroizing<[u8; 64]> {
        self.fixture.storage_update_input(&self.target.root)
    }

    fn run(
        &self,
        arguments: &[OsString],
        input: Option<&[u8]>,
        close: bool,
        stdout: OutputMode,
    ) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command.args(arguments);
        let output = self.fixture.run_cli_input(command, input, close, stdout);
        for bytes in [&output.stdout, &output.stderr] {
            self.fixture.assert_no_secrets(bytes, &self.target);
        }
        output
    }

    fn identities(&self) -> Vec<(PathBuf, Identity)> {
        [
            self.fixture.storage.startup.0.join("credentials.json"),
            self.fixture.storage.startup.checkpoint_path(),
            self.fixture.state.clone(),
            self.source.path.clone(),
            self.fixture.storage.reference(),
            self.fixture.storage.database(),
            self.target.reference.clone(),
        ]
        .into_iter()
        .map(|path| {
            let before = identity(&path);
            (path, before)
        })
        .collect()
    }

    fn assert_identities(&self, before: &[(PathBuf, Identity)]) {
        for (path, expected) in before {
            assert_eq!(&identity(path), expected);
        }
        assert!(!self.target.database.exists());
    }

    fn refuse(&self, arguments: &[OsString], input: Option<&[u8]>, close: bool, error: &str) {
        let before = self.identities();
        let destination = Path::new(&arguments[4]);
        let retained = destination.exists().then(|| identity(destination));
        let selected = self
            .destination
            .exists()
            .then(|| identity(&self.destination));
        let output = self.run(arguments, input, close, OutputMode::Capture);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, format!("{error}\n").as_bytes());
        self.assert_identities(&before);
        assert_eq!(
            destination.exists().then(|| identity(destination)),
            retained
        );
        assert_eq!(
            self.destination
                .exists()
                .then(|| identity(&self.destination)),
            selected
        );
    }

    fn confirm(&self, arguments: &[OsString]) -> ProtectedSnapshot {
        let output = self.run(
            arguments,
            Some(self.input().as_ref()),
            true,
            OutputMode::Capture,
        );
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        let selected = identity(&self.destination);
        assert_eq!(selected.bytes, 608);
        assert_eq!(selected.mode & 0o777, 0o600);
        assert_eq!(selected.links, 1);
        assert_eq!(
            output.stdout,
            format!("startup_storage_updated {}\n", selected.sha256).as_bytes()
        );
        ProtectedSnapshot {
            path: self.destination.clone(),
            hash: selected.sha256,
        }
    }
}

#[test]
fn storage_selection_checks_exact_input_and_key_roles_before_saving_an_authenticated_choice() {
    let selection = Selection::new();
    let arguments = selection.arguments();
    let input = selection.input();
    let mut missing = arguments.clone();
    missing.pop();
    missing[2] = "invalid".into();
    let mut surplus = arguments.clone();
    surplus.push("extra".into());
    for malformed in [missing, surplus] {
        let output = selection.run(&malformed, Some(&[]), false, OutputMode::Capture);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(output.stderr.starts_with(b"usage: ekdys-server "));
        assert!(output.stderr.len() <= 1024);
        assert!(!selection.destination.exists());
    }
    for (index, value, error) in [
        (2, "invalid".to_owned(), "invalid_startup_credentials_hash"),
        (3, hex(&[0; 16]), "invalid_startup_credentials_deployment"),
        (7, "invalid".to_owned(), "invalid_storage_reference_hash"),
        (7, "0".repeat(64), "invalid_storage_reference_hash"),
        (8, "not a plugin".to_owned(), "invalid_storage_reference"),
    ] {
        let mut malformed = arguments.clone();
        malformed[index] = value.into();
        selection.refuse(&malformed, Some(&[]), false, error);
    }
    for length in [0, 31, 32, 63] {
        selection.refuse(
            &arguments,
            Some(&input[..length]),
            true,
            if length < 32 {
                "invalid_startup_provider_response"
            } else {
                "invalid_authorization_key"
            },
        );
    }
    let mut extra = Zeroizing::new(input.to_vec());
    extra.push(0);
    selection.refuse(&arguments, Some(&extra), false, "invalid_authorization_key");
    selection.refuse(&arguments, None, true, "startup_provider_requires_pipe");
    for (root, error) in [
        (
            Zeroizing::new([0; 32]),
            "invalid_startup_credentials_storage",
        ),
        (
            Zeroizing::new(*selection.fixture.wrapping_key),
            "startup_credentials_key_reuse",
        ),
        (
            Zeroizing::new(*selection.fixture.authorization_key),
            "startup_credentials_key_reuse",
        ),
    ] {
        let input = selection.fixture.storage_update_input(&root);
        selection.refuse(&arguments, Some(input.as_ref()), true, error);
    }
    let mut incorrect = Zeroizing::new(input.to_vec());
    incorrect[0] ^= 1;
    selection.refuse(
        &arguments,
        Some(&incorrect),
        true,
        "startup_credentials_integrity",
    );
    incorrect.copy_from_slice(input.as_ref());
    incorrect[32] ^= 1;
    selection.refuse(&arguments, Some(&incorrect), true, "storage_key_integrity");
    for (index, value, error) in [
        (2, "b".repeat(64), "startup_credentials_mismatch"),
        (3, hex(&[0x53; 16]), "startup_credentials_integrity"),
        (7, "b".repeat(64), "storage_reference_mismatch"),
        (8, "dev.ekdys.other".to_owned(), "storage_key_integrity"),
    ] {
        let mut wrong = arguments.clone();
        wrong[index] = value.into();
        selection.refuse(&wrong, Some(input.as_ref()), true, error);
    }
    for (name, storage, error) in [
        ("absent.enc", None, "startup_credentials_storage_required"),
        (
            "wrong-source-pin.enc",
            Some((
                &selection.target.reference_hash[..],
                &*selection.fixture.storage.root,
            )),
            "storage_reference_mismatch",
        ),
        (
            "wrong-source-root.enc",
            Some((
                &selection.fixture.storage.reference_hash[..],
                &*selection.target.root,
            )),
            "storage_key_integrity",
        ),
    ] {
        let source = selection
            .fixture
            .seal(&format!("protected/{name}"), storage);
        let wrong = selection.fixture.update_storage_arguments(
            &source,
            &selection.destination,
            &selection.target,
        );
        let before = identity(&source.path);
        selection.refuse(&wrong, Some(input.as_ref()), true, error);
        assert_eq!(identity(&source.path), before);
    }

    // Both database directory leases are held. Selecting authenticated
    // references must neither create/open a Store nor certify a prior copy.
    let source_directory =
        fs::File::open(selection.fixture.storage.database().parent().unwrap()).unwrap();
    let target_directory = fs::File::open(selection.target.database.parent().unwrap()).unwrap();
    source_directory.lock().unwrap();
    target_directory.lock().unwrap();
    let before = selection.identities();
    let selected = selection.confirm(&arguments);
    selection.assert_identities(&before);
    drop(target_directory);
    drop(source_directory);
    let wrapping_key = AuthorizationKey::new(Zeroizing::new(*selection.fixture.wrapping_key));
    let (_, id, state_hash, _, unlock) = StartupCredentials::load(
        &selected.path,
        &selected.hash,
        &hex(&STORAGE_DEPLOYMENT),
        &wrapping_key,
    )
    .unwrap()
    .into_parts();
    assert_eq!(id, STORAGE_STATE_ID);
    assert_eq!(state_hash, selection.fixture.state_hash);
    let unlock = unlock.unwrap();
    assert_eq!(unlock.reference_hash(), selection.target.reference_hash);
    let reference = StorageReference::load(
        &selection.target.reference,
        &selection.target.reference_hash,
        &selection.fixture.storage.manifest.name,
    )
    .unwrap();
    drop(
        reference
            .unseal_credentials(&unlock, &wrapping_key)
            .unwrap(),
    );
    assert!(!selection.target.database.exists());
}

#[test]
fn storage_selection_preserves_owner_boundaries_and_confirms_unknown_output_without_rewriting() {
    let selection = Selection::new();
    let arguments = selection.arguments();
    let input = selection.input();
    for (path, error) in [
        (
            selection.source.path.parent().unwrap().to_path_buf(),
            "startup_credentials_busy",
        ),
        (
            selection.destination.parent().unwrap().to_path_buf(),
            "startup_credentials_busy",
        ),
        (
            selection
                .fixture
                .storage
                .reference()
                .parent()
                .unwrap()
                .to_path_buf(),
            "storage_reference_busy",
        ),
        (
            selection.target.reference.parent().unwrap().to_path_buf(),
            "storage_reference_busy",
        ),
    ] {
        let directory = fs::File::open(path).unwrap();
        directory.lock().unwrap();
        selection.refuse(&arguments, Some(input.as_ref()), true, error);
        drop(directory);
    }
    for (index, path, error) in [
        (
            4,
            selection.source.path.parent().unwrap().join("other.enc"),
            "startup_credentials_invalid_target",
        ),
        (
            5,
            selection
                .source
                .path
                .parent()
                .unwrap()
                .join("reference.json"),
            "startup_credentials_invalid_target",
        ),
        (
            6,
            selection
                .destination
                .parent()
                .unwrap()
                .join("reference.json"),
            "startup_credentials_invalid_target",
        ),
        (
            6,
            selection
                .fixture
                .storage
                .reference()
                .parent()
                .unwrap()
                .join("other.json"),
            "storage_reference_invalid_target",
        ),
        (
            6,
            selection
                .fixture
                .storage
                .database()
                .parent()
                .unwrap()
                .join("reference.json"),
            "storage_reference_invalid_target",
        ),
        (
            4,
            selection
                .fixture
                .storage
                .database()
                .parent()
                .unwrap()
                .join("other.enc"),
            "storage_reference_invalid_target",
        ),
    ] {
        let mut aliased = arguments.clone();
        aliased[index] = path.into_os_string();
        selection.refuse(&aliased, Some(input.as_ref()), true, error);
    }
    let original = fs::read(&selection.target.reference).unwrap();
    let mut different: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let context = Context::new(
        STORE_ID,
        &selection.fixture.storage.manifest.name,
        "subject:other-selection",
        selection.fixture.storage.context.limits(),
    )
    .unwrap();
    let sealed = SealedKey::generate(Zeroizing::new(*selection.target.root), &context, 1).unwrap();
    different["namespace"] = context.namespace().into();
    different["sealedKey"] = hex(sealed.as_bytes()).into();
    let different = different.to_string();
    fs::write(&selection.target.reference, different.as_bytes()).unwrap();
    let mut different_context = arguments.clone();
    different_context[7] = configuration_hash(&different).into();
    selection.refuse(
        &different_context,
        Some(input.as_ref()),
        true,
        "storage_key_context_failed",
    );
    fs::write(&selection.target.reference, &original).unwrap();

    let before = selection.identities();
    let unknown = selection.run(
        &arguments,
        Some(input.as_ref()),
        true,
        OutputMode::Disconnected,
    );
    assert_eq!(unknown.status.code(), Some(1));
    assert!(unknown.stdout.is_empty());
    assert_eq!(unknown.stderr, b"startup_credentials_unknown\n");
    let retained = identity(&selection.destination);
    let selected = selection.confirm(&arguments);
    assert_eq!(selected.hash, retained.sha256);
    assert_eq!(identity(&selection.destination), retained);
    selection.assert_identities(&before);
    // Confirmation must reauthenticate both selected references and roots,
    // even when the destination already contains the expected payload.
    let mut wrong_root = Zeroizing::new(input.to_vec());
    wrong_root[32] ^= 1;
    selection.refuse(&arguments, Some(&wrong_root), true, "storage_key_integrity");
    let mut third = original;
    third.push(b' ');
    let alternative = selection
        .fixture
        .storage
        .startup
        .0
        .join("copy-custody/alternative.json");
    selection
        .fixture
        .storage
        .startup
        .write("copy-custody/alternative.json", &third, 0o600);
    let alternative_before = identity(&alternative);
    let mut third_choice = arguments.clone();
    third_choice[6] = alternative.clone().into_os_string();
    third_choice[7] = hex(digest(&SHA256, &third).as_ref()).into();
    selection.refuse(
        &third_choice,
        Some(input.as_ref()),
        true,
        "startup_credentials_exists",
    );
    assert_eq!(identity(&alternative), alternative_before);
    assert_eq!(identity(&selection.destination), retained);
    selection.confirm(&arguments);
    assert_eq!(identity(&selection.destination), retained);
}
