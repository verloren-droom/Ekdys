//! Human selection and exact confirmation; the directory owns all policy state.
use super::*;

pub(super) fn manage(
    terminal: &Console,
    session: &mut AdministratorSession,
    owner: &mut UserDirectory,
) -> Result<(), &'static str> {
    let operation = terminal.line("Media history operation (ARCHIVE or INSPECT): ", 7)?;
    if !matches!(operation.as_str(), "ARCHIVE" | "INSPECT") {
        return Err("user_media_permission_choice_invalid");
    }
    let path = terminal.line("Media archive file (explicit private path): ", 1024)?;
    let hash = if operation.as_str() == "INSPECT" {
        Some(key(
            terminal,
            "Independently retained archive SHA256 (64 hex): ",
        )?)
    } else {
        None
    };
    terminal.confirm(
        if hash.is_some() { "Display only this encrypted history segment in your private terminal. Type HISTORY: " }
        else { "Archive this segment and REVOKE ALL its shared media policies. Accounts and devices remain. Type ARCHIVE AND REVOKE: " },
        if hash.is_some() { "HISTORY" } else { "ARCHIVE AND REVOKE" },
    )?;
    let deadline = (Instant::now() + Duration::from_secs(15))
        .min(terminal.deadline())
        .min(session.expires());
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(deadline, &cancelled);
    if let Some(hash) = hash {
        return session.inspect_media_archive(
            owner,
            Path::new(path.as_str()),
            &encode_hex(&*hash),
            PrivateOutput(terminal, deadline),
            &control,
        );
    }
    let prepared = session.prepare_media_archive(owner, Path::new(path.as_str()), &control)?;
    let confirmed = (|| {
        terminal.show_until(format!("Media archive hash: {}\nIndependently save this archive hash AND the following directory candidate.\n", prepared.archive_hash()).as_bytes(), deadline)?;
        confirmation(
            terminal,
            prepared.candidate().record_hash(),
            prepared.candidate().revision(),
            deadline,
        )
    })();
    let confirmed = match confirmed {
        Ok(value) => value,
        Err(error) => {
            prepared.abort()?;
            return Err(error);
        }
    };
    let selected = prepared.commit(&confirmed)?;
    terminal.show_until(format!("media_history_archived {} {}\nAll previous segment policies revoked; new access needs an explicit new grant.\n", selected.record_hash(), selected.revision()).as_bytes(), deadline)
        .map_err(|_| "user_media_archive_unknown")
}
