//! A private human consumer of the original exact-object policy transaction.
use super::*;
use ekdys_core::Host;
use ekdys_package::Package;
use ekdys_peer::account::media::{Profile, Request};
use ekdys_server::{
    accounts::users::{MediaPermissionChange, SharedMediaObject},
    bootstrap::storage::StorageReference,
};
use ekdys_storage::Store;

pub(super) fn manage(
    terminal: &Console,
    session: &mut AdministratorSession,
    owner: &mut UserDirectory,
    users_path: &Path,
) -> Result<(), &'static str> {
    let user = terminal.line("Ordinary account ID (user:32 hex): ", 37)?;
    user.strip_prefix("user:")
        .and_then(parse_hex::<16>)
        .ok_or("user_directory_user_invalid")?;
    let directory = terminal.line("Reviewed package directory (explicit path): ", 1024)?;
    let package_hash = key(terminal, "Independently retained package SHA256 (64 hex): ")?;
    let package = Package::read(Path::new(directory.as_str()))?;
    package.require_sha256(&encode_hex(&*package_hash))?;
    let reference_path = terminal.line("Storage reference file (explicit path): ", 1024)?;
    let reference_hash = key(
        terminal,
        "Independently retained storage reference SHA256 (64 hex): ",
    )?;
    let reference = StorageReference::load(
        Path::new(reference_path.as_str()),
        &encode_hex(&*reference_hash),
        &package.manifest().name,
    )?;
    reference.require_separate_from(users_path)?;
    if !reference.context().namespace().starts_with("media:")
        || reference.context().namespace().len() == 6
    {
        return Err("user_media_object_invalid");
    }
    let record = terminal.line("Exact record ID (1-64 bytes): ", 64)?;
    let revision = terminal.line("Exact positive record revision: ", 19)?;
    let revision_value = revision
        .parse::<u64>()
        .map_err(|_| "peer_media_selection_invalid")?;
    if revision_value.to_string() != revision.as_str() {
        return Err("peer_media_selection_invalid");
    }
    let profile = terminal.line("Preview type (rgba or pcm): ", 4)?;
    let request = Request::new(
        &record,
        revision_value,
        match profile.as_str() {
            "rgba" => Profile::Rgba,
            "pcm" => Profile::Pcm,
            _ => return Err("peer_media_selection_invalid"),
        },
    )?;
    let operation = terminal.line("Policy operation (GRANT or REVOKE): ", 6)?;
    let (change, seconds) = match operation.as_str() {
        "GRANT" => {
            let value = terminal.line("Grant lifetime seconds (1-900): ", 3)?;
            let seconds = value
                .parse::<u16>()
                .map_err(|_| "user_media_permission_lifetime_invalid")?;
            if !(1..=900).contains(&seconds) || seconds.to_string() != value.as_str() {
                return Err("user_media_permission_lifetime_invalid");
            }
            (MediaPermissionChange::Grant { seconds }, seconds)
        }
        "REVOKE" => (MediaPermissionChange::Revoke, 0),
        _ => return Err("user_media_permission_choice_invalid"),
    };
    let description = Zeroizing::new(format!(
        "Exact media.preview policy\nUser: {}\nPackage SHA256: {}\nPlugin: {}\nStore: {}\nNamespace: {}\nRecord: {}\nRevision: {}\nPreview type: {}\nOperation: {}\nLifetime seconds: {seconds}\nHost permissions remain a separate runtime gate.\n",
        user.as_str(),
        encode_hex(package.sha256()),
        package.manifest().name,
        encode_hex(reference.context().store_id()),
        reference.context().namespace(),
        record.as_str(),
        revision.as_str(),
        profile.as_str(),
        operation.as_str(),
    ));
    terminal.show(description.as_bytes())?;
    drop(description);
    terminal.confirm(
        "Confirm this exact target and policy. Type POLICY: ",
        "POLICY",
    )?;
    let root = key(
        terminal,
        "Storage wrapping root (64 hex, independent custody): ",
    )?;
    let deadline = (Instant::now() + Duration::from_secs(15))
        .min(terminal.deadline())
        .min(session.expires());
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(deadline, &cancelled);
    terminal.check()?;
    control
        .check()
        .map_err(|_| "user_directory_cancelled_or_expired")?;
    // Authentication only: install this admitted manifest, with no enable or
    // permission grant. Store still owns its connection and exclusive lease.
    let mut host = Host::new().map_err(|e| e.code())?;
    host.install(package.manifest().clone())
        .map_err(|e| e.code())?;
    let mut store = Store::open(
        reference.database_path(),
        reference.unseal(root)?,
        reference.context().clone(),
        &host,
    )?;
    let object = SharedMediaObject::new(&package, &store, request);
    let closed = store.close();
    drop(store);
    let object = match (object, closed) {
        (object, Ok(())) => object?,
        (_, Err(error)) => return Err(error),
    };
    terminal.check()?;
    control
        .check()
        .map_err(|_| "user_directory_cancelled_or_expired")?;
    let prepared = session.prepare_media_permission(owner, &user, &object, change, &control)?;
    let confirmed = confirmation(
        terminal,
        prepared.candidate().record_hash(),
        prepared.candidate().revision(),
        deadline,
    )?;
    let selected = prepared.commit(&confirmed)?;
    terminal
        .show_until(
            format!(
                "media_permission_committed {} {}\n",
                selected.record_hash(),
                selected.revision()
            )
            .as_bytes(),
            deadline,
        )
        .map_err(|_| "user_media_permission_unknown")
}
