//! Pure parsers for the mapped title image's name and PE header.

/// The identifying fields of a PE header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeIdentity {
    pub timestamp: u32,
    pub size_of_image: u32,
}

/// `larp-image-<16 hex>.dll` (case ignored) → the 16 hex digits, lowercase.
pub fn parse_image_name(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let hex = lower.strip_prefix("larp-image-")?.strip_suffix(".dll")?;
    (hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hex.to_owned())
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Reads `TimeDateStamp` and `SizeOfImage` from the start of a PE32+ image (as mapped or as a
/// file: both fields sit in the headers, which are identical in both layouts).
pub fn parse_pe_identity(header: &[u8]) -> Option<PeIdentity> {
    if header.get(0..2)? != b"MZ" {
        return None;
    }
    let pe = u32_at(header, 0x3c)? as usize;
    if header.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let file_header = pe + 4;
    let timestamp = u32_at(header, file_header + 4)?;
    let optional = file_header + 20;
    // PE32+ magic.
    if u16_at(header, optional)? != 0x20b {
        return None;
    }
    let size_of_image = u32_at(header, optional + 56)?;
    Some(PeIdentity { timestamp, size_of_image })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_pe(timestamp: u32, size: u32) -> Vec<u8> {
        let mut b = vec![0u8; 0x200];
        b[0..2].copy_from_slice(b"MZ");
        b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        b[0x88..0x8c].copy_from_slice(&timestamp.to_le_bytes());
        b[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
        b[0x98 + 56..0x98 + 60].copy_from_slice(&size.to_le_bytes());
        b
    }

    #[test]
    fn image_names() {
        assert_eq!(parse_image_name("LARP-IMAGE-B99F876B74D4A77F.DLL").as_deref(), Some("b99f876b74d4a77f"));
        assert_eq!(parse_image_name("larp-image-b99f.dll"), None);
        assert_eq!(parse_image_name("larp-image-zz9f876b74d4a77f.dll"), None);
        assert_eq!(parse_image_name("vodka.exe"), None);
    }

    #[test]
    fn pe_identity() {
        let b = fake_pe(0x6AF7_83D4, 0x0B06_D000);
        assert_eq!(parse_pe_identity(&b), Some(PeIdentity { timestamp: 0x6AF7_83D4, size_of_image: 0x0B06_D000 }));
        assert_eq!(parse_pe_identity(&b[..0x90]), None, "truncated");
        let mut bad = b.clone();
        bad[0x98] = 0x0b; // PE32 magic 0x10b
        bad[0x99] = 0x01;
        assert_eq!(parse_pe_identity(&bad), None);
        assert_eq!(parse_pe_identity(b"not a pe"), None);
    }
}
