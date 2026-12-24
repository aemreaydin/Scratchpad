use serde::{Deserialize, Serialize};

pub const WAL_MAGIC: [u8; 4] = *b"SPWL";
pub const WAL_VERSION: u16 = 1;
pub const WAL_OP_FULL_SNAPSHOT: u16 = 1;
pub const WAL_HEADER_LEN: usize = 32;
pub const WAL_TRAILER_LEN: usize = 4;
pub const SNAPSHOT_VERSION: u16 = 1;
pub const MAX_DOC_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotHeader {
    pub v: u16,
    pub seq: u64,
    pub ts: u64,
    pub len: usize,
    pub crc32c: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedSnapshot {
    Valid {
        seq: u64,
        ts: u64,
        body: String,
    },
    /// Human-edited plain UTF-8 Markdown without front-matter envelope.
    ExternalMarkdown {
        body: String,
    },
    Corrupt {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalFrame {
    pub seq: u64,
    pub ts: u64,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalScanResult {
    pub frames: Vec<WalFrame>,
    pub valid_end_offset: usize,
    pub had_corruption: bool,
}

/// Normalizes `\r\n` and lone `\r` to canonical LF `\n`.
pub fn canonicalize_lf(input: &str) -> String {
    if !input.contains('\r') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Encodes canonical Markdown with deterministic 1-line JSON front-matter and CRC32C.
pub fn encode_snapshot(seq: u64, ts: u64, body: &str) -> Vec<u8> {
    let canonical = canonicalize_lf(body);
    let body_bytes = canonical.as_bytes();
    let crc = crc32c::crc32c(body_bytes);
    let header = SnapshotHeader {
        v: SNAPSHOT_VERSION,
        seq,
        ts,
        len: body_bytes.len(),
        crc32c: format!("{crc:08x}"),
    };
    let json = serde_json::to_string(&header).expect("SnapshotHeader serialization is infallible");
    let mut out = Vec::with_capacity(json.len() + 10 + body_bytes.len());
    out.extend_from_slice(b"---\n");
    out.extend_from_slice(json.as_bytes());
    out.extend_from_slice(b"\n---\n");
    out.extend_from_slice(body_bytes);
    out
}

pub fn parse_snapshot(bytes: &[u8]) -> ParsedSnapshot {
    if bytes.is_empty() {
        return ParsedSnapshot::Corrupt {
            reason: "zero-byte snapshot".to_owned(),
        };
    }

    let Ok(text) = std::str::from_utf8(bytes) else {
        return ParsedSnapshot::Corrupt {
            reason: "invalid UTF-8".to_owned(),
        };
    };

    if let Some(after_open) = text.strip_prefix("---\n") {
        let Some(close_idx) = after_open.find("\n---\n") else {
            return ParsedSnapshot::Corrupt {
                reason: "unterminated front-matter header".to_owned(),
            };
        };
        let header_line = &after_open[..close_idx];
        let body = &after_open[close_idx + 5..];
        let header: SnapshotHeader = match serde_json::from_str(header_line) {
            Ok(h) => h,
            Err(e) => {
                return ParsedSnapshot::Corrupt {
                    reason: format!("malformed header json: {e}"),
                };
            }
        };
        if header.v != SNAPSHOT_VERSION {
            return ParsedSnapshot::Corrupt {
                reason: format!("unsupported snapshot version {}", header.v),
            };
        }
        if header.seq == 0 {
            return ParsedSnapshot::Corrupt {
                reason: "zero sequence number".to_owned(),
            };
        }
        if header.len != body.len() {
            return ParsedSnapshot::Corrupt {
                reason: format!(
                    "length mismatch: header={} actual={}",
                    header.len,
                    body.len()
                ),
            };
        }
        if body.len() > MAX_DOC_BYTES {
            return ParsedSnapshot::Corrupt {
                reason: format!("snapshot body exceeds MAX_DOC_BYTES ({})", body.len()),
            };
        }
        let actual_crc = format!("{:08x}", crc32c::crc32c(body.as_bytes()));
        if actual_crc != header.crc32c {
            return ParsedSnapshot::Corrupt {
                reason: format!(
                    "crc32c mismatch: header={} actual={actual_crc}",
                    header.crc32c
                ),
            };
        }
        return ParsedSnapshot::Valid {
            seq: header.seq,
            ts: header.ts,
            body: body.to_owned(),
        };
    }

    // Plain valid UTF-8 Markdown edited externally without envelope
    let body = canonicalize_lf(text);
    if body.len() > MAX_DOC_BYTES {
        return ParsedSnapshot::Corrupt {
            reason: format!("external markdown exceeds MAX_DOC_BYTES ({})", body.len()),
        };
    }
    ParsedSnapshot::ExternalMarkdown { body }
}

pub fn encode_wal_frame(seq: u64, ts: u64, body: &str) -> Result<Vec<u8>, usize> {
    let canonical = canonicalize_lf(body);
    let payload = canonical.as_bytes();
    if payload.len() > MAX_DOC_BYTES {
        return Err(payload.len());
    }
    let total = WAL_HEADER_LEN + payload.len() + WAL_TRAILER_LEN;
    let mut buf = Vec::with_capacity(total);
    buf.extend_from_slice(&WAL_MAGIC);
    buf.extend_from_slice(&WAL_VERSION.to_le_bytes());
    buf.extend_from_slice(&WAL_OP_FULL_SNAPSHOT.to_le_bytes());
    buf.extend_from_slice(&seq.to_le_bytes());
    buf.extend_from_slice(&ts.to_le_bytes());
    buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    let header_crc = crc32c::crc32c(&buf[0..28]);
    buf.extend_from_slice(&header_crc.to_le_bytes());
    buf.extend_from_slice(payload);
    let record_crc = crc32c::crc32c(&buf[0..(WAL_HEADER_LEN + payload.len())]);
    buf.extend_from_slice(&record_crc.to_le_bytes());
    Ok(buf)
}

/// Decodes sequential valid WAL frames, stopping cleanly at the first torn/corrupt frame.
pub fn decode_wal_stream(bytes: &[u8]) -> WalScanResult {
    let mut frames = Vec::new();
    let mut offset = 0usize;
    let mut last_seq = 0u64;
    let mut had_corruption = false;

    while offset < bytes.len() {
        if bytes.len() - offset < WAL_HEADER_LEN + WAL_TRAILER_LEN {
            had_corruption = true;
            break;
        }
        let hdr = &bytes[offset..offset + WAL_HEADER_LEN];
        if hdr[0..4] != WAL_MAGIC {
            had_corruption = true;
            break;
        }
        let stored_hdr_crc = u32::from_le_bytes(hdr[28..32].try_into().unwrap());
        let actual_hdr_crc = crc32c::crc32c(&hdr[0..28]);
        if stored_hdr_crc != actual_hdr_crc {
            had_corruption = true;
            break;
        }
        let version = u16::from_le_bytes(hdr[4..6].try_into().unwrap());
        let op_kind = u16::from_le_bytes(hdr[6..8].try_into().unwrap());
        let seq = u64::from_le_bytes(hdr[8..16].try_into().unwrap());
        let ts = u64::from_le_bytes(hdr[16..24].try_into().unwrap());
        let payload_len = u32::from_le_bytes(hdr[24..28].try_into().unwrap()) as usize;

        if version != WAL_VERSION
            || op_kind != WAL_OP_FULL_SNAPSHOT
            || seq == 0
            || seq <= last_seq
            || payload_len > MAX_DOC_BYTES
        {
            had_corruption = true;
            break;
        }

        let frame_len = match WAL_HEADER_LEN
            .checked_add(payload_len)
            .and_then(|v| v.checked_add(WAL_TRAILER_LEN))
        {
            Some(len) => len,
            None => {
                had_corruption = true;
                break;
            }
        };
        if bytes.len() - offset < frame_len {
            had_corruption = true;
            break;
        }

        let payload_start = offset + WAL_HEADER_LEN;
        let payload_end = payload_start + payload_len;
        let stored_rec_crc =
            u32::from_le_bytes(bytes[payload_end..payload_end + 4].try_into().unwrap());
        let actual_rec_crc = crc32c::crc32c(&bytes[offset..payload_end]);
        if stored_rec_crc != actual_rec_crc {
            had_corruption = true;
            break;
        }

        let Ok(body_str) = std::str::from_utf8(&bytes[payload_start..payload_end]) else {
            had_corruption = true;
            break;
        };

        frames.push(WalFrame {
            seq,
            ts,
            body: body_str.to_owned(),
        });
        last_seq = seq;
        offset += frame_len;
    }

    WalScanResult {
        frames,
        valid_end_offset: offset,
        had_corruption,
    }
}
