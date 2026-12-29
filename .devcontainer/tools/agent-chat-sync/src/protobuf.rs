use uuid::Uuid;

/// Exact UUIDv5 namespace constants shared with the original Python implementation
/// so deterministic IDE/CLI/trajectory/fork UUIDs stay 100% stable across upgrades.
const SYNC_NS_IDE: Uuid = Uuid::from_u128(0xc2c44d8f_8b42_4c9d_9e77_2b4d9a3e1001);
const SYNC_NS_CLI: Uuid = Uuid::from_u128(0xc2c44d8f_8b42_4c9d_9e77_2b4d9a3e1002);
const SYNC_NS_TRAJ: Uuid = Uuid::from_u128(0xc2c44d8f_8b42_4c9d_9e77_2b4d9a3e1003);
const SYNC_NS_FORK: Uuid = Uuid::from_u128(0xc2c44d8f_8b42_4c9d_9e77_2b4d9a3e1004);
const SYNC_NS_CONVERT: Uuid = Uuid::from_u128(0xc2c44d8f_8b42_4c9d_9e77_2b4d9a3e1005);
const SYNC_NS_LOGICAL: Uuid = Uuid::from_u128(0xc2c44d8f_8b42_4c9d_9e77_2b4d9a3e1006);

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

pub fn derive_logical_id(origin_family: &str, origin_native_id: &str) -> String {
    let input = format!("{origin_family}:{origin_native_id}");
    Uuid::new_v5(&SYNC_NS_LOGICAL, input.as_bytes()).to_string()
}

