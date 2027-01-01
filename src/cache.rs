//! Thumbnails and GIF previews kept on disk, so that each is only made once.
//!
//! An entry is named after the path of its original, and records the size and
//! modification time the original had. If either differs, the entry is made
//! again in its place.

use std::fs::{self, File, Metadata};
use std::io::{self, BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat};

use crate::data_folders;
use crate::preview;
use crate::thumbnail::Result;

/// Change the last byte when thumbnails are made or stored differently, so
/// that the old ones are made again.
const MAGIC: [u8; 4] = *b"BMT\x01";
/// The same for previews.
const PREVIEW_MAGIC: [u8; 4] = *b"BMA\x01";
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

    fn header(&self, magic: [u8; 4]) -> [u8; HEADER] {
        let mut header = [0; HEADER];
        header[..4].copy_from_slice(&magic);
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
        Some(data_folders::place(
            &dirs::cache_dir()?,
            data_folders::THUMBNAILS,
        ))
    }

    /// Whether there is an entry for this version of `original`, without
    /// reading the picture.
    pub fn holds(&self, original: &Path, stamp: Stamp) -> bool {
        open(&self.entry(original), &stamp.header(MAGIC)).is_some()
    }

    /// The thumbnail of this version of `original`, if there is one.
    pub fn load(&self, original: &Path, stamp: Stamp) -> Option<DynamicImage> {
        let data = fs::read(self.entry(original)).ok()?;
        let (header, picture) = data.split_at_checked(HEADER)?;
        if header != stamp.header(MAGIC) {
            return None;
        }
        image::load_from_memory(picture).ok()
    }

    /// Takes an 8 bit RGB or RGBA thumbnail.
    pub fn store(&self, original: &Path, stamp: Stamp, thumbnail: &DynamicImage) -> Result<()> {
        let mut data = Cursor::new(stamp.header(MAGIC).to_vec());
        data.set_position(HEADER as u64);
        if thumbnail.color().has_alpha() {
            // JPEG has no alpha. QOI keeps it, and is quick to read.
            thumbnail.write_to(&mut data, ImageFormat::Qoi)?;
        } else {
            thumbnail.write_with_encoder(JpegEncoder::new_with_quality(&mut data, QUALITY))?;
        }
        replace(&self.entry(original), |file| {
            Ok(file.write_all(data.get_ref())?)
        })
    }

    /// Whether there is a preview of this version of `original` made with the
    /// frame cap `fps`.
    pub fn holds_preview(&self, original: &Path, stamp: Stamp, fps: u8) -> bool {
        open(&self.preview_entry(original), &preview_header(stamp, fps)).is_some()
    }

    /// The preview of this version of `original` made with the frame cap `fps`,
    /// if there is one.
    pub fn preview(
        &self,
        original: &Path,
        stamp: Stamp,
        fps: u8,
    ) -> Option<preview::Reader<Parked>> {
        let path = self.preview_entry(original);
        let header = preview_header(stamp, fps);
        let file = open(&path, &header)?;
        preview::Reader::new(Parked {
            path,
            file: Some(BufReader::new(file)),
            position: header.len() as u64,
        })
        .ok()
    }

    /// Keeps what `write` writes as the preview of this version of `original`
    /// made with the frame cap `fps`, unless it fails. It replaces the preview
    /// made with another cap.
    pub fn store_preview(
        &self,
        original: &Path,
        stamp: Stamp,
        fps: u8,
        write: impl FnOnce(&mut BufWriter<File>) -> Result<()>,
    ) -> Result<()> {
        replace(&self.preview_entry(original), |file| {
            file.write_all(&preview_header(stamp, fps))?;
            write(file)
        })
    }

    fn preview_entry(&self, original: &Path) -> PathBuf {
        self.entry(original).with_extension("anim")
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

/// A file that can be closed between reads, and is opened again where it was.
pub struct Parked {
    path: PathBuf,
    file: Option<BufReader<File>>,
    position: u64,
}

impl Parked {
    pub fn close(&mut self) {
        self.file = None;
    }

    fn file(&mut self) -> io::Result<&mut BufReader<File>> {
        match &mut self.file {
            Some(file) => Ok(file),
            closed => {
                let mut file = File::open(&self.path)?;
                file.seek(SeekFrom::Start(self.position))?;
                Ok(closed.insert(BufReader::new(file)))
            }
        }
    }
}

impl Read for Parked {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.file()?.read(buffer)?;
        self.position += read as u64;
        Ok(read)
    }
}

impl Seek for Parked {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        // Asking where it is must not open it.
        if to == SeekFrom::Current(0) {
            return Ok(self.position);
        }
        self.position = self.file()?.seek(to)?;
        Ok(self.position)
    }
}

/// The file at `entry`, read up to the end of its header, if the header is
/// the expected one.
fn open(entry: &Path, expected: &[u8]) -> Option<File> {
    let mut file = File::open(entry).ok()?;
    let mut header = vec![0; expected.len()];
    file.read_exact(&mut header).ok()?;
    (header == expected).then_some(file)
}

/// A preview also records the frame cap it was made with.
fn preview_header(stamp: Stamp, fps: u8) -> [u8; HEADER + 1] {
    let mut header = [fps; HEADER + 1];
    header[..HEADER].copy_from_slice(&stamp.header(PREVIEW_MAGIC));
    header
}

/// Writes a new file at `entry`. It is written under another name and then
/// renamed, so that a reader never sees half an entry.
fn replace(entry: &Path, write: impl FnOnce(&mut BufWriter<File>) -> Result<()>) -> Result<()> {
    let folder = entry.parent().ok_or("a cache entry without a folder")?;
    fs::create_dir_all(folder)?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let part = entry.with_extension(format!("{}-{number}.part", std::process::id()));
    let written = File::create(&part)
        .map_err(Into::into)
        .and_then(|file| {
            let mut file = BufWriter::new(file);
            write(&mut file)?;
            file.flush()?;
            Ok(())
        })
        .and_then(|()| Ok(fs::rename(&part, entry)?));
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written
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

    #[test]
    fn a_preview_is_kept_only_if_it_was_written_whole() {
        let dir = TempDir::new("cache-preview");
        let cache = Cache::new(dir.path().join("cache"));
        let original = dir.path().join("original.gif");
        fs::write(&original, b"x").unwrap();
        let stamp = Stamp::of(&original).unwrap();

        let failed = cache.store_preview(&original, stamp, 20, |_| Err("stopped".into()));
        assert!(failed.is_err());
        assert!(!cache.holds_preview(&original, stamp, 20));
        let left = fs::read_dir(cache.entry(&original).parent().unwrap()).unwrap();
        assert_eq!(left.count(), 0);

        // One frame of one transparent pixel.
        let preview = |file: &mut BufWriter<File>| -> Result<()> {
            file.write_all(&[1, 0, 1, 0, 1, 0, 0, 0])?;
            Ok(())
        };
        cache.store_preview(&original, stamp, 20, preview).unwrap();
        assert!(cache.holds_preview(&original, stamp, 20));
        assert_eq!(cache.preview(&original, stamp, 20).unwrap().frames, 1);
        // One made with another cap is not used.
        assert!(!cache.holds_preview(&original, stamp, 30));
        assert!(cache.preview(&original, stamp, 30).is_none());
        // It is kept apart from the thumbnail.
        assert!(!cache.holds(&original, stamp));
        let changed = Stamp { length: 2, ..stamp };
        assert!(cache.preview(&original, changed, 20).is_none());
    }
}
