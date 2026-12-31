//! Pure-Rust, zero-dependency read-only parser for osu!lazer's `client.realm` (Realm T-DB format 20..25).
//! Extracts BeatmapSets, Beatmaps, BeatmapMetadata, RealmNamedFileUsage, File hashes, Rulesets, and Authors
//! directly from `client.realm` in ~30-60ms without scanning tens of thousands of hashed files on disk.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

struct RealmFile<'a> {
    data: &'a [u8],
}

#[derive(Clone, Copy)]
struct NodeHdr {
    size: usize,
    is_inner: bool,
    has_refs: bool,
    ctx: bool,
    wscheme: u8,
    wtype: u8,
}

impl<'a> RealmFile<'a> {
    fn new(data: &'a [u8]) -> Result<Self, String> {
        if data.len() < 24 {
            return Err("client.realm too small".into());
        }
        if &data[16..20] != b"T-DB" {
            return Err("Invalid Realm magic (expected T-DB)".into());
        }
        Ok(Self { data })
    }

    fn root_ref(&self) -> usize {
        let top0 = u64::from_le_bytes(self.data[0..8].try_into().unwrap()) as usize;
        let top1 = u64::from_le_bytes(self.data[8..16].try_into().unwrap()) as usize;
        if (self.data[23] & 1) != 0 { top1 } else { top0 }
    }

    fn hdr(&self, r: usize) -> Option<NodeHdr> {
        if r == 0 || r + 8 > self.data.len() {
            return None;
        }
        let b = &self.data[r..r + 8];
        if &b[0..4] != b"AAAA" {
            return None;
        }
        let flags = b[4];
        let size = ((b[5] as usize) << 16) | ((b[6] as usize) << 8) | (b[7] as usize);
        Some(NodeHdr {
            size,
            is_inner: (flags & 0x80) != 0,
            has_refs: (flags & 0x40) != 0,
            ctx: (flags & 0x20) != 0,
            wscheme: (flags >> 3) & 3,
            wtype: flags & 7,
        })
    }

    fn read_u64_array(&self, r: usize, fallback_len: usize) -> Vec<u64> {
        if r == 0 {
            return vec![0; fallback_len];
        }
        let Some(h) = self.hdr(r) else {
            return vec![0; fallback_len];
        };
        if h.wscheme != 0 || h.wtype == 0 {
            return vec![0; h.size];
        }
        let bits = 1usize << (h.wtype - 1);
        let base = r + 8;
        let mut out = Vec::with_capacity(h.size);
        match bits {
            8 => {
                if base + h.size > self.data.len() { return out; }
                for i in 0..h.size {
                    out.push(self.data[base + i] as u64);
                }
            }
            16 => {
                if base + h.size * 2 > self.data.len() { return out; }
                for i in 0..h.size {
                    let o = base + i * 2;
                    out.push(u16::from_le_bytes([self.data[o], self.data[o + 1]]) as u64);
                }
            }
            32 => {
                if base + h.size * 4 > self.data.len() { return out; }
                for i in 0..h.size {
                    let o = base + i * 4;
                    out.push(u32::from_le_bytes(self.data[o..o + 4].try_into().unwrap()) as u64);
                }
            }
            64 => {
                if base + h.size * 8 > self.data.len() { return out; }
                for i in 0..h.size {
                    let o = base + i * 8;
                    out.push(u64::from_le_bytes(self.data[o..o + 8].try_into().unwrap()));
                }
            }
            1 | 2 | 4 => {
                let mask = (1u64 << bits) - 1;
                for i in 0..h.size {
                    let bitpos = i * bits;
                    let byte_idx = base + (bitpos >> 3);
                    if byte_idx >= self.data.len() { break; }
                    let val = ((self.data[byte_idx] as u64) >> (bitpos & 7)) & mask;
                    out.push(val);
                }
            }
            _ => {}
        }
        out
    }

