//! Explicit encrypted archive before replacing the original policy segment.
use super::*;
use crate::accounts::AdministratorSession;

const DOMAIN: &[u8] = b"Ekdys shared media history\0\x01";
const HEADER: usize = 176;
const PLAIN: usize = HEADER + permissions::CAPACITY * permissions::ROW;
const ENVELOPE: usize = PLAIN + 48;
pub(crate) const CIPHERTEXT_CHARS: usize = ENVELOPE * 2;

pub struct PreparedMediaArchive<'a, 'c> {
    administrator: &'a mut AdministratorSession,
    owner: &'a mut UserDirectory,
    control: &'c MailControl<'c>,
    archive: Target,
    source: File,
    path: PathBuf,
    hash: [u8; 32],
    millis: u64,
    ciphertext: String,
    candidate: DirectorySelection,
}

fn close<T>(target: Target, result: Result<T, &'static str>) -> Result<T, &'static str> {
    match (result, target.release()) {
        (result, Ok(())) => result,
        (Err(error), Err(_)) if error.contains("unknown") => {
            Err("user_media_archive_unknown_cleanup_failed")
        }
        (_, Err(_)) => Err("user_media_archive_cleanup_failed"),
    }
}

fn current(
    target: &Target,
    source: &File,
    path: &Path,
    hash: &[u8; 32],
) -> Result<(), &'static str> {
    check_record(target, source, path, hash, Role::MediaArchive, &|| Ok(())).map_err(|e| {
        if e == "account_source_changed" {
            "user_media_archive_source_changed"
        } else {
            e
        }
    })
}

fn encode(active: &Active, issuer: &([u8; 16], [u8; 32]), millis: u64) -> Zeroizing<Vec<u8>> {
    let mut plain = Zeroizing::new(vec![0; PLAIN]);
    plain[0] = 1;
    plain[1] = active.permissions.len() as u8;
    plain[16..48].copy_from_slice(&active.history.directory_id);
    plain[48..56].copy_from_slice(&active.revision.to_be_bytes());
    plain[56..88].copy_from_slice(&active.history.archive_hash);
    plain[88..120].copy_from_slice(&active.hash);
    plain[120..136].copy_from_slice(&issuer.0);
    plain[136..168].copy_from_slice(&issuer.1);
    plain[168..176].copy_from_slice(&millis.to_be_bytes());
    permissions::encode(&active.permissions, &mut plain[HEADER..]);
    plain
}

fn open(
    key: &UserDirectoryKey,
    deployment: &[u8; 32],
    ciphertext: &str,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    if ciphertext.len() != CIPHERTEXT_CHARS {
        return Err("user_media_archive_invalid");
    }
    let envelope: [u8; ENVELOPE] = parse_hex(ciphertext).ok_or("user_media_archive_invalid")?;
    let mut buffer = Zeroizing::new(vec![0; ENVELOPE - 32]);
    let plain = key
        .0
        .open_payload(DOMAIN, deployment, &envelope, &mut buffer)
        .map_err(|_| "user_media_archive_authentication")?;
    debug_assert_eq!(plain.len(), PLAIN);
    buffer.truncate(PLAIN);
    Ok(buffer)
}

fn number(plain: &[u8], offset: usize) -> u64 {
    u64::from_be_bytes(
        plain[offset..offset + 8]
            .try_into()
            .expect("fixed archive field"),
    )
}

fn validate(plain: &[u8]) -> Result<Vec<permissions::Entry>, &'static str> {
    let invalid = "user_media_archive_invalid";
    if plain.len() != PLAIN
        || plain[0] != 1
        || plain[1] == 0
        || plain[2..16].iter().any(|b| *b != 0)
        || plain[16..48] == [0; 32]
        || plain[88..120] == [0; 32]
        || plain[120..136] == [0; 16]
        || plain[136..168] == [0; 32]
        || number(plain, 168) == 0
    {
        return Err(invalid);
    }
    let events = permissions::decode(
        &plain[HEADER..],
        usize::from(plain[1]),
        number(plain, 48),
        &|_| true,
    )
    .map_err(|_| invalid)?;
    if events.iter().any(|e| e.issued > number(plain, 168)) {
        return Err(invalid);
    }
    Ok(events)
}

