use super::{ReadKind, Reader};
use ekdys_private::inherited_pipes::InheritedInput;
use std::io::ErrorKind;

pub(super) fn with_reader<T>(
    unavailable: &'static str,
    requires_pipe: &'static str,
    _: ReadKind,
    consume: impl FnOnce(&mut Reader<'_>, bool) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let input = InheritedInput::stdin().map_err(|error| match error.kind() {
        ErrorKind::InvalidInput | ErrorKind::PermissionDenied => requires_pipe,
        _ => unavailable,
    })?;
    consume(
        &mut |bytes| {
            input
                .read_until_owner_exit(bytes, &[])
                .ok()
                .flatten()
                .ok_or(unavailable)
        },
        false,
    )
}
