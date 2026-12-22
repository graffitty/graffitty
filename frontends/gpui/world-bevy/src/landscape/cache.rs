//! Device-ready texture data only. A cache miss always falls back to the source.
use super::{MAX_MATERIAL_DIMENSION, compression::Packed, material_mip_levels};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use wgpu::{Features, TextureFormat};

const BUDGET: u64 = 1 << 30;
const HEADER: u64 = 9;

pub(super) struct Slot {
    path: PathBuf,
    bc: bool,
    key: blake3::Hash,
}

impl Slot {
    pub fn new(dir: &Path, data: &[u8], side: Option<u32>, features: Features) -> Option<Self> {
        let bc = features.contains(Features::TEXTURE_COMPRESSION_BC);
        if !bc && !features.contains(Features::TEXTURE_COMPRESSION_ETC2) {
            return None;
        }
        let mut hash = blake3::Hasher::new();
        hash.update(b"world-material-v1");
        hash.update(&[bc as u8]);
        hash.update(&side.map(|s| s.max(1)).unwrap_or(0).to_le_bytes());
        hash.update(data);
        let key = hash.finalize();
        Some(Self {
            path: dir.join(format!("{}.blocks", key.to_hex())),
            bc,
            key,
        })
    }

    pub fn read(&self) -> Option<Packed> {
        let meta = self.path.symlink_metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        let mut file = fs::File::open(&self.path).ok()?;
        let mut header = [0; HEADER as usize];
        file.read_exact(&mut header).ok()?;
        let width = u32::from_le_bytes(header[0..4].try_into().ok()?);
        let height = u32::from_le_bytes(header[4..8].try_into().ok()?);
        if [width, height]
            .iter()
            .any(|n| !(4..=MAX_MATERIAL_DIMENSION).contains(n) || n % 4 != 0)
        {
            return None;
        }
        let format = match (self.bc, header[8]) {
            (true, 8) => TextureFormat::Bc1RgbaUnorm,
            (true, 16) => TextureFormat::Bc3RgbaUnorm,
            (false, 8) => TextureFormat::Etc2Rgb8Unorm,
            (false, 16) => TextureFormat::Etc2Rgba8Unorm,
            _ => return None,
        };
        let len: u64 = (0..material_mip_levels(width, height))
            .map(|mip| {
                let blocks = |side: u32| u64::from((side >> mip).max(1).div_ceil(4));
                blocks(width) * blocks(height) * u64::from(header[8])
            })
            .sum();
        if meta.len() != HEADER + len + 32 {
            return None;
        }
        let mut bytes = vec![0; len as usize];
        let mut digest = [0; 32];
        file.read_exact(&mut bytes).ok()?;
        file.read_exact(&mut digest).ok()?;
        if self.digest(&header, &bytes).as_bytes() != &digest {
            return None;
        }
        let _ = file.set_modified(SystemTime::now());
        Some(Packed {
            size: (width, height),
            format,
            bytes,
        })
    }

    fn digest(&self, header: &[u8], bytes: &[u8]) -> blake3::Hash {
        let mut hash = blake3::Hasher::new();
        hash.update(self.key.as_bytes())
            .update(header)
            .update(bytes);
        hash.finalize()
    }

    pub fn write(&self, packed: &Packed) -> io::Result<()> {
        let dir = self.path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        let mut header = [0; HEADER as usize];
        header[..4].copy_from_slice(&packed.size.0.to_le_bytes());
        header[4..8].copy_from_slice(&packed.size.1.to_le_bytes());
        header[8] = packed.format.block_copy_size(None).unwrap() as u8;
        file.write_all(&header)?;
        file.write_all(&packed.bytes)?;
        file.write_all(self.digest(&header, &packed.bytes).as_bytes())?;
        file.persist(&self.path)?;
        Ok(())
    }
}

pub(super) fn trim(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files = Vec::new();
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "blocks") {
            continue;
        }
        if let Ok(meta) = entry.metadata()
            && meta.is_file()
        {
            total = total.saturating_add(meta.len());
            files.push((
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                meta.len(),
                path,
            ));
        }
    }
    files.sort_unstable();
    for (_, len, path) in files {
        if total <= BUDGET {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}
