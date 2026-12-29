use uuid::Uuid;

/// Exact UUIDv5 namespace constants shared with the original Python implementation
/// so deterministic IDE/CLI/trajectory/fork UUIDs stay 100% stable across upgrades.
const SYNC_NS_IDE: Uuid = Uuid::from_u128(0xc2c44d8f_8b42_4c9d_9e77_2b4d9a3e1001);
const SYNC_NS_CLI: Uuid = Uuid::from_u128(0xc2c44d8f_8b42_4c9d_9e77_2b4d9a3e1002);
const SYNC_NS_TRAJ: Uuid = Uuid::from_u128(0xc2c44d8f_8b42_4c9d_9e77_2b4d9a3e1003);
const SYNC_NS_FORK: Uuid = Uuid::from_u128(0xc2c44d8f_8b42_4c9d_9e77_2b4d9a3e1004);

pub fn derive_ide_cid(cli_cid: &str) -> String {
    Uuid::new_v5(&SYNC_NS_IDE, cli_cid.as_bytes()).to_string()
}

pub fn derive_cli_cid(ide_cid: &str) -> String {
    Uuid::new_v5(&SYNC_NS_CLI, ide_cid.as_bytes()).to_string()
}

pub fn derive_traj_id(cid: &str) -> String {
    Uuid::new_v5(&SYNC_NS_TRAJ, cid.as_bytes()).to_string()
}

pub fn derive_fork_cid(kind: &str, base_id: &str, sig: &str) -> String {
    let input = format!("{kind}:{base_id}:{sig}");
    Uuid::new_v5(&SYNC_NS_FORK, input.as_bytes()).to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PbField {
    pub field_num: u64,
    pub wire_type: u8,
    pub raw: Vec<u8>,
}

pub fn encode_varint(mut n: u64, out: &mut Vec<u8>) {
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        if n != 0 {
            out.push(b | 0x80);
        } else {
            out.push(b);
            return;
        }
    }
}

pub fn decode_fields(buf: &[u8]) -> Result<Vec<PbField>, String> {
    let mut i = 0usize;
    let n = buf.len();
    let mut fields = Vec::new();
    while i < n {
        let mut key: u64 = 0;
        let mut shift: u32 = 0;
        loop {
            if i >= n {
                return Err("Truncated protobuf varint key".to_string());
            }
            let b = buf[i];
            i += 1;
            if shift < 64 {
                key |= ((b & 0x7f) as u64) << shift;
            }
            if (b & 0x80) == 0 {
                break;
            }
            shift = shift.saturating_add(7);
        }
        let field_num = key >> 3;
        let wire_type = (key & 7) as u8;
        let start = i;
        match wire_type {
            0 => {
                while i < n {
                    let b = buf[i];
                    i += 1;
                    if (b & 0x80) == 0 {
                        break;
                    }
                }
                fields.push(PbField {
                    field_num,
                    wire_type,
                    raw: buf[start..i].to_vec(),
                });
            }
            1 => {
                if i + 8 > n {
                    return Err("Truncated protobuf 64-bit field".to_string());
                }
                fields.push(PbField {
                    field_num,
                    wire_type,
                    raw: buf[i..i + 8].to_vec(),
                });
                i += 8;
            }
            2 => {
                let mut len: u64 = 0;
                let mut lshift: u32 = 0;
                loop {
                    if i >= n {
                        return Err("Truncated protobuf length varint".to_string());
                    }
                    let b = buf[i];
                    i += 1;
                    if lshift < 64 {
                        len |= ((b & 0x7f) as u64) << lshift;
                    }
                    if (b & 0x80) == 0 {
                        break;
                    }
                    lshift = lshift.saturating_add(7);
                }
                let len_usize =
                    usize::try_from(len).map_err(|_| "Protobuf length overflow".to_string())?;
                if i.checked_add(len_usize).is_none_or(|end| end > n) {
                    return Err("Truncated protobuf length-delimited field".to_string());
                }
                fields.push(PbField {
                    field_num,
                    wire_type,
                    raw: buf[i..i + len_usize].to_vec(),
                });
                i += len_usize;
            }
            5 => {
                if i + 4 > n {
                    return Err("Truncated protobuf 32-bit field".to_string());
                }
                fields.push(PbField {
                    field_num,
                    wire_type,
                    raw: buf[i..i + 4].to_vec(),
                });
                i += 4;
            }
            other => {
                return Err(format!("Unsupported protobuf wire type {other}"));
            }
        }
    }
    Ok(fields)
}