    fn read_i64_array(&self, r: usize, fallback_len: usize) -> Vec<i64> {
        if r == 0 {
            return vec![0; fallback_len];
        }
        let Some(h) = self.hdr(r) else {
            return vec![0; fallback_len];
        };
        if h.wscheme != 0 || h.wtype == 0 {
            return vec![0; h.size];
        }
        let bits = 1usize << (h.wtype - 1);
        let base = r + 8;
        let mut out = Vec::with_capacity(h.size);
        match bits {
            8 => {
                if base + h.size > self.data.len() { return out; }
                for i in 0..h.size {
                    out.push((self.data[base + i] as i8) as i64);
                }
            }
            16 => {
                if base + h.size * 2 > self.data.len() { return out; }
                for i in 0..h.size {
                    let o = base + i * 2;
                    out.push(i16::from_le_bytes([self.data[o], self.data[o + 1]]) as i64);
                }
            }
            32 => {
                if base + h.size * 4 > self.data.len() { return out; }
                for i in 0..h.size {
                    let o = base + i * 4;
                    out.push(i32::from_le_bytes(self.data[o..o + 4].try_into().unwrap()) as i64);
                }
            }
            64 => {
                if base + h.size * 8 > self.data.len() { return out; }
                for i in 0..h.size {
                    let o = base + i * 8;
                    out.push(i64::from_le_bytes(self.data[o..o + 8].try_into().unwrap()));
                }
            }
            1 | 2 | 4 => {
                let mask = (1u64 << bits) - 1;
                for i in 0..h.size {
                    let bitpos = i * bits;
                    let byte_idx = base + (bitpos >> 3);
                    if byte_idx >= self.data.len() { break; }
                    let val = ((self.data[byte_idx] as u64) >> (bitpos & 7)) & mask;
                    out.push(val as i64);
                }
            }
            _ => {}
        }
        out
    }

    fn read_bptree_u64(&self, r: usize) -> Vec<u64> {
        if r == 0 {
            return Vec::new();
        }
        let Some(h) = self.hdr(r) else {
            return Vec::new();
        };
        if h.is_inner {
            let refs = self.read_u64_array(r, 0);
            let mut out = Vec::new();
            let child_count = refs.len().saturating_sub(1);
            for &child in &refs[..child_count] {
                if child != 0 && (child & 1) == 0 {
                    out.extend(self.read_bptree_u64(child as usize));
                }
            }
            out
        } else {
            self.read_u64_array(r, 0)
        }
    }

