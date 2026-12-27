//! Thumbnails kept on disk, so that each is only made once.
//!
//! An entry is named after the path of its original, and records the size and
//! modification time the original had. If either differs, the entry is made
//! again in its place.

use std::fs::{self, File, Metadata};
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat};

use crate::thumbnail::Result;

/// Change the last byte when thumbnails are made or stored differently, so
/// that the old ones are made again.
const MAGIC: [u8; 4] = *b"BMT\x01";
const HEADER: usize = MAGIC.len() + 8 + 8 + 4;
const QUALITY: u8 = 90;

/// What tells one version of an original from another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stamp {
    length: u64,
    /// Since 1970. Zero if the system does not say.
    seconds: u64,
    nanos: u32,
}

impl Stamp {
    pub fn of(path: &Path) -> io::Result<Self> {
        Ok(Self::from(&fs::metadata(path)?))
    }

    fn header(&self) -> [u8; HEADER] {
        let mut header = [0; HEADER];
        header[..4].copy_from_slice(&MAGIC);
        header[4..12].copy_from_slice(&self.length.to_le_bytes());
        header[12..20].copy_from_slice(&self.seconds.to_le_bytes());
        header[20..].copy_from_slice(&self.nanos.to_le_bytes());
        header
    }
}

impl From<&Metadata> for Stamp {
    fn from(metadata: &Metadata) -> Self {
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .unwrap_or_default();
        Self {
            length: metadata.len(),
            seconds: modified.as_secs(),
            nanos: modified.subsec_nanos(),
        }
    }
}

pub struct Cache {
    folder: PathBuf,
}

impl Cache {
    /// The folder is made when the first entry is stored.
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// The folder for thumbnails inside the system's cache folder.
    pub fn default_folder() -> Option<PathBuf> {
        Some(dirs::cache_dir()?.join("booru-manager").join("thumbnails"))
    }

    /// Whether there is an entry for this version of `original`, without
    /// reading the picture.
    pub fn holds(&self, original: &Path, stamp: Stamp) -> bool {
        let mut header = [0; HEADER];
        File::open(self.entry(original))
            .and_then(|mut file| file.read_exact(&mut header))
            .is_ok()
            && header == stamp.header()
    }

    /// The thumbnail of this version of `original`, if there is one.
    pub fn load(&self, original: &Path, stamp: Stamp) -> Option<DynamicImage> {
        let data = fs::read(self.entry(original)).ok()?;
        let (header, picture) = data.split_at_checked(HEADER)?;
        if header != stamp.header() {
            return None;
        }
        image::load_from_memory(picture).ok()
    }

    /// Takes an 8 bit RGB or RGBA thumbnail.
    pub fn store(&self, original: &Path, stamp: Stamp, thumbnail: &DynamicImage) -> Result<()> {
        let mut data = Cursor::new(stamp.header().to_vec());
        data.set_position(HEADER as u64);
        if thumbnail.color().has_alpha() {
            // JPEG has no alpha. QOI keeps it, and is quick to read.
            thumbnail.write_to(&mut data, ImageFormat::Qoi)?;
        } else {
            thumbnail.write_with_encoder(JpegEncoder::new_with_quality(&mut data, QUALITY))?;
        }

        let entry = self.entry(original);
        let folder = entry.parent().ok_or("a cache entry without a folder")?;
        fs::create_dir_all(folder)?;
        // Written under another name and then renamed, so that a reader never
        // sees half an entry.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let part = entry.with_extension(format!("{}-{number}.part", std::process::id()));
        let written = fs::write(&part, data.into_inner()).and_then(|()| fs::rename(&part, &entry));
        if written.is_err() {
            let _ = fs::remove_file(&part);
        }
        Ok(written?)
    }

    /// Where the entry for `original` is kept.
    fn entry(&self, original: &Path) -> PathBuf {
        // The same file must get the same name however its folder was given.
        let absolute = std::path::absolute(original);
        let original = absolute.as_deref().unwrap_or(original);
        let name = format!("{:032x}", hash(original.as_os_str().as_encoded_bytes()));
        // Spread over 256 folders, so that none gets very large.
        self.folder.join(&name[..2]).join(name)
    }
}

/// 128 bit FNV-1a. The names have to stay the same from one build of the app to
/// the next, which the hashers in the standard library do not promise.
fn hash(bytes: &[u8]) -> u128 {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    bytes.iter().fold(OFFSET, |hash, &byte| {
        (hash ^ u128::from(byte)).wrapping_mul(PRIME)
    })
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn the_hash_is_fnv_1a() {
        assert_eq!(hash(b""), 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d);
        assert_eq!(hash(b"a"), 0xd228_cb69_6f1a_8caf_7891_2b70_4e4a_8964);
    }

    #[test]
    fn an_entry_lasts_until_its_original_changes() {
        let dir = TempDir::new("cache");
        let cache = Cache::new(dir.path().join("cache"));
        let original = dir.path().join("original.png");
        fs::write(&original, b"first").unwrap();
        let stamp = Stamp::of(&original).unwrap();
        assert!(!cache.holds(&original, stamp));
        assert!(cache.load(&original, stamp).is_none());

        let thumbnail = DynamicImage::ImageRgb8(RgbImage::from_pixel(8, 4, Rgb([200, 100, 50])));
        cache.store(&original, stamp, &thumbnail).unwrap();
        assert!(cache.holds(&original, stamp));
        let loaded = cache.load(&original, stamp).unwrap();
        assert_eq!((loaded.width(), loaded.height()), (8, 4));
        assert!(!cache.holds(&dir.path().join("other.png"), stamp));

        // A different length, and then only a different time.
        fs::write(&original, b"second version").unwrap();
        let changed = Stamp::of(&original).unwrap();
        assert!(!cache.holds(&original, changed));
        assert!(cache.load(&original, changed).is_none());
        let touched = Stamp {
            seconds: stamp.seconds + 1,
            ..stamp
        };
        assert!(!cache.holds(&original, touched));

        // Storing again replaces the entry.
        cache.store(&original, changed, &thumbnail).unwrap();
        assert!(cache.holds(&original, changed));
        assert!(!cache.holds(&original, stamp));
    }

    #[test]
    fn transparency_survives_the_cache() {
        let dir = TempDir::new("cache-alpha");
        let cache = Cache::new(dir.path().join("cache"));
        let original = dir.path().join("original.png");
        fs::write(&original, b"x").unwrap();
        let stamp = Stamp::of(&original).unwrap();
        let pixels = RgbaImage::from_fn(8, 8, |x, _| Rgba([9, 8, 7, (x * 30) as u8]));
        cache
            .store(&original, stamp, &DynamicImage::ImageRgba8(pixels.clone()))
            .unwrap();
        assert_eq!(cache.load(&original, stamp).unwrap().to_rgba8(), pixels);
    }
}