pub fn encode_fields(fields: &[PbField]) -> Vec<u8> {
    let mut out = Vec::new();
    for f in fields {
        encode_varint((f.field_num << 3) | (f.wire_type as u64), &mut out);
        if f.wire_type == 2 {
            encode_varint(f.raw.len() as u64, &mut out);
        }
        out.extend_from_slice(&f.raw);
    }
    out
}

pub fn set_trajectory_metadata_fields(
    blob: &[u8],
    project_id: Option<&str>,
    root_conversation_id: Option<&str>,
) -> Result<Vec<u8>, String> {
    let fields = decode_fields(blob)?;
    let mut out = Vec::with_capacity(fields.len() + 2);
    let mut replaced_pid = false;
    let mut replaced_root = false;
    let encoded_pid = project_id.filter(|s| !s.is_empty()).map(|s| s.as_bytes());
    let encoded_root = root_conversation_id
        .filter(|s| !s.is_empty())
        .map(|s| s.as_bytes());

    for f in fields {
        if let Some(pid) = encoded_pid
            && f.field_num == 18
            && f.wire_type == 2
        {
            out.push(PbField {
                field_num: 18,
                wire_type: 2,
                raw: pid.to_vec(),
            });
            replaced_pid = true;
            continue;
        }
        if let Some(root) = encoded_root
            && f.field_num == 6
            && f.wire_type == 2
        {
            out.push(PbField {
                field_num: 6,
                wire_type: 2,
                raw: root.to_vec(),
            });
            replaced_root = true;
            continue;
        }
        out.push(f);
    }
    if let Some(root) = encoded_root
        && !replaced_root
    {
        out.push(PbField {
            field_num: 6,
            wire_type: 2,
            raw: root.to_vec(),
        });
    }
    if let Some(pid) = encoded_pid
        && !replaced_pid
    {
        out.push(PbField {
            field_num: 18,
            wire_type: 2,
            raw: pid.to_vec(),
        });
    }
    Ok(encode_fields(&out))
}

pub fn rewrite_raw_summary(
    blob: &[u8],
    project_id: Option<&str>,
    clear_cli_source: bool,
    root_conversation_id: Option<&str>,
    trajectory_id: Option<&str>,
) -> Result<Vec<u8>, String> {
    let fields = decode_fields(blob)?;
    let mut out = Vec::with_capacity(fields.len());
    let encoded_traj = trajectory_id
        .filter(|s| !s.is_empty())
        .map(|s| s.as_bytes());

    for mut f in fields {
        if clear_cli_source && f.field_num == 20 && f.wire_type == 0 {
            continue;
        }
        if let Some(traj) = encoded_traj
            && f.field_num == 4
            && f.wire_type == 2
        {
            out.push(PbField {
                field_num: 4,
                wire_type: 2,
                raw: traj.to_vec(),
            });
            continue;
        }
        if (project_id.is_some_and(|s| !s.is_empty())
            || root_conversation_id.is_some_and(|s| !s.is_empty()))
            && f.field_num == 17
            && f.wire_type == 2
        {
            f.raw = set_trajectory_metadata_fields(&f.raw, project_id, root_conversation_id)?;
        }
        out.push(f);
    }
    Ok(encode_fields(&out))
}

/// Extract `file://...` workspace URIs embedded in length-delimited string fields of
/// a `trajectory_metadata_blob` (fallback when `conversation_summaries.db` is missing a row).
pub fn extract_file_uris_from_blob(blob: &[u8]) -> Vec<String> {
    fn walk(buf: &[u8], depth: usize, out: &mut Vec<String>) {
        if depth > 6 {
            return;
        }
        let Ok(fields) = decode_fields(buf) else {
            return;
        };
        for f in fields {
            if f.wire_type != 2 || f.raw.is_empty() {
                continue;
            }
            if f.raw.starts_with(b"file://") {
                if let Ok(s) = std::str::from_utf8(&f.raw)
                    && !s.bytes().any(|b| b < 0x20 || b == 0x7f)
                    && !out.iter().any(|u| u == s)
                {
                    out.push(s.to_string());
                }
            } else {
                walk(&f.raw, depth + 1, out);
            }
        }
    }
    let mut uris = Vec::new();
    walk(blob, 0, &mut uris);
    uris
}