    fn read_f64_array(&self, r: usize, fallback_len: usize) -> Vec<f64> {
        if r == 0 {
            return vec![0.0; fallback_len];
        }
        let Some(h) = self.hdr(r) else {
            return vec![0.0; fallback_len];
        };
        let count = match h.wscheme {
            1 => h.size,
            2 => h.size / 8,
            _ => return vec![0.0; fallback_len],
        };
        let base = r + 8;
        if base + count * 8 > self.data.len() {
            return vec![0.0; fallback_len];
        }
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let o = base + i * 8;
            out.push(f64::from_le_bytes(self.data[o..o + 8].try_into().unwrap()));
        }
        out
    }

    fn read_string_array(&self, r: usize, fallback_len: usize) -> Vec<Option<String>> {
        if r == 0 {
            return vec![None; fallback_len];
        }
        let Some(h) = self.hdr(r) else {
            return vec![None; fallback_len];
        };
        if h.wscheme == 1 {
            let width = if h.wtype > 0 { 1usize << (h.wtype - 1) } else { 0 };
            if width == 0 {
                return vec![Some(String::new()); h.size];
            }
            let base = r + 8;
            if base + h.size * width > self.data.len() {
                return vec![None; fallback_len];
            }
            let mut out = Vec::with_capacity(h.size);
            for i in 0..h.size {
                let chunk = &self.data[base + i * width..base + (i + 1) * width];
                let pad = chunk[width - 1] as usize;
                if pad >= width {
                    out.push(None);
                } else {
                    let slen = width - 1 - pad;
                    out.push(Some(String::from_utf8_lossy(&chunk[..slen]).into_owned()));
                }
            }
            return out;
        }
        if h.wscheme == 0 && h.has_refs && h.ctx {
            let refs = self.read_u64_array(r, 0);
            let mut out = Vec::with_capacity(refs.len());
            for br in refs {
                if br == 0 {
                    out.push(None);
                } else if let Some(bh) = self.hdr(br as usize) {
                    let start = br as usize + 8;
                    let end = (start + bh.size).min(self.data.len());
                    let mut slice = &self.data[start..end];
                    if slice.last() == Some(&0) {
                        slice = &slice[..slice.len() - 1];
                    }
                    out.push(Some(String::from_utf8_lossy(slice).into_owned()));
                } else {
                    out.push(None);
                }
            }
            return out;
        }
        if h.wscheme == 0 && h.has_refs {
            let refs = self.read_u64_array(r, 0);
            if refs.len() < 2 {
                return vec![None; fallback_len];
            }
            let offs = self.read_u64_array(refs[0] as usize, 0);
            let Some(bh) = self.hdr(refs[1] as usize) else {
                return vec![None; fallback_len];
            };
            let bstart = refs[1] as usize + 8;
            let bend = (bstart + bh.size).min(self.data.len());
            let blob = &self.data[bstart..bend];
            let nulls = if refs.len() >= 3 && refs[2] != 0 {
                Some(self.read_u64_array(refs[2] as usize, 0))
            } else {
                None
            };
            let mut out = Vec::with_capacity(offs.len());
            let mut prev = 0usize;
            for (idx, &end_u64) in offs.iter().enumerate() {
                let end = (end_u64 as usize).min(blob.len());
                if let Some(ref ns) = nulls {
                    if idx < ns.len() && ns[idx] != 0 {
                        out.push(None);
                        prev = end;
                        continue;
                    }
                }
                if end <= prev {
                    out.push(if nulls.is_none() { None } else { Some(String::new()) });
                } else {
                    let mut slice = &blob[prev..end];
                    if slice.last() == Some(&0) {
                        slice = &slice[..slice.len() - 1];
                    }
                    out.push(Some(String::from_utf8_lossy(slice).into_owned()));
                }
                prev = end;
            }
            return out;
        }
        vec![None; fallback_len]
    }

    fn walk_clusters(&self, r: usize, base_key: u64, out: &mut Vec<(Vec<u64>, Vec<u64>)>) {
        if r == 0 {
            return;
        }
        let Some(h) = self.hdr(r) else {
            return;
        };
        let arr = self.read_u64_array(r, 0);
        if arr.is_empty() {
            return;
        }
        if h.is_inner {
            if arr.len() < 3 {
                return;
            }
            let key_offsets = self.read_u64_array(arr[0] as usize, 0);
            for (c_idx, &c_ref) in arr[3..].iter().enumerate() {
                let offset = key_offsets.get(c_idx).copied().unwrap_or(0);
                self.walk_clusters(c_ref as usize, base_key.saturating_add(offset), out);
            }
        } else {
            let ks = arr[0];
            let keys = if (ks & 1) != 0 {
                let n = (ks >> 1) as usize;
                (0..n).map(|i| base_key + i as u64).collect()
            } else {
                self.read_u64_array(ks as usize, 0)
                    .into_iter()
                    .map(|d| base_key + d)
                    .collect()
            };
            out.push((keys, arr));
        }
    }

    fn get_table(
        &self,
        table_names: &[Option<String>],
        table_refs: &[u64],
        name: &str,
    ) -> Option<(HashMap<String, usize>, Vec<(Vec<u64>, Vec<u64>)>)> {
        let idx = table_names
            .iter()
            .position(|n| n.as_deref() == Some(name))?;
        let t_ref = *table_refs.get(idx)? as usize;
        let t_arr = self.read_u64_array(t_ref, 0);
        if t_arr.len() < 3 {
            return None;
        }
        let spec = self.read_u64_array(t_arr[0] as usize, 0);
        if spec.len() < 6 {
            return None;
        }
        let col_names = self.read_string_array(spec[1] as usize, 0);
        let col_keys = self.read_u64_array(spec[5] as usize, 0);
        let mut col_map = HashMap::with_capacity(col_names.len());
        for (ci, cname_opt) in col_names.into_iter().enumerate() {
            if let (Some(cname), Some(&ck)) = (cname_opt, col_keys.get(ci)) {
                col_map.insert(cname, 1 + ((ck & 0xFFFF) as usize));
            }
        }
        let mut clusters = Vec::new();
        self.walk_clusters(t_arr[2] as usize, 0, &mut clusters);
        Some((col_map, clusters))
    }
}

