//! Font fallback for the chars Hack lacks: the families in `font.fallback`,
//! then DirectWrite's system fallback.
//!
//! DirectWrite only picks the font; swash rasterizes it, from the font
//! file mapped read-only (file-backed shared pages, never a private copy).
//! The factory is created on the first lookup, so a session that never
//! needs a fallback never loads it. Every answer is remembered, misses
//! included, so a char nobody has costs one lookup. At most `MAX_MAPPED`
//! files are mapped at a time; glyphs already rasterized stay in the atlas
//! when their file is unmapped.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE, DWRITE_FONT_STYLE_ITALIC,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_READING_DIRECTION, DWRITE_READING_DIRECTION_LEFT_TO_RIGHT, DWriteCreateFactory, IDWriteFactory2,
    IDWriteFont, IDWriteFontCollection, IDWriteFontFallback, IDWriteFontFamily, IDWriteLocalFontFileLoader,
    IDWriteNumberSubstitution, IDWriteTextAnalysisSource, IDWriteTextAnalysisSource_Impl,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY, UnmapViewOfFile,
};
use windows_core::{HSTRING, Interface, PCWSTR, implement};

/// Font files mapped at a time; the least recently used goes first.
pub const MAX_MAPPED: usize = 8;

/// `LOCALE_NAME_MAX_LENGTH`.
const LOCALE_LEN: usize = 85;

/// Index into `Fallback::faces`.
pub type FaceId = u16;

/// A font file mapped read-only.
struct Mapped {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

impl Mapped {
    fn open(path: &Path) -> Option<Self> {
        let file = std::fs::File::open(path).ok()?;
        let len = usize::try_from(file.metadata().ok()?.len()).ok().filter(|&l| l > 0)?;
        unsafe {
            let mapping =
                CreateFileMappingW(HANDLE(file.as_raw_handle()), None, PAGE_READONLY, 0, 0, PCWSTR::null()).ok()?;
            let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
            // The view keeps the mapping and the file open.
            let _ = CloseHandle(mapping);
            (!view.Value.is_null()).then_some(Self { view, len })
        }
    }

    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.view.Value as *const u8, self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
        }
    }
}

/// A face some lookup chose: its file and its index in it (`.ttc`).
struct Face {
    path: PathBuf,
    index: u32,
    map: Option<Mapped>,
    /// `Fallback::tick` at its last use.
    used: u64,
}

/// The DirectWrite objects, created on the first lookup.
struct DWrite {
    fallback: IDWriteFontFallback,
    /// The configured families found in the system collection, in order.
    families: Vec<IDWriteFontFamily>,
    /// Segoe UI Symbol, which draws what the system fallback gives to the
    /// emoji font (`EMOJI_FILE`).
    symbol: Option<IDWriteFontFamily>,
    /// Segoe UI Emoji, asked first for a char in emoji presentation.
    emoji: Option<IDWriteFontFamily>,
    locale: [u16; LOCALE_LEN],
}

/// Segoe UI Emoji's file. The system fallback picks it for chars that are
/// text by default but have an emoji form (✳ U+2733, ❤, ⚠); its outlines
/// are made to be drawn in layers of color, and as one mask an asterisk
/// becomes a filled box with the asterisk cut out. Segoe UI Symbol draws
/// the same chars as plain monochrome symbols, which is what a mask needs.
/// A char in emoji presentation (`COLOR`) keeps Segoe UI Emoji: it is
/// drawn in color.
const EMOJI_FILE: &str = "seguiemj.ttf";
const SYMBOL_FAMILY: &str = "Segoe UI Symbol";
const EMOJI_FAMILY: &str = "Segoe UI Emoji";

/// Style bit of a lookup for a char in emoji presentation, drawn in color:
/// Segoe UI Emoji first, then the configured families and the system
/// fallback, never swapped for Segoe UI Symbol.
pub const COLOR: u8 = 4;

