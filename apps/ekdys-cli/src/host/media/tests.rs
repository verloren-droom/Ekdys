use super::*;
use MediaKind::{Audio, Video};

const M4A: &[u8] = include_bytes!("../../../../../tests/fixtures/media/playback.m4a");
const MP4: &[u8] = include_bytes!("../../../../../tests/fixtures/media/playback.mp4");

fn parse(kind: MediaKind, bytes: &[u8]) -> Result<MediaInfo> {
    inspect(kind, bytes.len(), |offset, out| {
        assert!(!out.is_empty() && out.len() <= RESOURCE_BLOCK_BYTES);
        out.copy_from_slice(&bytes[offset..offset + out.len()]);
        Ok(())
    })
}

// Use the sample entry for avc1, not its earlier occurrence in ftyp.
fn field(bytes: &[u8], name: &FourCC) -> usize {
    bytes.windows(4).rposition(|v| v == name).unwrap() + 4
}

#[test]
fn playback_fixtures_match_their_declared_kind_and_require_local_data() {
    for (name, kind, bytes, video) in [
        ("playback.m4a", Audio, M4A, None),
        ("playback.mp4", Video, MP4, Some((128, 72))),
    ] {
        assert_eq!(MediaKind::from_name(name), Some(kind));
        assert_eq!(
            parse(kind, bytes),
            Ok(MediaInfo {
                audio: kind == Audio,
                video
            })
        );
        assert_eq!(
            parse(if kind == Audio { Video } else { Audio }, bytes),
            Err(INVALID)
        );
        let mut external = bytes.to_vec();
        external[field(bytes, b"url ") + 3] = 0;
        assert_eq!(parse(kind, &external), Err(INVALID));
        let payload = field(bytes, b"mdat") - 8;
        for end in [0, 7, 40, payload, bytes.len() - 1] {
            assert_eq!(parse(kind, &bytes[..end]), Err(INVALID));
        }
    }
}

#[test]
fn long_timelines_require_valid_movie_and_track_clocks() {
    for (kind, bytes) in [(Audio, M4A), (Video, MP4)] {
        for name in [b"mvhd", b"mdhd"] {
            let mut data = bytes.to_vec();
            let start = field(bytes, name);
            data[start + 12..start + 16].copy_from_slice(&1000_u32.to_be_bytes());
            for ticks in [7_200_000, 0, u32::MAX] {
                data[start + 16..start + 20].copy_from_slice(&ticks.to_be_bytes());
                assert_eq!(parse(kind, &data).is_ok(), ticks == 7_200_000);
            }
            data[start + 16..start + 20].copy_from_slice(&1_u32.to_be_bytes());
            data[start + 12..start + 16].fill(0);
            assert_eq!(parse(kind, &data), Err(INVALID));
        }
    }
}

#[test]
fn version_one_uses_all_64_duration_bits() {
    let mut data = MP4.to_vec();
    let start = field(MP4, b"mvhd");
    data[start] = 1;
    data[start + 20..start + 24].copy_from_slice(&90_000_u32.to_be_bytes());
    for ticks in [0, u64::MAX, 1 << 32] {
        data[start + 24..start + 32].copy_from_slice(&ticks.to_be_bytes());
        assert_eq!(parse(Video, &data).is_ok(), ticks == 1 << 32);
    }
    data[start] = 2;
    assert_eq!(parse(Video, &data), Err(INVALID));
}

#[test]
fn dimensions_come_from_the_video_sample_entry() {
    let mut data = MP4.to_vec();
    let start = field(MP4, b"avc1") + 24;
    data[start..start + 2].copy_from_slice(&3840_u16.to_be_bytes());
    data[start + 2..start + 4].copy_from_slice(&2160_u16.to_be_bytes());
    assert_eq!(parse(Video, &data).unwrap().video, Some((3840, 2160)));
    data[start..start + 2].fill(0);
    assert_eq!(parse(Video, &data), Err(INVALID));
}

#[test]
fn headers_can_straddle_the_read_window() {
    let movie = field(MP4, b"moov") - 8;
    for overlap in [1, 3, 7] {
        let mut data = MP4[..movie].to_vec();
        let padding = RESOURCE_BLOCK_BYTES - overlap - movie;
        data.extend_from_slice(&(padding as u32).to_be_bytes());
        data.extend_from_slice(b"free");
        data.resize(movie + padding, 0);
        data.extend_from_slice(&MP4[movie..]);
        assert_eq!(parse(Video, &data), parse(Video, MP4));
    }
}

#[test]
fn compatible_brands_can_span_windows_but_the_minor_version_is_never_a_brand() {
    let end = RESOURCE_BLOCK_BYTES + 4;
    let mut data = vec![0; end];
    data[..4].copy_from_slice(&(end as u32).to_be_bytes());
    data[4..8].copy_from_slice(b"ftyp");
    data[12..16].copy_from_slice(b"isom");
    data.extend_from_slice(&M4A[field(M4A, b"moov") - 8..]);
    assert_eq!(parse(Audio, &data), Err(INVALID));
    data[end - 4..end].copy_from_slice(b"M4A ");
    assert_eq!(parse(Audio, &data), parse(Audio, M4A));
}

#[test]
fn a_declared_brand_length_never_drives_allocation_or_retries_a_failed_read() {
    let size = 0xffff_fffc_u32;
    let mut calls = 0;
    let result = inspect(Audio, size as usize, |offset, out| {
        calls += 1;
        assert!(out.len() <= RESOURCE_BLOCK_BYTES);
        if offset != 0 {
            return Err("revoked");
        }
        out[..4].copy_from_slice(&size.to_be_bytes());
        out[4..8].copy_from_slice(b"ftyp");
        Ok(())
    });
    assert_eq!(result, Err("revoked"));
    assert_eq!(calls, 2);
}

#[test]
fn extended_media_payload_is_skipped_to_reach_a_trailing_movie() {
    let movie = field(M4A, b"moov") - 8;
    let tail = &M4A[movie..field(M4A, b"mdat") - 8];
    let payload = usize::try_from(1_u64 << 32).unwrap_or(1 << 27);
    let mut header = M4A[..movie].to_vec();
    header.extend_from_slice(b"\0\0\0\x01mdat");
    header.extend_from_slice(&(payload as u64 + 16).to_be_bytes());
    let tail_at = header.len() + payload;
    let mut reads = Vec::new();
    let info = inspect(Audio, tail_at + tail.len(), |offset, out| {
        reads.push(offset);
        assert!(out.len() <= RESOURCE_BLOCK_BYTES);
        match offset {
            0 => out[..header.len()].copy_from_slice(&header),
            n if n == tail_at => out.copy_from_slice(tail),
            _ => panic!("unexpected payload read at {offset}"),
        }
        Ok(())
    });
    assert_eq!(info, parse(Audio, M4A));
    assert_eq!(reads, [0, tail_at]);
}