fn lazer_hash_path(files_root: &Path, hash: &str) -> Option<PathBuf> {
    if hash.len() < 2 {
        return None;
    }
    let p = files_root.join(&hash[0..1]).join(&hash[0..2]).join(hash);
    if p.exists() {
        Some(p)
    } else {
        None
    }
}

fn col_ref(leaf: &[u64], col_map: &HashMap<String, usize>, col: &str) -> usize {
    col_map
        .get(col)
        .and_then(|&slot| leaf.get(slot))
        .copied()
        .unwrap_or(0) as usize
}

/// Read all active BeatmapSets directly from `client.realm` and return SOSU song JSON objects.
pub fn scan_lazer_realm(lazer_dir: &Path, files_root: &Path) -> Result<Vec<Value>, String> {
    let realm_path = lazer_dir.join("client.realm");
    let data =
        std::fs::read(&realm_path).map_err(|e| format!("Failed to read client.realm: {}", e))?;
    scan_realm_data(&data, files_root)
}

fn scan_realm_data(data: &[u8], files_root: &Path) -> Result<Vec<Value>, String> {
    let rf = RealmFile::new(data)?;

    let top = rf.read_u64_array(rf.root_ref(), 0);
    if top.len() < 2 {
        return Err("Invalid Realm root array".into());
    }
    let table_names = rf.read_string_array(top[0] as usize, 0);
    let table_refs = rf.read_u64_array(top[1] as usize, 0);

    // 1. class_File: obj_key -> sha256 hash
    let (cm_file, cls_file) = rf
        .get_table(&table_names, &table_refs, "class_File")
        .ok_or("Missing class_File table")?;
    let mut file_map: HashMap<u64, String> = HashMap::new();
    for (keys, leaf) in cls_file {
        let hashes = rf.read_string_array(col_ref(&leaf, &cm_file, "Hash"), keys.len());
        for (k, h) in keys.into_iter().zip(hashes) {
            if let Some(h) = h {
                if !h.is_empty() {
                    file_map.insert(k, h);
                }
            }
        }
    }

    // 2. class_RealmNamedFileUsage: obj_key -> (file_obj_key, filename)
    // Single-link columns in Realm store (target_obj_key + 1) with 0 = null.
    let (cm_rnfu, cls_rnfu) = rf
        .get_table(&table_names, &table_refs, "class_RealmNamedFileUsage")
        .ok_or("Missing class_RealmNamedFileUsage table")?;
    let mut rnfu_map: HashMap<u64, (u64, String)> = HashMap::new();
    for (keys, leaf) in cls_rnfu {
        let n = keys.len();
        let fkeys = rf.read_u64_array(col_ref(&leaf, &cm_rnfu, "File"), n);
        let fnames = rf.read_string_array(col_ref(&leaf, &cm_rnfu, "Filename"), n);
        for (i, k) in keys.into_iter().enumerate() {
            let raw_fk = fkeys.get(i).copied().unwrap_or(0);
            if raw_fk == 0 {
                continue;
            }
            let fk = raw_fk - 1;
            let fname = fnames
                .get(i)
                .and_then(|s| s.clone())
                .unwrap_or_default();
            rnfu_map.insert(k, (fk, fname));
        }
    }

    // 3. Optional class_RealmUser: obj_key -> Username
    let mut user_map: HashMap<u64, String> = HashMap::new();
    if let Some((cm_user, cls_user)) = rf.get_table(&table_names, &table_refs, "class_RealmUser") {
        for (keys, leaf) in cls_user {
            let n = keys.len();
            let unames = rf.read_string_array(col_ref(&leaf, &cm_user, "Username"), n);
            for (i, k) in keys.into_iter().enumerate() {
                if let Some(Some(u)) = unames.get(i) {
                    if !u.is_empty() {
                        user_map.insert(k, u.clone());
                    }
                }
            }
        }
    }

    // 4. Optional class_Ruleset: obj_key -> OnlineID (0=osu, 1=taiko, 2=catch, 3=mania)
    let mut ruleset_map: HashMap<u64, i64> = HashMap::new();
    if let Some((cm_rs, cls_rs)) = rf.get_table(&table_names, &table_refs, "class_Ruleset") {
        for (keys, leaf) in cls_rs {
            let n = keys.len();
            let oids = rf.read_i64_array(col_ref(&leaf, &cm_rs, "OnlineID"), n);
            for (i, k) in keys.into_iter().enumerate() {
                ruleset_map.insert(k, oids.get(i).copied().unwrap_or(0));
            }
        }
    }

    // 5. class_BeatmapMetadata: obj_key -> metadata
    struct MetaRow {
        title: String,
        title_unicode: Option<String>,
        artist: String,
        artist_unicode: Option<String>,
        creator: Option<String>,
        audio_file: String,
        bg_file: String,
    }
    let (cm_meta, cls_meta) = rf
        .get_table(&table_names, &table_refs, "class_BeatmapMetadata")
        .ok_or("Missing class_BeatmapMetadata table")?;
    let mut meta_map: HashMap<u64, MetaRow> = HashMap::new();
    for (keys, leaf) in cls_meta {
        let n = keys.len();
        let titles = rf.read_string_array(col_ref(&leaf, &cm_meta, "Title"), n);
        let titles_u = rf.read_string_array(col_ref(&leaf, &cm_meta, "TitleUnicode"), n);
        let artists = rf.read_string_array(col_ref(&leaf, &cm_meta, "Artist"), n);
        let artists_u = rf.read_string_array(col_ref(&leaf, &cm_meta, "ArtistUnicode"), n);
        let authors = rf.read_u64_array(col_ref(&leaf, &cm_meta, "Author"), n);
        let audios = rf.read_string_array(col_ref(&leaf, &cm_meta, "AudioFile"), n);
        let bgs = rf.read_string_array(col_ref(&leaf, &cm_meta, "BackgroundFile"), n);
        for (i, k) in keys.into_iter().enumerate() {
            let author_key = authors.get(i).copied().unwrap_or(0);
            let creator = if author_key > 0 {
                user_map.get(&(author_key - 1)).cloned()
            } else {
                None
            };
            meta_map.insert(
                k,
                MetaRow {
                    title: titles.get(i).and_then(|s| s.clone()).unwrap_or_default(),
                    title_unicode: titles_u.get(i).and_then(|s| s.clone()).filter(|s| !s.trim().is_empty()),
                    artist: artists.get(i).and_then(|s| s.clone()).unwrap_or_default(),
                    artist_unicode: artists_u.get(i).and_then(|s| s.clone()).filter(|s| !s.trim().is_empty()),
                    creator,
                    audio_file: audios.get(i).and_then(|s| s.clone()).unwrap_or_default(),
                    bg_file: bgs.get(i).and_then(|s| s.clone()).unwrap_or_default(),
                },
            );
        }
    }

    // 6. class_Beatmap: obj_key -> beatmap row
    struct BeatmapRow {
        meta_key: Option<u64>,
        online_id: i64,
        length_ms: f64,
        bpm: f64,
        star_rating: f64,
        diff_name: String,
        hash: String,
        mode: i64,
    }
    let (cm_bm, cls_bm) = rf
        .get_table(&table_names, &table_refs, "class_Beatmap")
        .ok_or("Missing class_Beatmap table")?;
    let mut bm_map: HashMap<u64, BeatmapRow> = HashMap::new();
    for (keys, leaf) in cls_bm {
        let n = keys.len();
        let mkeys = rf.read_u64_array(col_ref(&leaf, &cm_bm, "Metadata"), n);
        let rkeys = rf.read_u64_array(col_ref(&leaf, &cm_bm, "Ruleset"), n);
        let oids = rf.read_i64_array(col_ref(&leaf, &cm_bm, "OnlineID"), n);
        let lens = rf.read_f64_array(col_ref(&leaf, &cm_bm, "Length"), n);
        let bpms = rf.read_f64_array(col_ref(&leaf, &cm_bm, "BPM"), n);
        let srs = rf.read_f64_array(col_ref(&leaf, &cm_bm, "StarRating"), n);
        let diffs = rf.read_string_array(col_ref(&leaf, &cm_bm, "DifficultyName"), n);
        let hashes = rf.read_string_array(col_ref(&leaf, &cm_bm, "Hash"), n);
        for (i, k) in keys.into_iter().enumerate() {
            let raw_mk = mkeys.get(i).copied().unwrap_or(0);
            let raw_rk = rkeys.get(i).copied().unwrap_or(0);
            let mode = if raw_rk > 0 {
                ruleset_map.get(&(raw_rk - 1)).copied().unwrap_or(0)
            } else {
                0
            };
            bm_map.insert(
                k,
                BeatmapRow {
                    meta_key: if raw_mk > 0 { Some(raw_mk - 1) } else { None },
                    online_id: oids.get(i).copied().unwrap_or(-1),
                    length_ms: lens.get(i).copied().unwrap_or(0.0),
                    bpm: bpms.get(i).copied().unwrap_or(0.0),
                    star_rating: srs.get(i).copied().unwrap_or(0.0),
                    diff_name: diffs.get(i).and_then(|s| s.clone()).unwrap_or_default(),
                    hash: hashes.get(i).and_then(|s| s.clone()).unwrap_or_default(),
                    mode,
                },
            );
        }
    }

    // 7. class_BeatmapSet: assemble every active song!
    let (cm_bs, cls_bs) = rf
        .get_table(&table_names, &table_refs, "class_BeatmapSet")
        .ok_or("Missing class_BeatmapSet table")?;

    let mut songs = Vec::new();
    for (keys, leaf) in cls_bs {
        let n = keys.len();
        let oids = rf.read_i64_array(col_ref(&leaf, &cm_bs, "OnlineID"), n);
        let dels = rf.read_i64_array(col_ref(&leaf, &cm_bs, "DeletePending"), n);
        let bm_refs = rf.read_u64_array(col_ref(&leaf, &cm_bs, "Beatmaps"), n);
        let fl_refs = rf.read_u64_array(col_ref(&leaf, &cm_bs, "Files"), n);

        for (i, set_obj_key) in keys.into_iter().enumerate() {
            if dels.get(i).copied().unwrap_or(0) != 0 {
                continue;
            }
            let set_online_id = oids.get(i).copied().unwrap_or(-1);
            let fl_ref = fl_refs.get(i).copied().unwrap_or(0) as usize;
            let bm_ref = bm_refs.get(i).copied().unwrap_or(0) as usize;
            if fl_ref == 0 || bm_ref == 0 {
                continue;
            }

            let mut fmap: HashMap<String, String> = HashMap::new();
            let mut osu_files: Vec<Value> = Vec::new();
            for rk in rf.read_bptree_u64(fl_ref) {
                if let Some((fk, fname)) = rnfu_map.get(&rk) {
                    if let Some(hash) = file_map.get(fk) {
                        let norm = fname.replace('\\', "/").to_ascii_lowercase();
                        if norm.ends_with(".osu") {
                            if let Some(p) = lazer_hash_path(files_root, hash) {
                                osu_files.push(json!({
                                    "name": fname,
                                    "path": p.to_string_lossy().to_string(),
                                }));
                            }
                        }
                        if let Some(base) = norm.rsplit('/').next() {
                            if base != norm {
                                fmap.entry(base.to_string()).or_insert_with(|| hash.clone());
                            }
                        }
                        fmap.insert(norm, hash.clone());
                    }
                }
            }

            let bkeys = rf.read_bptree_u64(bm_ref);
            let mut chosen_bm: Option<&BeatmapRow> = None;
            let mut chosen_meta: Option<&MetaRow> = None;
            let mut max_sr: f64 = 0.0;
            let mut best_len_ms: f64 = 0.0;

            for bk in &bkeys {
                if let Some(bm) = bm_map.get(bk) {
                    if bm.star_rating.is_finite() && bm.star_rating > max_sr {
                        max_sr = bm.star_rating;
                    }
                    if bm.length_ms.is_finite() && bm.length_ms > best_len_ms {
                        best_len_ms = bm.length_ms;
                    }
                    if chosen_bm.is_none() {
                        if let Some(mk) = bm.meta_key {
                            if let Some(meta) = meta_map.get(&mk) {
                                if !meta.audio_file.is_empty() {
                                    chosen_bm = Some(bm);
                                    chosen_meta = Some(meta);
                                }
                            }
                        }
                    }
                }
            }

            let (Some(bm), Some(meta)) = (chosen_bm, chosen_meta) else {
                continue;
            };

            let audio_key = meta.audio_file.replace('\\', "/").to_ascii_lowercase();
            let audio_hash = fmap.get(&audio_key).or_else(|| {
                audio_key
                    .rsplit('/')
                    .next()
                    .and_then(|b| fmap.get(b))
            });
            let Some(audio_hash) = audio_hash else {
                continue;
            };
            let Some(audio_path) = lazer_hash_path(files_root, audio_hash) else {
                continue;
            };

            let title = if !meta.title.trim().is_empty() {
                meta.title.clone()
            } else if let Some(ref tu) = meta.title_unicode {
                tu.clone()
            } else {
                continue;
            };
            let artist = if !meta.artist.trim().is_empty() {
                meta.artist.clone()
            } else if let Some(ref au) = meta.artist_unicode {
                au.clone()
            } else {
                "Unknown Artist".to_string()
            };

            let bg_key = meta.bg_file.replace('\\', "/").to_ascii_lowercase();
            let local_bg_path = if !bg_key.is_empty() {
                fmap.get(&bg_key)
                    .or_else(|| bg_key.rsplit('/').next().and_then(|b| fmap.get(b)))
                    .and_then(|h| lazer_hash_path(files_root, h))
            } else {
                None
            };

            let (image_file, image_file_name) = if let Some(ref bp) = local_bg_path {
                (
                    Value::String(bp.to_string_lossy().to_string()),
                    Value::String(meta.bg_file.clone()),
                )
            } else if set_online_id > 0 {
                (
                    Value::String(format!(
                        "https://assets.ppy.sh/beatmaps/{}/covers/cover.jpg",
                        set_online_id
                    )),
                    Value::String("cover.jpg".to_string()),
                )
            } else {
                (Value::Null, Value::Null)
            };

            let set_key = if set_online_id > 0 {
                format!("set:{}", set_online_id)
            } else {
                format!("key:{}", set_obj_key)
            };

            let duration_secs = if best_len_ms > 1000.0 {
                Some((best_len_ms / 1000.0).round())
            } else {
                None
            };
            let bpm = if bm.bpm.is_finite() && bm.bpm > 0.0 {
                Some((bm.bpm * 100.0).round() / 100.0)
            } else {
                None
            };
            let star_rating = if max_sr > 0.0 {
                Some((max_sr * 100.0).round() / 100.0)
            } else {
                None
            };
            let beatmap_set_id = if set_online_id > 0 {
                Some(set_online_id)
            } else {
                None
            };
            let beatmap_id = if bm.online_id > 0 {
                Some(bm.online_id)
            } else {
                None
            };

            if osu_files.is_empty() && !bm.hash.is_empty() {
                if let Some(p) = lazer_hash_path(files_root, &bm.hash) {
                    osu_files.push(json!({
                        "name": format!("{}.osu", bm.diff_name),
                        "path": p.to_string_lossy().to_string(),
                    }));
                }
            }

            songs.push(json!({
                "id": format!("lazer::{}::{}", set_key, audio_hash),
                "folderName": format!("lazer-{}", set_key),
                "folderPath": audio_path.parent().unwrap_or(files_root).to_string_lossy().to_string(),
                "title": title,
                "titleUnicode": meta.title_unicode,
                "artist": artist,
                "artistUnicode": meta.artist_unicode,
                "creator": meta.creator,
                "audioFilename": meta.audio_file,
                "version": if !bm.diff_name.is_empty() { Some(bm.diff_name.clone()) } else { None },
                "mode": bm.mode,
                "audioFile": audio_path.to_string_lossy().to_string(),
                "audioFileName": meta.audio_file,
                "imageFile": image_file,
                "imageFileName": image_file_name,
                "duration": duration_secs,
                "bpmMin": bpm,
                "bpmMax": bpm,
                "bpm": bpm,
                "starRating": star_rating,
                "difficulty": if !bm.diff_name.is_empty() { Some(bm.diff_name.clone()) } else { None },
                "beatmapSetId": beatmap_set_id,
                "beatmapId": beatmap_id,
                "osuFiles": osu_files,
                "source": "osu-lazer",
            }));
        }
    }

    Ok(songs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_minimal_realm_fixture_without_a_local_osu_install() {
        const TABLE_NAMES: [&str; 5] = [
            "class_File",
            "class_RealmNamedFileUsage",
            "class_BeatmapMetadata",
            "class_Beatmap",
            "class_BeatmapSet",
        ];
        let mut data = vec![0; 24];
        let names_ref = append_string_array(&mut data, &TABLE_NAMES);
        let col_names_ref = append_string_array(&mut data, &[]);
        let col_keys_ref = append_u64_array(&mut data, &[]);
        let spec_ref = append_u64_array(
            &mut data,
            &[0, col_names_ref as u64, 0, 0, 0, col_keys_ref as u64],
        );
        let mut table_refs = Vec::new();
        for _ in TABLE_NAMES {
            table_refs.push(append_u64_array(&mut data, &[spec_ref as u64, 0, 0]) as u64);
        }
        let table_refs_ref = append_u64_array(&mut data, &table_refs);
        let root_ref = append_u64_array(&mut data, &[names_ref as u64, table_refs_ref as u64]);
        data[16..20].copy_from_slice(b"T-DB");
        data[0..8].copy_from_slice(&(root_ref as u64).to_le_bytes());

        assert_eq!(
            scan_realm_data(&data, Path::new("files")).unwrap(),
            Vec::<Value>::new()
        );
    }

    fn append_u64_array(data: &mut Vec<u8>, values: &[u64]) -> usize {
        let mut payload = Vec::with_capacity(values.len() * 8);
        for value in values {
            payload.extend_from_slice(&value.to_le_bytes());
        }
        append_node(data, 7, values.len(), &payload)
    }

    fn append_string_array(data: &mut Vec<u8>, values: &[&str]) -> usize {
        const WIDTH: usize = 64;
        let mut payload = vec![0; values.len() * WIDTH];
        for (index, value) in values.iter().enumerate() {
            let bytes = value.as_bytes();
            assert!(bytes.len() < WIDTH);
            let start = index * WIDTH;
            payload[start..start + bytes.len()].copy_from_slice(bytes);
            payload[start + WIDTH - 1] = (WIDTH - 1 - bytes.len()) as u8;
        }
        append_node(data, 15, values.len(), &payload)
    }

    fn append_node(data: &mut Vec<u8>, flags: u8, size: usize, payload: &[u8]) -> usize {
        let offset = data.len();
        data.extend_from_slice(b"AAAA");
        data.push(flags);
        data.push((size >> 16) as u8);
        data.push((size >> 8) as u8);
        data.push(size as u8);
        data.extend_from_slice(payload);
        offset
    }
}
