//! Inspect local, self-contained media without opening a decoder or resolving URLs.
//! The caller supplies authorized range reads and owns their cancellation policy.
#[cfg(test)]
mod tests;

use ekdys_core::RESOURCE_BLOCK_BYTES;
use std::ops::Range;
use zeroize::Zeroizing;

const INVALID: &str = "media_unsupported";
type Result<T> = std::result::Result<T, &'static str>;
type FourCC = [u8; 4];
type ReadRange<'a> = dyn FnMut(usize, &mut [u8]) -> Result<()> + 'a;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Audio,
    Video,
}

impl MediaKind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.rsplit_once('.')?.1 {
            "m4a" => Some(Self::Audio),
            "mp4" => Some(Self::Video),
            _ => None,
        }
    }

    fn accepts(self, brand: FourCC) -> bool {
        match self {
            Self::Audio => matches!(&brand, b"M4A " | b"isom" | b"mp42"),
            Self::Video => matches!(&brand, b"isom" | b"iso2" | b"mp41" | b"mp42" | b"avc1"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaInfo {
    pub audio: bool,
    pub video: Option<(u16, u16)>,
}

pub fn inspect(
    kind: MediaKind,
    size: usize,
    read: impl FnMut(usize, &mut [u8]) -> Result<()>,
) -> Result<MediaInfo> {
    inspect_with_header_limit(kind, size, None, read)
}

pub fn inspect_with_header_limit(
    kind: MediaKind,
    size: usize,
    first_part: Option<usize>,
    mut read: impl FnMut(usize, &mut [u8]) -> Result<()>,
) -> Result<MediaInfo> {
    let mut headers = Headers {
        read: &mut read,
        size,
        window: 0..0,
        buffer: Zeroizing::new(vec![0; size.min(RESOURCE_BLOCK_BYTES)]),
    };
    let mut file = 0..size;
    let (brand, brands) = headers.next(&mut file)?.ok_or(INVALID)?;
    // Attachment uploads must include a complete short-form ftyp in their first part.
    if &brand != b"ftyp"
        || first_part.is_some_and(|limit| brands.start != 8 || brands.end > limit)
        || !headers.compatible(brands, kind)?
    {
        return Err(INVALID);
    }
    let mut movie = None;
    let mut payload = false;
    while let Some((name, data)) = headers.next(&mut file)? {
        match &name {
            b"mdat" => payload |= !data.is_empty(),
            b"moov" if movie.is_none() => movie = Some(data),
            b"free" | b"skip" | b"wide" => (),
            _ => return Err(INVALID),
        }
    }
    if !payload {
        return Err(INVALID);
    }
    let mut movie = movie.ok_or(INVALID)?;
    let mut timed = false;
    let mut info = MediaInfo::default();
    while let Some((name, data)) = headers.next(&mut movie)? {
        match &name {
            b"mvhd" if !timed => {
                headers.duration(data)?;
                timed = true;
            }
            b"trak" => match headers.track(data)? {
                Some(dimensions) if info.video.is_none() => info.video = Some(dimensions),
                None if !info.audio => info.audio = true,
                _ => return Err(INVALID),
            },
            b"udta" | b"meta" | b"free" | b"skip" => (),
            _ => return Err(INVALID),
        }
    }
    if !timed
        || (kind == MediaKind::Video) != info.video.is_some()
        || (!info.audio && info.video.is_none())
    {
        return Err(INVALID);
    }
    Ok(info)
}

/// A box is a range excluding its size and type fields. Sample data and
/// unrelated boxes are skipped by offset, even when they span many packs.
struct Headers<'a> {
    read: &'a mut ReadRange<'a>,
    size: usize,
    window: Range<usize>,
    buffer: Zeroizing<Vec<u8>>,
}

impl Headers<'_> {
    fn field<const N: usize>(&mut self, data: &Range<usize>, offset: usize) -> Result<[u8; N]> {
        if data.len() < offset + N {
            return Err(INVALID);
        }
        let start = data.start + offset;
        if start < self.window.start || start + N > self.window.end {
            let count = self.buffer.len().min(self.size - start);
            (self.read)(start, &mut self.buffer[..count])?;
            self.window = start..start + count;
        }
        let index = start - self.window.start;
        Ok(self.buffer[index..index + N]
            .try_into()
            .expect("fixed field"))
    }

    fn u32(&mut self, data: &Range<usize>, offset: usize) -> Result<u32> {
        Ok(u32::from_be_bytes(self.field(data, offset)?))
    }

    fn next(&mut self, remaining: &mut Range<usize>) -> Result<Option<(FourCC, Range<usize>)>> {
        if remaining.start == remaining.end {
            return Ok(None);
        }
        let size = self.u32(remaining, 0)?;
        let name = self.field(remaining, 4)?;
        let (header, bytes) = if size == 1 {
            let extended = u64::from_be_bytes(self.field(remaining, 8)?);
            (16, usize::try_from(extended).map_err(|_| INVALID)?)
        } else {
            (8, size as usize)
        };
        if bytes < header || bytes > remaining.len() {
            return Err(INVALID);
        }
        let start = remaining.start + header;
        remaining.start += bytes;
        Ok(Some((name, start..remaining.start)))
    }

    fn only(&mut self, mut parent: Range<usize>, required: &FourCC) -> Result<Range<usize>> {
        let mut found = None;
        while let Some((name, data)) = self.next(&mut parent)? {
            if &name == required && found.replace(data).is_some() {
                return Err(INVALID);
            }
        }
        found.ok_or(INVALID)
    }

    fn compatible(&mut self, data: Range<usize>, kind: MediaKind) -> Result<bool> {
        if data.len() < 8 || !data.len().is_multiple_of(4) {
            return Err(INVALID);
        }
        // The second field is a minor version, never a brand.
        for offset in std::iter::once(0).chain((8..data.len()).step_by(4)) {
            if kind.accepts(self.field(&data, offset)?) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn duration(&mut self, data: Range<usize>) -> Result<()> {
        let (scale, valid) = match self.field::<1>(&data, 0)?[0] {
            0 => (12, !matches!(self.u32(&data, 16)?, 0 | u32::MAX)),
            1 => (
                20,
                !matches!(u64::from_be_bytes(self.field(&data, 24)?), 0 | u64::MAX),
            ),
            _ => return Err(INVALID),
        };
        if !valid || self.u32(&data, scale)? == 0 {
            return Err(INVALID);
        }
        Ok(())
    }

    fn track(&mut self, track: Range<usize>) -> Result<Option<(u16, u16)>> {
        let media = self.only(track, b"mdia")?;
        let duration = self.only(media.clone(), b"mdhd")?;
        self.duration(duration)?;
        let handler = self.only(media.clone(), b"hdlr")?;
        let codec = match &self.field(&handler, 8)? {
            b"vide" => b"avc1",
            b"soun" => b"mp4a",
            _ => return Err(INVALID),
        };
        let info = self.only(media, b"minf")?;
        let references = self.only(info.clone(), b"dinf")?;
        let reference = self.only(references, b"dref")?;
        // A single self-contained URL entry, with no external location.
        if reference.len() != 20
            || self.u32(&reference, 0)? != 0
            || self.u32(&reference, 4)? != 1
            || self.u32(&reference, 8)? != 12
            || &self.field(&reference, 12)? != b"url "
            || self.u32(&reference, 16)? != 1
        {
            return Err(INVALID);
        }
        let table = self.only(info, b"stbl")?;
        let mut samples = self.only(table, b"stsd")?;
        if self.u32(&samples, 4)? != 1 {
            return Err(INVALID);
        }
        samples.start += 8;
        let (name, sample) = self.next(&mut samples)?.ok_or(INVALID)?;
        if !samples.is_empty() || &name != codec || self.field::<2>(&sample, 6)? != [0, 1] {
            return Err(INVALID);
        }
        if codec == b"mp4a" {
            return Ok(None);
        }
        let width = u16::from_be_bytes(self.field(&sample, 24)?);
        let height = u16::from_be_bytes(self.field(&sample, 26)?);
        if width == 0 || height == 0 {
            return Err(INVALID);
        }
        Ok(Some((width, height)))
    }
}
