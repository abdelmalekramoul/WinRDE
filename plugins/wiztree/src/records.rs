//! NTFS file-record queries use the filesystem cache. Opening a raw volume for
//! read access can force a system-wide wait for dirty data on that volume.
//! Each reader has its own synchronous handle and at most two batches in flight.
use super::Tree;
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{atomic::{AtomicUsize, Ordering}, mpsc},
    thread,
};
use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*, System::{IO::DeviceIoControl, Ioctl::*}};
use std::ptr;
use winrust_common::tf;
use winrust_common::mft::{MASK, parse_fixed, rd};

const HEADER: usize = 12; // NTFS_FILE_RECORD_OUTPUT_BUFFER.FileRecordBuffer

fn invalid() -> String {
    io::Error::from(io::ErrorKind::InvalidData).to_string()
}

fn geometry(rs: usize, cluster: u64, bytes: i64) -> Option<usize> {
    if !rs.is_power_of_two() || !(512..=65536).contains(&rs) || !cluster.is_power_of_two() || bytes <= 0 {
        return None;
    }
    let bytes = usize::try_from(bytes).ok()?;
    let slots = bytes / rs;
    (bytes.is_multiple_of(rs) && slots > super::ROOT as usize && slots < u32::MAX as usize).then_some(slots)
}