impl DWrite {
    fn new(names: &[String]) -> windows::core::Result<Self> {
        unsafe {
            let factory: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let fallback = factory.GetSystemFontFallback()?;
            let mut collection: Option<IDWriteFontCollection> = None;
            factory.GetSystemFontCollection(&mut collection, false)?;
            let mut families = Vec::new();
            let (mut symbol, mut emoji) = (None, None);
            if let Some(collection) = collection {
                let find = |name: &str| {
                    let (mut index, mut exists) = (0, Default::default());
                    let found = collection.FindFamilyName(&HSTRING::from(name), &mut index, &mut exists);
                    found.ok().filter(|()| exists.as_bool()).and_then(|()| collection.GetFontFamily(index).ok())
                };
                symbol = find(SYMBOL_FAMILY);
                emoji = find(EMOJI_FAMILY);
                for name in names {
                    match find(name) {
                        Some(f) => families.push(f),
                        None => eprintln!("font: fallback family {name:?} is not installed"),
                    }
                }
            }
            let mut locale = [0u16; LOCALE_LEN];
            if GetUserDefaultLocaleName(&mut locale) == 0 {
                locale[..5].copy_from_slice(&[b'e' as u16, b'n' as u16, b'-' as u16, b'U' as u16, b'S' as u16]);
            }
            Ok(Self { fallback, families, symbol, emoji, locale })
        }
    }
}

/// The text DirectWrite's `MapCharacters` reads: one char and the user's
/// locale (which picks the CJK variant).
///
/// Created for each lookup; DirectWrite holds it only during the call.
#[implement(IDWriteTextAnalysisSource)]
struct OneChar {
    text: [u16; 2],
    len: u32,
    locale: [u16; LOCALE_LEN],
}

impl OneChar {
    fn new(ch: char, locale: [u16; LOCALE_LEN]) -> Self {
        let mut text = [0u16; 2];
        let len = ch.encode_utf16(&mut text).len() as u32;
        Self { text, len, locale }
    }
}

impl IDWriteTextAnalysisSource_Impl for OneChar_Impl {
    fn GetTextAtPosition(&self, pos: u32, text: *mut *mut u16, len: *mut u32) -> windows_core::Result<()> {
        unsafe {
            if pos < self.len {
                *text = self.text.as_ptr().add(pos as usize).cast_mut();
                *len = self.len - pos;
            } else {
                *text = std::ptr::null_mut();
                *len = 0;
            }
        }
        Ok(())
    }

    fn GetTextBeforePosition(&self, pos: u32, text: *mut *mut u16, len: *mut u32) -> windows_core::Result<()> {
        unsafe {
            if pos > 0 && pos <= self.len {
                *text = self.text.as_ptr().cast_mut();
                *len = pos;
            } else {
                *text = std::ptr::null_mut();
                *len = 0;
            }
        }
        Ok(())
    }

    fn GetParagraphReadingDirection(&self) -> DWRITE_READING_DIRECTION {
        DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
    }

    fn GetLocaleName(&self, pos: u32, len: *mut u32, locale: *mut *mut u16) -> windows_core::Result<()> {
        unsafe {
            *len = self.len.saturating_sub(pos);
            *locale = self.locale.as_ptr().cast_mut();
        }
        Ok(())
    }

    fn GetNumberSubstitution(
        &self,
        pos: u32,
        len: *mut u32,
        substitution: windows_core::OutRef<IDWriteNumberSubstitution>,
    ) -> windows_core::Result<()> {
        unsafe { *len = self.len.saturating_sub(pos) };
        substitution.write(None)
    }
}

