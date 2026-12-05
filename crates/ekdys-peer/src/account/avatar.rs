//! Bounded presentation frames transported on the admitted account connection.
use crate::Conversation;
use zeroize::Zeroizing;

pub const SIDE: usize = 64;
pub const FRAME_BYTES: usize = 2 + SIDE * SIDE * 4;
pub const MAX_BYTES: usize = FRAME_BYTES * 7;
pub const PREVIEW_SIDE: usize = 16;
pub const PREVIEW_BYTES: usize = PREVIEW_SIDE * PREVIEW_SIDE;
pub const MAX_PREVIEWS: usize = 6;
pub const PREVIEWS_FIELD: &str = "accountAvatars";
pub const WRITE: u8 = 4;
const CHUNK: usize = 4096;

fn valid_size(size: usize) -> bool {
    (FRAME_BYTES..=MAX_BYTES).contains(&size) && size.is_multiple_of(FRAME_BYTES)
}

pub fn validate(bytes: &[u8]) -> Result<(), &'static str> {
    if !valid_size(bytes.len())
        || bytes.as_chunks::<FRAME_BYTES>().0.iter().any(|frame| {
            let duration = u16::from_be_bytes([frame[0], frame[1]]);
            !(40..=10_000).contains(&duration)
        })
    {
        return Err("account_avatar_invalid");
    }
    Ok(())
}

pub fn receive(
    conversation: &mut Conversation<'_, '_>,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let length = conversation.receive()?;
    let length = u32::from_be_bytes(
        length
            .as_slice()
            .try_into()
            .map_err(|_| "account_avatar_invalid")?,
    ) as usize;
    if !valid_size(length) {
        return Err("account_avatar_invalid");
    }
    let mut pixels = Zeroizing::new(Vec::with_capacity(length));
    while pixels.len() < length {
        let chunk = conversation.receive()?;
        if chunk.len() != (length - pixels.len()).min(CHUNK) {
            return Err("account_avatar_invalid");
        }
        pixels.extend_from_slice(&chunk);
    }
    validate(&pixels)?;
    Ok(pixels)
}

pub fn send(
    conversation: &mut Conversation<'_, '_>,
    pixels: &[u8],
    current: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    validate(pixels)?;
    current()?;
    conversation.send(&(pixels.len() as u32).to_be_bytes())?;
    for chunk in pixels.chunks(CHUNK) {
        current()?;
        conversation.send(chunk)?;
    }
    Ok(())
}