fn open_records(drive: char) -> Result<(OwnedHandle, NTFS_VOLUME_DATA_BUFFER, usize), String> {
    let path: Vec<u16> = format!("\\\\.\\{drive}:").encode_utf16().chain([0]).collect();
    let h = unsafe { CreateFileW(path.as_ptr(), FILE_READ_EA, FILE_SHARE_READ | FILE_SHARE_WRITE, ptr::null(), OPEN_EXISTING, 0, ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE { return Err(tf!("не удалось открыть том {0}: (нужны права администратора), код {1}", "cannot open volume {0}: (run as administrator), error {1}", ja: "ボリューム {0}: を開けません (管理者として実行してください)、エラー {1}", pt: "não foi possível abrir o volume {0}: (execute como administrador), erro {1}", zh: "无法打开卷 {0}:（请以管理员身份运行），错误 {1}", es: "no se puede abrir el volumen {0}: (ejecuta como administrador), error {1}", de: "Volume {0}: kann nicht geöffnet werden (als Administrator ausführen), Fehler {1}", tr: "{0} birimi açılamadı: (yönetici olarak aç), hata {1}", tw: "無法開啟磁碟區 {0}:（請以系統管理員身分執行），錯誤 {1}", drive, unsafe { GetLastError() })); }
    // SAFETY: CreateFileW returned a fresh, valid handle. The guard owns it on all exits.
    let volume = unsafe { OwnedHandle::from_raw_handle(h) };
    let mut vd: NTFS_VOLUME_DATA_BUFFER = unsafe { std::mem::zeroed() };
    let mut n = 0u32;
    let ok = unsafe { DeviceIoControl(h, FSCTL_GET_NTFS_VOLUME_DATA, ptr::null(), 0, &mut vd as *mut _ as _, size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32, &mut n, ptr::null_mut()) };
    if ok == 0 { return Err(tf!("{0}: не NTFS (код {1})", "{0}: is not NTFS (error {1})", ja: "{0}: は NTFS ではありません (エラー {1})", pt: "{0}: não é NTFS (erro {1})", zh: "{0}: 不是 NTFS（错误 {1}）", es: "{0}: no es NTFS (error {1})", de: "{0}: ist nicht NTFS (Fehler {1})", tr: "{0}: NTFS değil (hata {1})", tw: "{0}: 不是 NTFS（錯誤 {1}）", drive, unsafe { GetLastError() })); }
    let (rs, cl) = (vd.BytesPerFileRecordSegment as usize, vd.BytesPerCluster as u64);
    let invalid = || std::io::Error::from_raw_os_error(ERROR_INVALID_DATA as i32).to_string();
    let slots = geometry(rs, cl, vd.MftValidDataLength).ok_or_else(invalid)?;
    Ok((volume, vd, slots))
}

fn check_header(out: &[u8], returned: usize, requested: usize, rs: usize) -> Result<usize, String> {
    if returned != HEADER + rs || rd(out, 8, 4) != Some(rs as u64) {
        return Err(invalid());
    }
    let id = rd(out, 0, 8).ok_or_else(invalid)? & MASK;
    if id > requested as u64 {
        return Err(invalid());
    }
    Ok(id as usize)
}

// The ioctl rounds down to the closest in-use slot. Pack in descending order
// and stop at the batch boundary, including when the entire range is empty.
fn read(volume: &OwnedHandle, buf: &mut [u8], rs: usize, start: usize, mut end: usize) -> Result<usize, String> {
    let mut used = 0;
    for out in buf.chunks_exact_mut(HEADER + rs) {
        if end == start {
            break;
        }
        let requested = (end - 1) as i64;
        let mut returned = 0;
        // SAFETY: synchronous call with a live handle, one 64-bit file reference
        // and a writable record buffer. All output lengths are validated below.
        if unsafe {
            DeviceIoControl(
                volume.as_raw_handle(),
                FSCTL_GET_NTFS_FILE_RECORD,
                (&requested as *const i64).cast(),
                8,
                out.as_mut_ptr().cast(),
                out.len() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error().to_string());
        }
        let id = check_header(out, returned as usize, end - 1, rs)?;
        if id < start {
            break;
        }
        end = id;
        used += out.len();
    }
    Ok(used)
}

pub fn scan(
    drive: char,
    cancelled: impl Fn() -> bool + Sync,
    progress: impl Fn(u32),
    preview: Option<impl FnOnce(Tree)>,
) -> Result<Tree, String> {
    let mut tree = read_tree(drive, &cancelled, progress, preview)?;
    if cancelled() {
        return Err(io::Error::from(io::ErrorKind::Interrupted).to_string());
    }
    tree.finish()?;
    Ok(tree)
}

pub fn read_tree(
    drive: char,
    cancelled: impl Fn() -> bool + Sync,
    progress: impl Fn(u32),
    mut preview: Option<impl FnOnce(Tree)>,
) -> Result<Tree, String> {
    let (volume, vd, slots) = open_records(drive)?;
    let rs = vd.BytesPerFileRecordSegment as usize;
    let batch = (128 * 1024 / rs).max(1);
    let batches = slots.div_ceil(batch);
    let readers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(12)
        .min(batches);
    let mut volumes = vec![volume];
    for _ in 1..readers {
        let (handle, other, _) = open_records(drive)?;
        if other.VolumeSerialNumber != vd.VolumeSerialNumber
            || other.BytesPerFileRecordSegment != vd.BytesPerFileRecordSegment
        {
            return Err(invalid());
        }
        volumes.push(handle);
    }
    let cancelled = &cancelled;
    if cancelled() {
        return Err(io::Error::from(io::ErrorKind::Interrupted).to_string());
    }
    let next = AtomicUsize::new(0);
    thread::scope(|scope| -> Result<Tree, String> {
        // A busy reader must not stall every subsequent stripe. Claim a batch
        // only after acquiring a buffer, so the reorder queue stays bounded.
        let next = &next;
        let (send, ready) = mpsc::channel();
        let mut streams = Vec::with_capacity(readers);
        for (i, volume) in volumes.into_iter().enumerate() {
            let (free, buffers) = mpsc::sync_channel(2);
            let send = send.clone();
            for _ in 0..2 {
                free.send(vec![0; (HEADER + rs) * batch]).unwrap();
            }
            streams.push(free);
            thread::Builder::new()
                .spawn_scoped(scope, move || {
                    for mut buf in buffers {
                        let k = next.fetch_add(1, Ordering::Relaxed);
                        if k >= batches { break; }
                        if cancelled() {
                            let _ = send.send(Err(io::Error::from(io::ErrorKind::Interrupted).to_string()));
                            break;
                        }
                        let start = k * batch;
                        let result = read(&volume, &mut buf, rs, start, start.saturating_add(batch).min(slots));
                        let failed = result.is_err();
                        if send.send(result.map(|used| (k, i, buf, used))).is_err() || failed {
                            break;
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }

        drop(send);
        let mut waiting = std::collections::BTreeMap::new();
        // Start I/O before touching the pages of the slot table.
        let mut tree = Tree::new(slots)?;
        // Consume in slot order to preserve the original precedence of names
        // when attributes for one file are split across multiple records.
        for k in 0..batches {
            if cancelled() {
                return Err(io::Error::from(io::ErrorKind::Interrupted).to_string());
            }
            let (reader, buf, used) = loop {
                if let Some(result) = waiting.remove(&k) { break result; }
                let (seq, reader, buf, used) = ready.recv().map_err(|e| e.to_string())??;
                if seq == k { break (reader, buf, used); }
                waiting.insert(seq, (reader, buf, used));
            };
            let done = (k + 1).saturating_mul(batch).min(slots);
            tree.ensure_slots(done);
            for out in buf[..used].rchunks_exact(HEADER + rs) {
                if let Some((base, record)) = parse_fixed(&out[HEADER..])
                    && base < slots as u64
                {
                    let id = if base == 0 {
                        rd(out, 0, 4).unwrap() as u32
                    } else {
                        base as u32
                    };
                    tree.insert(id, record)?;
                }
            }
            let _ = streams[reader].send(buf);
            if done == super::tree::PREVIEW_SLOTS && done < slots && let Some(send) = preview.take() {
                send(tree.prefix(done)?);
            }
            progress((100 * done as u64 / slots as u64) as u32);
        }
        Ok(tree)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_geometry_is_rejected_before_allocation() {
        assert_eq!(geometry(1024, 4096, 32768), Some(32));
        for args in [(0, 4096, 32768), (1024, 0, 32768), (1024, 4096, -1), (1024, 4096, 32769)] {
            assert!(geometry(args.0, args.1, args.2).is_none());
        }
    }

    #[test]
    fn record_header_accepts_gaps_and_sequence_bits_but_requires_forward_progress() {
        let mut out = [0u8; HEADER];
        out[..8].copy_from_slice(&((7u64 << 48) | 18).to_le_bytes());
        out[8..].copy_from_slice(&1024u32.to_le_bytes());
        assert_eq!(check_header(&out, 1036, 20, 1024), Ok(18));
        assert!(check_header(&out, 1036, 17, 1024).is_err());
        assert!(check_header(&out, 1035, 20, 1024).is_err());
        assert!(check_header(&out, 524, 20, 512).is_err());
    }
}