fn weight_style(style: u8) -> (DWRITE_FONT_WEIGHT, DWRITE_FONT_STYLE) {
    let weight = if style & 1 != 0 { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
    let slant = if style & 2 != 0 { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL };
    (weight, slant)
}

/// The local file and face index of a DirectWrite font. `None` for a font
/// that is not a local file.
fn font_file(font: &IDWriteFont) -> Option<(PathBuf, u32)> {
    unsafe {
        let face = font.CreateFontFace().ok()?;
        let mut n = 1;
        let mut files = [None];
        face.GetFiles(&mut n, Some(files.as_mut_ptr())).ok()?;
        let file = files[0].take()?;
        let (mut key, mut key_len) = (std::ptr::null_mut(), 0);
        file.GetReferenceKey(&mut key, &mut key_len).ok()?;
        let loader = file.GetLoader().ok()?.cast::<IDWriteLocalFontFileLoader>().ok()?;
        let len = loader.GetFilePathLengthFromKey(key, key_len).ok()?;
        let mut path = vec![0u16; len as usize + 1];
        loader.GetFilePathFromKey(key, key_len, &mut path).ok()?;
        path.truncate(len as usize);
        Some((PathBuf::from(OsString::from_wide(&path)), face.GetIndex()))
    }
}

/// Fallback faces: which one draws each char, and their mapped files.
pub struct Fallback {
    /// `font.fallback`, asked before the system fallback.
    names: Vec<String>,
    dw: Option<DWrite>,
    /// DirectWrite could not be set up: every lookup misses.
    failed: bool,
    faces: Vec<Face>,
    /// `(char, style)` → the face that draws it, `None` for nobody. Style
    /// is bit 0 bold, bit 1 italic, bit 2 `COLOR`.
    chars: HashMap<(u32, u8), Option<FaceId>>,
    tick: u64,
    /// Lookups that reached DirectWrite.
    lookups: u32,
}

impl Fallback {
    /// Holds the families only: nothing is created until the first lookup.
    pub fn new(names: &[String]) -> Self {
        Self {
            names: names.to_vec(),
            dw: None,
            failed: false,
            faces: Vec::new(),
            chars: HashMap::new(),
            tick: 0,
            lookups: 0,
        }
    }

    /// The configured families.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Whether DirectWrite has been set up.
    pub fn active(&self) -> bool {
        self.dw.is_some()
    }

    /// Lookups that reached DirectWrite so far.
    #[cfg(test)]
    pub fn lookups(&self) -> u32 {
        self.lookups
    }

    /// Font files mapped now.
    pub fn mapped(&self) -> usize {
        self.faces.iter().filter(|f| f.map.is_some()).count()
    }

    /// The face that draws `ch` in `style` (bit 0 bold, bit 1 italic): the
    /// first configured family with the char at that weight and style,
    /// else the system fallback's choice. With `COLOR` in `style`, Segoe
    /// UI Emoji comes first.
    pub fn face_for(&mut self, ch: char, style: u8) -> Option<FaceId> {
        let style = style & (3 | COLOR);
        let key = (ch as u32, style);
        if let Some(&answer) = self.chars.get(&key) {
            return answer;
        }
        let answer = self.lookup(ch, style);
        self.chars.insert(key, answer);
        answer
    }

    fn lookup(&mut self, ch: char, style: u8) -> Option<FaceId> {
        brizna_trace::span!("fallback lookup");
        if self.dw.is_none() && !self.failed {
            let t0 = std::time::Instant::now();
            match DWrite::new(&self.names) {
                Ok(dw) => {
                    eprintln!("font: fallback ready in {} ms", t0.elapsed().as_millis());
                    self.dw = Some(dw);
                }
                Err(e) => {
                    eprintln!("font: no fallback, DirectWrite failed: {e}");
                    self.failed = true;
                }
            }
        }
        let dw = self.dw.as_ref()?;
        self.lookups += 1;
        let (weight, slant) = weight_style(style);
        let color = style & COLOR != 0;
        let has = |f: &IDWriteFont| unsafe { f.HasCharacter(ch as u32) }.is_ok_and(|b| b.as_bool());
        let configured = dw
            .emoji
            .iter()
            .filter(|_| color)
            .chain(&dw.families)
            .filter_map(|fam| unsafe { fam.GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, slant) }.ok())
            .find(has);
        let font = configured.or_else(|| {
            let one = OneChar::new(ch, dw.locale);
            let len = one.len;
            let source: IDWriteTextAnalysisSource = one.into();
            let (mut mapped_len, mut font, mut scale) = (0, None, 1.0);
            unsafe {
                dw.fallback.MapCharacters(
                    &source,
                    0,
                    len,
                    None::<&IDWriteFontCollection>,
                    PCWSTR::null(),
                    weight,
                    slant,
                    DWRITE_FONT_STRETCH_NORMAL,
                    &mut mapped_len,
                    &mut font,
                    &mut scale,
                )
            }
            .ok()?;
            font.filter(has)
        })?;
        let (mut path, mut index) = font_file(&font)?;
        let emoji = path.file_name().is_some_and(|n| n.eq_ignore_ascii_case(EMOJI_FILE));
        if emoji
            && !color
            && let Some(sym) = dw.symbol.as_ref()
            && let Some(f) =
                unsafe { sym.GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, slant) }.ok().filter(has)
            && let Some(file) = font_file(&f)
        {
            (path, index) = file;
        }
        Some(self.face_id(path, index))
    }

    /// The id of the face at `(path, index)`, added if new.
    fn face_id(&mut self, path: PathBuf, index: u32) -> FaceId {
        if let Some(i) = self.faces.iter().position(|f| f.path == path && f.index == index) {
            return i as FaceId;
        }
        self.faces.push(Face { path, index, map: None, used: 0 });
        (self.faces.len() - 1) as FaceId
    }

    /// The bytes of face `id`'s file and its index in it, mapping the file
    /// if needed (and unmapping the least recently used past
    /// `MAX_MAPPED`).
    pub fn data(&mut self, id: FaceId) -> Option<(&[u8], u32)> {
        let i = id as usize;
        if i >= self.faces.len() {
            return None;
        }
        self.tick += 1;
        self.faces[i].used = self.tick;
        if self.faces[i].map.is_none() {
            if self.mapped() >= MAX_MAPPED {
                let lru =
                    (0..self.faces.len()).filter(|&j| self.faces[j].map.is_some()).min_by_key(|&j| self.faces[j].used);
                if let Some(j) = lru {
                    self.faces[j].map = None;
                }
            }
            let map = Mapped::open(&self.faces[i].path);
            if map.is_none() {
                eprintln!("font: cannot map {}", self.faces[i].path.display());
            }
            self.faces[i].map = map;
        }
        let f = &self.faces[i];
        Some((f.map.as_ref()?.bytes(), f.index))
    }

    /// Unmaps every file (tests: glyphs already drawn must not need them).
    #[cfg(test)]
    pub fn unmap_all(&mut self) {
        for f in &mut self.faces {
            f.map = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_keeps_at_most_eight_files_mapped() {
        let dir = std::env::temp_dir().join(format!("brizna-fallback-lru-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut fb = Fallback::new(&[]);
        let ids: Vec<FaceId> = (0..MAX_MAPPED + 2)
            .map(|i| {
                let path = dir.join(format!("{i}.bin"));
                std::fs::write(&path, [i as u8; 64]).unwrap();
                fb.face_id(path, 0)
            })
            .collect();
        // The same file and index is the same face.
        assert_eq!(fb.face_id(dir.join("0.bin"), 0), ids[0]);
        assert_ne!(fb.face_id(dir.join("0.bin"), 1), ids[0]);
        for &id in &ids[..MAX_MAPPED] {
            assert_eq!(fb.data(id).unwrap().0, [id as u8; 64]);
        }
        assert_eq!(fb.mapped(), MAX_MAPPED);
        // Face 0 is used again: face 1 is now the least recently used.
        fb.data(ids[0]).unwrap();
        fb.data(ids[MAX_MAPPED]).unwrap();
        assert_eq!(fb.mapped(), MAX_MAPPED);
        assert!(fb.faces[ids[0] as usize].map.is_some());
        assert!(fb.faces[ids[1] as usize].map.is_none());
        // An unmapped face maps again on its next use.
        assert_eq!(fb.data(ids[1]).unwrap().0, [1; 64]);
        assert!(fb.faces[ids[2] as usize].map.is_none());
        assert_eq!(fb.mapped(), MAX_MAPPED);
        // A file that is gone is not mapped; nothing else changes.
        let gone = fb.face_id(dir.join("missing.bin"), 0);
        assert!(fb.data(gone).is_none());
        fb.unmap_all();
        assert_eq!(fb.mapped(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_created_until_a_lookup() {
        let fb = Fallback::new(&["Some Family".into()]);
        assert!(!fb.active());
        assert_eq!(fb.lookups(), 0);
    }

    #[test]
    fn system_fallback_finds_hiragana() {
        let mut fb = Fallback::new(&[]);
        let id = fb.face_for('あ', 0).expect("no system font has あ");
        assert!(fb.active());
        let (data, index) = fb.data(id).unwrap();
        let font = swash::FontRef::from_index(data, index as usize).expect("not a font");
        assert_ne!(font.charmap().map('あ'), 0);
        // Cached: the second lookup does not reach DirectWrite.
        let n = fb.lookups();
        assert_eq!(fb.face_for('あ', 0), Some(id));
        assert_eq!(fb.lookups(), n);
    }

    #[test]
    fn a_private_use_char_with_nothing_configured_is_a_cached_miss() {
        let mut fb = Fallback::new(&[]);
        assert_eq!(fb.face_for('\u{f115}', 0), None);
        let n = fb.lookups();
        assert_eq!(n, 1);
        assert_eq!(fb.face_for('\u{f115}', 0), None);
        assert_eq!(fb.lookups(), n);
        // Another style is another question.
        assert_eq!(fb.face_for('\u{f115}', 1), None);
        assert_eq!(fb.lookups(), n + 1);
    }

    #[test]
    fn text_symbols_with_an_emoji_form_are_drawn_by_segoe_ui_symbol() {
        let mut fb = Fallback::new(&[]);
        for ch in ['\u{2733}', '\u{2764}', '\u{26a0}'] {
            let id = fb.face_for(ch, 0).unwrap_or_else(|| panic!("no font has {ch:?}"));
            let path = &fb.faces[id as usize].path;
            let name = path.file_name().unwrap().to_string_lossy().to_ascii_lowercase();
            assert_ne!(name, EMOJI_FILE, "{ch:?} drawn by {}", path.display());
        }
    }

    #[test]
    fn emoji_presentation_is_drawn_by_segoe_ui_emoji() {
        // A configured family is asked after Segoe UI Emoji: Segoe UI
        // Symbol has ❤ too, as a monochrome symbol.
        let mut fb = Fallback::new(&[SYMBOL_FAMILY.into()]);
        let file = |fb: &Fallback, id: FaceId| {
            fb.faces[id as usize].path.file_name().unwrap().to_string_lossy().to_ascii_lowercase()
        };
        for ch in ['\u{2764}', '\u{26a0}', '😀', '🚀'] {
            let id = fb.face_for(ch, COLOR).unwrap_or_else(|| panic!("no font has {ch:?}"));
            assert_eq!(file(&fb, id), EMOJI_FILE, "{ch:?}");
            // Bold asks the same family.
            assert_eq!(fb.face_for(ch, COLOR | 1), Some(id));
        }
        // The text form is another question, with another answer.
        let text = fb.face_for('\u{2764}', 0).unwrap();
        assert_ne!(file(&fb, text), EMOJI_FILE);
    }

    #[test]
    fn a_missing_family_is_skipped() {
        let mut fb = Fallback::new(&["No Such Family 1234".into()]);
        assert!(fb.face_for('あ', 0).is_some());
        assert!(fb.dw.as_ref().unwrap().families.is_empty());
    }
}