impl AdministratorSession {
    pub fn prepare_media_archive<'a, 'c>(
        &'a mut self,
        owner: &'a mut UserDirectory,
        path: &Path,
        control: &'c MailControl<'c>,
    ) -> Result<PreparedMediaArchive<'a, 'c>, &'static str> {
        owner.require_current(control)?;
        let archive = Target::open(path, Role::MediaArchive)?;
        archive.require_separate_directory(&owner.active()?.target.directory)?;
        archive.lock()?;
        let issuer = self.policy_issuer();
        let prepared = self.with_current(&|| check(control), |administrator, deployment, gate| {
            let active = owner.active()?;
            if deployment != &active.deployment {
                return Err("user_directory_deployment_invalid");
            }
            archive.require_separate_directory(&administrator.directory)?;
            active.current(gate)?;
            if active.permissions.is_empty() {
                return Err("user_media_archive_empty");
            }
            let revision = active
                .revision
                .checked_add(1)
                .ok_or("user_directory_exhausted")?;
            let now = active.budget.now()?;
            if now < active.history.archived_millis
                || active.permissions.last().is_some_and(|e| now < e.issued)
            {
                return Err("user_media_archive_clock_invalid");
            }
            let (source, ciphertext, millis) = if archive.exists()? {
                let (source, ciphertext) = archive.read()?;
                let plain = open(&active.key, deployment, &ciphertext)?;
                validate(&plain)?;
                let millis = number(&plain, 168);
                if millis > now || plain != encode(active, &issuer, millis) {
                    return Err("user_media_archive_exists");
                }
                (source, ciphertext, millis)
            } else {
                let mut plain = encode(active, &issuer, now);
                let mut envelope = vec![0; ENVELOPE];
                active
                    .key
                    .0
                    .seal_payload(DOMAIN, deployment, &mut plain, &mut envelope)
                    .map_err(|_| "user_media_archive_encryption")?;
                let ciphertext = encode_hex(&envelope);
                archive.create_checked(ciphertext.as_bytes(), &|| active.current(gate))?;
                let (source, installed) = archive.read()?;
                if installed != ciphertext {
                    return Err("user_media_archive_unknown");
                }
                (source, ciphertext, now)
            };
            let hash = parse_hex(&record_hash(&ciphertext)).expect("own SHA256");
            current(&archive, &source, path, &hash)?;
            archive
                .synchronize(&source)
                .map_err(|_| "user_media_archive_unknown")?;
            active.current(gate)?;
            let ciphertext = active.seal(
                Edit::Archive {
                    hash: &hash,
                    millis,
                },
                revision,
            )?;
            let candidate = DirectorySelection {
                record_hash: record_hash(&ciphertext),
                revision,
            };
            Ok((source, hash, millis, ciphertext, candidate))
        });
        match prepared {
            Ok((source, hash, millis, ciphertext, candidate)) => Ok(PreparedMediaArchive {
                administrator: self,
                owner,
                control,
                archive,
                source,
                path: path.to_path_buf(),
                hash,
                millis,
                ciphertext,
                candidate,
            }),
            Err(error) => close(archive, Err(error)),
        }
    }

    pub fn inspect_media_archive(
        &mut self,
        owner: &mut UserDirectory,
        path: &Path,
        expected_hash: &str,
        mut output: impl Write,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        let hash = parse_hex(expected_hash).ok_or("user_media_archive_hash_invalid")?;
        owner.require_current(control)?;
        let archive = Target::open(path, Role::MediaArchive)?;
        archive.require_separate_directory(&owner.active()?.target.directory)?;
        archive.lock()?;
        let result = self.with_current(&|| check(control), |administrator, deployment, gate| {
            let active = owner.active()?;
            if deployment != &active.deployment { return Err("user_directory_deployment_invalid"); }
            archive.require_separate_directory(&administrator.directory)?;
            active.current(gate)?;
            let (source, ciphertext) = archive.read()?;
            if !hash_matches(&ciphertext, &hash) { return Err("user_media_archive_mismatch"); }
            let plain = open(&active.key, deployment, &ciphertext)?;
            if plain[16..48] != active.history.directory_id { return Err("user_media_archive_mismatch"); }
            let events = validate(&plain)?;
            let report = serde_json::json!({
                "version":1, "archiveHash":expected_hash, "directoryId":encode_hex(&plain[16..48]),
                "revision":number(&plain,48).to_string(), "previousArchiveHash":optional_hash(&plain[56..88]),
                "sourceHash":encode_hex(&plain[88..120]), "archivedBy":format!("user:{}",encode_hex(&plain[120..136])),
                "issuerHash":encode_hex(&plain[136..168]), "archivedMillis":number(&plain,168).to_string(),
                "mediaPermissions":permissions::reports(&events),
            });
            let mut encoded = Zeroizing::new(serde_json::to_vec(&report).map_err(|_| "user_media_archive_invalid")?);
            encoded.push(b'\n');
            if encoded.len() > 131072 { return Err("user_media_archive_invalid"); }
            current(&archive, &source, path, &hash)?;
            active.current(gate)?;
            output.write_all(&encoded).and_then(|()| output.flush()).map_err(|_| "user_media_archive_output_failed")?;
            current(&archive, &source, path, &hash)?;
            active.current(gate)
        });
        close(archive, result)
    }
}

