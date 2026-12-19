//! Read only an unambiguous EXIF DateTimeOriginal from a bounded prefix.
//! Unsupported layouts and missing or invalid dates go through ExifTool.
use chrono::NaiveDateTime;
use std::{fs::File, io::Read, path::Path};

pub fn read(path: &Path, ext: &str) -> Option<String> {
    if !matches!(ext, "jpg" | "jpeg" | "cr3" | "arw" | "nef" | "dng") {
        return None;
    }
    let mut buf = [0; 16384];
    let n = File::open(path).ok()?.read(&mut buf).ok()?;
    let data = &buf[..n];
    let tiff = match ext {
        "jpg" | "jpeg" => jpeg(data)?,
        "cr3" => canon(data)?,
        _ => data,
    };
    let date = original(tiff, ext == "cr3")?;
    Some(date.format("%Y_%m_%d_%H%M%S").to_string())
}

fn jpeg(mut data: &[u8]) -> Option<&[u8]> {
    data = data.strip_prefix(&[0xff, 0xd8])?;
    while let [0xff, marker, a, b, ..] = data {
        if matches!(marker, 0xda | 0xd9) {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([*a, *b]));
        let payload = data.get(4..2 + len)?;
        if *marker == 0xe1
            && let Some(tiff) = payload.strip_prefix(b"Exif\0\0")
        {
            return Some(tiff);
        }
        data = data.get(2 + len..)?;
    }
    None
}

// Large parent boxes may extend beyond the prefix. Never search arbitrary
// image bytes for tag signatures, especially inside embedded previews.
fn child<'a>(mut data: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    while data.len() >= 8 {
        let size = u32::from_be_bytes(data[..4].try_into().ok()?) as usize;
        if size < 8 {
            return None;
        }
        if &data[4..8] == name {
            return data.get(8..size.min(data.len()));
        }
        data = data.get(size..)?;
    }
    None
}

fn canon(data: &[u8]) -> Option<&[u8]> {
    if data.get(4..12)? != b"ftypcrx " {
        return None;
    }
    let uuid = child(child(data, b"moov")?, b"uuid")?;
    let canon = uuid.strip_prefix(&0x85c0b687820f11e08111f4ce462b6a48u128.to_be_bytes())?;
    child(canon, b"CMT2")
}

fn original(data: &[u8], direct: bool) -> Option<NaiveDateTime> {
    let (word, long) = match data.get(..4)? {
        b"II*\0" => (
            u16::from_le_bytes as fn([u8; 2]) -> u16,
            u32::from_le_bytes as fn([u8; 4]) -> u32,
        ),
        b"MM\0*" => (
            u16::from_be_bytes as fn(_) -> _,
            u32::from_be_bytes as fn(_) -> _,
        ),
        _ => return None,
    };
    let offset = |bytes: &[u8]| Some(long(bytes.get(..4)?.try_into().ok()?) as usize);
    let lookup = |start: usize, tag, kind, count| {
        let table = data.get(start..)?;
        let n = usize::from(word(table.get(..2)?.try_into().ok()?));
        let entry = table
            .get(2..2 + 12 * n)?
            .chunks_exact(12)
            .find(|e| word([e[0], e[1]]) == tag)?;
        if word([entry[2], entry[3]]) != kind || offset(&entry[4..])? != count {
            return None;
        }
        offset(&entry[8..])
    };
    let first = offset(&data[4..])?;
    let exif = if direct {
        first
    } else {
        lookup(first, 0x8769, 4, 1)?
    };
    let date = data.get(lookup(exif, 0x9003, 2, 20)?..)?.get(..20)?;
    if date[19] != 0 || date.starts_with(b"0000") {
        return None;
    }
    let s = std::str::from_utf8(&date[..19]).ok()?;
    let parsed = NaiveDateTime::parse_from_str(s, "%Y:%m:%d %H:%M:%S").ok()?;
    (parsed.format("%Y:%m:%d %H:%M:%S").to_string() == s && !s.ends_with(":60")).then_some(parsed)
}