pub fn derive_converted_id(logical_id: &str, target_store_id: &str) -> String {
    let input = format!("{logical_id}:{target_store_id}");
    Uuid::new_v5(&SYNC_NS_CONVERT, input.as_bytes()).to_string()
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

pub fn decode_varint(raw: &[u8]) -> Option<u64> {
    let mut val: u64 = 0;
    let mut shift: u32 = 0;
    for &b in raw {
        if shift < 64 {
            val |= ((b & 0x7f) as u64) << shift;
        }
        if (b & 0x80) == 0 {
            return Some(val);
        }
        shift = shift.saturating_add(7);
    }
    None
}

fn varint_bytes(n: u64) -> Vec<u8> {
    let mut v = Vec::with_capacity(10);
    encode_varint(n, &mut v);
    v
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

#[derive(Debug, Default, Clone)]
pub struct RawSummaryPatch<'a> {
    pub project_id: Option<&'a str>,
    pub clear_cli_source: bool,
    pub root_conversation_id: Option<&'a str>,
    pub trajectory_id: Option<&'a str>,
    pub title: Option<&'a str>,
    pub step_count: Option<usize>,
    pub last_user_step_idx: Option<usize>,
    pub set_idle_status: bool,
}

pub fn rewrite_raw_summary_patch(
    blob: &[u8],
    patch: &RawSummaryPatch<'_>,
) -> Result<Vec<u8>, String> {
    let fields = decode_fields(blob)?;
    let mut out = Vec::with_capacity(fields.len() + 3);
    let encoded_traj = patch
        .trajectory_id
        .filter(|s| !s.is_empty())
        .map(|s| s.as_bytes());
    let encoded_title = patch.title.filter(|s| !s.is_empty()).map(|s| s.as_bytes());
    let mut seen_title = false;
    let mut seen_f15 = false;
    let mut seen_steps = false;
    let mut seen_last_user = false;

    for mut f in fields {
        if patch.clear_cli_source && f.field_num == 20 && f.wire_type == 0 {
            continue;
        }
        if patch.set_idle_status && matches!(f.field_num, 21 | 26) && f.wire_type == 0 {
            continue;
        }
        if patch.set_idle_status && f.field_num == 5 && f.wire_type == 0 {
            out.push(PbField {
                field_num: 5,
                wire_type: 0,
                raw: varint_bytes(1),
            });
            continue;
        }
        if let Some(title_bytes) = encoded_title {
            if f.field_num == 1 && f.wire_type == 2 {
                out.push(PbField {
                    field_num: 1,
                    wire_type: 2,
                    raw: title_bytes.to_vec(),
                });
                seen_title = true;
                continue;
            }
            if f.field_num == 15 && f.wire_type == 2 {
                if let Ok(subfields) = decode_fields(&f.raw) {
                    let mut sub_out = Vec::with_capacity(subfields.len() + 1);
                    let mut replaced_sub_title = false;
                    for sf in subfields {
                        if sf.field_num == 1 && sf.wire_type == 2 {
                            sub_out.push(PbField {
                                field_num: 1,
                                wire_type: 2,
                                raw: title_bytes.to_vec(),
                            });
                            replaced_sub_title = true;
                        } else {
                            sub_out.push(sf);
                        }
                    }
                    if !replaced_sub_title {
                        sub_out.insert(
                            0,
                            PbField {
                                field_num: 1,
                                wire_type: 2,
                                raw: title_bytes.to_vec(),
                            },
                        );
                    }
                    f.raw = encode_fields(&sub_out);
                } else {
                    f.raw = encode_fields(&[PbField {
                        field_num: 1,
                        wire_type: 2,
                        raw: title_bytes.to_vec(),
                    }]);
                }
                seen_f15 = true;
                out.push(f);
                continue;
            }
        }
        if let Some(sc) = patch.step_count
            && f.field_num == 2
            && f.wire_type == 0
        {
            out.push(PbField {
                field_num: 2,
                wire_type: 0,
                raw: varint_bytes(sc as u64),
            });
            seen_steps = true;
            continue;
        }
        if f.field_num == 16 && f.wire_type == 0 {
            if let Some(lu) = patch.last_user_step_idx {
                out.push(PbField {
                    field_num: 16,
                    wire_type: 0,
                    raw: varint_bytes(lu as u64),
                });
                seen_last_user = true;
                continue;
            }
            if let Some(sc) = patch.step_count
                && sc > 0
                && decode_varint(&f.raw).is_some_and(|v| v >= sc as u64)
            {
                out.push(PbField {
                    field_num: 16,
                    wire_type: 0,
                    raw: varint_bytes((sc - 1) as u64),
                });
                seen_last_user = true;
                continue;
            }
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
        if (patch.project_id.is_some_and(|s| !s.is_empty())
            || patch.root_conversation_id.is_some_and(|s| !s.is_empty()))
            && f.field_num == 17
            && f.wire_type == 2
        {
            f.raw = set_trajectory_metadata_fields(
                &f.raw,
                patch.project_id,
                patch.root_conversation_id,
            )?;
        }
        out.push(f);
    }

    if let Some(title_bytes) = encoded_title {
        if !seen_title {
            out.insert(
                0,
                PbField {
                    field_num: 1,
                    wire_type: 2,
                    raw: title_bytes.to_vec(),
                },
            );
        }
        if !seen_f15 {
            out.push(PbField {
                field_num: 15,
                wire_type: 2,
                raw: encode_fields(&[PbField {
                    field_num: 1,
                    wire_type: 2,
                    raw: title_bytes.to_vec(),
                }]),
            });
        }
    }
    if let Some(sc) = patch.step_count
        && !seen_steps
    {
        out.push(PbField {
            field_num: 2,
            wire_type: 0,
            raw: varint_bytes(sc as u64),
        });
    }
    if let Some(lu) = patch.last_user_step_idx
        && !seen_last_user
    {
        out.push(PbField {
            field_num: 16,
            wire_type: 0,
            raw: varint_bytes(lu as u64),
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
    rewrite_raw_summary_patch(
        blob,
        &RawSummaryPatch {
            project_id,
            clear_cli_source,
            root_conversation_id,
            trajectory_id,
            ..Default::default()
        },
    )
}

/// Extract the originating Antigravity `cascade_id` recorded in a step's metadata
/// (`metadata` field 20 -> field 4, falling back to `step_payload` field 5 -> field 20 -> field 4).
pub fn extract_step_cascade_id(meta_blob: &[u8], payload_blob: &[u8]) -> Option<String> {
    fn from_meta(buf: &[u8]) -> Option<String> {
        if buf.is_empty() {
            return None;
        }
        let fields = decode_fields(buf).ok()?;
        for f in fields {
            if f.field_num == 20 && f.wire_type == 2 {
                let sub = decode_fields(&f.raw).ok()?;
                for sf in sub {
                    if sf.field_num == 4 && sf.wire_type == 2 {
                        let s = std::str::from_utf8(&sf.raw).ok()?.trim();
                        if !s.is_empty() {
                            return Some(s.to_string());
                        }
                    }
                }
            }
        }
        None
    }

    if let Some(cid) = from_meta(meta_blob) {
        return Some(cid);
    }
    if !payload_blob.is_empty()
        && let Ok(fields) = decode_fields(payload_blob)
    {
        for f in fields {
            if f.field_num == 5
                && f.wire_type == 2
                && let Some(cid) = from_meta(&f.raw)
            {
                return Some(cid);
            }
        }
    }
    None
}

/// Extract step timestamp seconds from `steps.metadata` field 1 (`Timestamp { seconds, nanos }`).
pub fn extract_step_timestamp_secs(meta_blob: &[u8]) -> Option<f64> {
    if meta_blob.is_empty() {
        return None;
    }
    let fields = decode_fields(meta_blob).ok()?;
    for f in fields {
        if f.field_num == 1 && f.wire_type == 2 {
            let sub = decode_fields(&f.raw).ok()?;
            let mut secs: Option<u64> = None;
            let mut nanos: u64 = 0;
            for sf in sub {
                if sf.field_num == 1 && sf.wire_type == 0 {
                    secs = decode_varint(&sf.raw);
                } else if sf.field_num == 2 && sf.wire_type == 0 {
                    nanos = decode_varint(&sf.raw).unwrap_or(0);
                }
            }
            if let Some(s) = secs {
                return Some(s as f64 + (nanos as f64) / 1_000_000_000.0);
            }
        }
    }
    None
}

/// Extract plain user prompt text from an Antigravity `step_type = 14` (`USER_INPUT`) protobuf payload.
pub fn extract_step_user_text(payload: &[u8]) -> Option<String> {
    let fields = decode_fields(payload).ok()?;
    for f in fields {
        if f.field_num == 19 && f.wire_type == 2 {
            let sub = decode_fields(&f.raw).ok()?;
            for sf in &sub {
                if sf.field_num == 2
                    && sf.wire_type == 2
                    && let Ok(s) = std::str::from_utf8(&sf.raw)
                    && !s.trim().is_empty()
                {
                    return Some(s.to_string());
                }
            }
            let mut items = Vec::new();
            for sf in &sub {
                if sf.field_num == 3
                    && sf.wire_type == 2
                    && let Ok(item_fields) = decode_fields(&sf.raw)
                {
                    for it in item_fields {
                        if it.field_num == 1
                            && it.wire_type == 2
                            && let Ok(s) = std::str::from_utf8(&it.raw)
                            && !s.trim().is_empty()
                        {
                            items.push(s.to_string());
                        }
                    }
                }
            }
            if !items.is_empty() {
                return Some(items.join("\n"));
            }
        }
    }
    None
}

/// Extract plain assistant response text from an Antigravity `step_type = 15` (`PLANNER_RESPONSE`) protobuf payload.
pub fn extract_step_planner_text(payload: &[u8]) -> Option<String> {
    let fields = decode_fields(payload).ok()?;
    for f in fields {
        if f.field_num == 20 && f.wire_type == 2 {
            let sub = decode_fields(&f.raw).ok()?;
            let mut f8: Option<String> = None;
            let mut f1: Option<String> = None;
            for sf in sub {
                if sf.wire_type == 2
                    && let Ok(s) = std::str::from_utf8(&sf.raw)
                    && !s.trim().is_empty()
                {
                    if sf.field_num == 8 {
                        f8 = Some(s.to_string());
                    } else if sf.field_num == 1 {
                        f1 = Some(s.to_string());
                    }
                }
            }
            if let Some(s) = f8.or(f1) {
                return Some(s);
            }
        }
    }
    None
}

fn build_timestamp_pb(epoch_secs: u64) -> Vec<u8> {
    encode_fields(&[
        PbField {
            field_num: 1,
            wire_type: 0,
            raw: varint_bytes(epoch_secs),
        },
        PbField {
            field_num: 2,
            wire_type: 0,
            raw: varint_bytes(0),
        },
    ])
}

/// Build an Antigravity `steps.metadata` protobuf blob (`f1 = timestamp`, `f20 = {f1 = traj_id, f4 = cascade_id}`).
pub fn build_antigravity_step_meta(
    trajectory_id: &str,
    cascade_id: &str,
    epoch_secs: u64,
) -> Vec<u8> {
    let ts = build_timestamp_pb(epoch_secs);
    let source_meta = encode_fields(&[
        PbField {
            field_num: 1,
            wire_type: 2,
            raw: trajectory_id.as_bytes().to_vec(),
        },
        PbField {
            field_num: 4,
            wire_type: 2,
            raw: cascade_id.as_bytes().to_vec(),
        },
    ]);
    encode_fields(&[
        PbField {
            field_num: 1,
            wire_type: 2,
            raw: ts,
        },
        PbField {
            field_num: 20,
            wire_type: 2,
            raw: source_meta,
        },
    ])
}

/// Build an Antigravity `step_type = 14` (`USER_INPUT`) protobuf payload.
pub fn build_antigravity_user_step_payload(step_meta: &[u8], text: &str) -> Vec<u8> {
    let item = encode_fields(&[PbField {
        field_num: 1,
        wire_type: 2,
        raw: text.as_bytes().to_vec(),
    }]);
    let user_input = encode_fields(&[
        PbField {
            field_num: 2,
            wire_type: 2,
            raw: text.as_bytes().to_vec(),
        },
        PbField {
            field_num: 3,
            wire_type: 2,
            raw: item,
        },
    ]);
    encode_fields(&[
        PbField {
            field_num: 1,
            wire_type: 0,
            raw: varint_bytes(14),
        },
        PbField {
            field_num: 4,
            wire_type: 0,
            raw: varint_bytes(3),
        },
        PbField {
            field_num: 5,
            wire_type: 2,
            raw: step_meta.to_vec(),
        },
        PbField {
            field_num: 19,
            wire_type: 2,
            raw: user_input,
        },
    ])
}

/// Build an Antigravity `step_type = 15` (`PLANNER_RESPONSE`) protobuf payload.
pub fn build_antigravity_planner_step_payload(step_meta: &[u8], text: &str) -> Vec<u8> {
    let planner = encode_fields(&[
        PbField {
            field_num: 1,
            wire_type: 2,
            raw: text.as_bytes().to_vec(),
        },
        PbField {
            field_num: 8,
            wire_type: 2,
            raw: text.as_bytes().to_vec(),
        },
        PbField {
            field_num: 12,
            wire_type: 0,
            raw: varint_bytes(2),
        },
    ]);
    encode_fields(&[
        PbField {
            field_num: 1,
            wire_type: 0,
            raw: varint_bytes(15),
        },
        PbField {
            field_num: 4,
            wire_type: 0,
            raw: varint_bytes(3),
        },
        PbField {
            field_num: 5,
            wire_type: 2,
            raw: step_meta.to_vec(),
        },
        PbField {
            field_num: 20,
            wire_type: 2,
            raw: planner,
        },
    ])
}

/// Build `trajectory_metadata_blob` (`f1 = {f1 = ws_uri}`, `f2 = created_ts`, `f6 = cid`, `f7 = ws_uri`, `f18 = project_id`).
pub fn build_antigravity_trajectory_metadata_blob(
    cascade_id: &str,
    workspace_uri: &str,
    project_id: &str,
    created_epoch: u64,
) -> Vec<u8> {
    let mut fields = Vec::new();
    if !workspace_uri.is_empty() {
        fields.push(PbField {
            field_num: 1,
            wire_type: 2,
            raw: encode_fields(&[PbField {
                field_num: 1,
                wire_type: 2,
                raw: workspace_uri.as_bytes().to_vec(),
            }]),
        });
    }
    fields.push(PbField {
        field_num: 2,
        wire_type: 2,
        raw: build_timestamp_pb(created_epoch),
    });
    fields.push(PbField {
        field_num: 6,
        wire_type: 2,
        raw: cascade_id.as_bytes().to_vec(),
    });
    if !workspace_uri.is_empty() {
        fields.push(PbField {
            field_num: 7,
            wire_type: 2,
            raw: workspace_uri.as_bytes().to_vec(),
        });
    }
    if !project_id.is_empty() {
        fields.push(PbField {
            field_num: 18,
            wire_type: 2,
            raw: project_id.as_bytes().to_vec(),
        });
    }
    encode_fields(&fields)
}

/// Build `raw_summary` protobuf matching Antigravity's `conversation_summaries.raw_summary` & `agyhub_summaries_proto.pb`.
pub fn build_antigravity_raw_summary(
    title: &str,
    step_count: usize,
    trajectory_id: &str,
    created_epoch: u64,
    modified_epoch: u64,
    last_user_step_idx: usize,
    trajectory_meta_blob: &[u8],
) -> Vec<u8> {
    let created_ts = build_timestamp_pb(created_epoch);
    let modified_ts = build_timestamp_pb(modified_epoch);
    let title_box = encode_fields(&[PbField {
        field_num: 1,
        wire_type: 2,
        raw: title.as_bytes().to_vec(),
    }]);
    encode_fields(&[
        PbField {
            field_num: 1,
            wire_type: 2,
            raw: title.as_bytes().to_vec(),
        },
        PbField {
            field_num: 2,
            wire_type: 0,
            raw: varint_bytes(step_count as u64),
        },
        PbField {
            field_num: 3,
            wire_type: 2,
            raw: modified_ts.clone(),
        },
        PbField {
            field_num: 4,
            wire_type: 2,
            raw: trajectory_id.as_bytes().to_vec(),
        },
        PbField {
            field_num: 5,
            wire_type: 0,
            raw: varint_bytes(1),
        },
        PbField {
            field_num: 7,
            wire_type: 2,
            raw: created_ts,
        },
        PbField {
            field_num: 10,
            wire_type: 2,
            raw: modified_ts,
        },
        PbField {
            field_num: 15,
            wire_type: 2,
            raw: title_box,
        },
        PbField {
            field_num: 16,
            wire_type: 0,
            raw: varint_bytes(last_user_step_idx as u64),
        },
        PbField {
            field_num: 17,
            wire_type: 2,
            raw: trajectory_meta_blob.to_vec(),
        },
    ])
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