fn optional_hash(bytes: &[u8]) -> Option<String> {
    (bytes != [0; 32]).then(|| encode_hex(bytes))
}

impl PreparedMediaArchive<'_, '_> {
    pub fn candidate(&self) -> &DirectorySelection {
        &self.candidate
    }
    pub fn archive_hash(&self) -> String {
        encode_hex(&self.hash)
    }
    pub fn abort(self) -> Result<(), &'static str> {
        close(self.archive, Ok(()))
    }
    pub fn commit(self, confirmation: &str) -> Result<DirectorySelection, &'static str> {
        let result = (|| {
            if confirmation != self.candidate.record_hash() {
                return Err("user_directory_confirmation");
            }
            let mut published = false;
            let result = self
                .administrator
                .with_current(&|| check(self.control), |_, _, gate| {
                    let archive_gate = |active: &Active| {
                        check(self.control)?;
                        gate()?;
                        if active.budget.now()? < self.millis {
                            return Err("user_media_archive_clock_invalid");
                        }
                        current(&self.archive, &self.source, &self.path, &self.hash)
                    };
                    self.archive
                        .synchronize(&self.source)
                        .map_err(|_| "user_media_archive_unknown")?;
                    self.owner
                        .publish(&self.ciphertext, &self.candidate, &archive_gate)?;
                    published = true;
                    Ok(())
                });
            let result = if published && result.is_err() {
                Err("user_media_archive_unknown")
            } else {
                result
            };
            self.owner.retire_on_failure(result)?;
            let active = self.owner.0.as_mut().expect("retained original owner");
            active.permissions.clear();
            active.history.archive_hash = self.hash;
            active.history.archived_millis = self.millis;
            Ok(self.candidate)
        })();
        match self.archive.release() {
            Ok(()) => result,
            Err(_) => {
                let error = if result.is_ok()
                    || result.as_ref().err().is_some_and(|e| e.contains("unknown"))
                {
                    "user_media_archive_unknown_cleanup_failed"
                } else {
                    "user_media_archive_cleanup_failed"
                };
                self.owner.retire_on_failure(Err(error))
            }
        }
    }
}
