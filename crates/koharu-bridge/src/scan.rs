//! Read-only scanning of the workspace folder layout: series, chapters, and
//! page files, with the same IDs and natural order as the v0 bridge.

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use serde_json::Value;
use sha1::{Digest as _, Sha1};

/// Folder names never scanned for series, lowercased.
const SKIP_DIR_NAMES: [&str; 3] = ["docs", "mihon-extension", "node_modules"];
/// Page file extensions accepted, lowercased without the dot.
const IMAGE_EXTS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "avif", "jxl"];
/// The deepest a series folder may sit below the library root.
const MAX_DEPTH: u32 = 4;

#[derive(Clone, Debug)]
pub struct PageFile {
    pub path: PathBuf,
    pub ext: String,
    /// The page file's modification time in unix ms; `None` for rendered cache pages.
    pub mtime_ms: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct ScannedChapter {
    pub id: String,
    pub title: String,
    /// English display title for this chapter's translated variant, from the
    /// series' `chapter-titles.json` keyed by the chapter folder name; the
    /// original variant keeps `title`.
    pub translated_title: Option<String>,
    /// Optional chapter label (e.g. "Machine-translated") from the series'
    /// `chapter-labels.json`, keyed by chapter folder name.
    pub label: Option<String>,
    pub number: Option<u64>,
    pub original: Vec<PageFile>,
    pub translated: Vec<PageFile>,
    pub updated_at: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct ScannedSeries {
    pub id: String,
    pub rel_path: String,
    pub title: String,
    pub artist: Option<String>,
    pub description: Option<String>,
    pub source: Option<String>,
    pub chapters: Vec<ScannedChapter>,
}

/// Deterministic natural sort matching v0's comparator: digit runs compare by
/// numeric value, other runs by UTF-16 code unit.
pub fn natural_compare(a: &str, b: &str) -> Ordering {
    let ax = chunks(a);
    let bx = chunks(b);
    let shared = ax.len().min(bx.len());
    for i in 0..shared {
        let x = ax[i];
        let y = bx[i];
        let xd = x.as_bytes()[0].is_ascii_digit();
        let yd = y.as_bytes()[0].is_ascii_digit();
        if xd && yd {
            let xs = strip_leading_zeros(x);
            let ys = strip_leading_zeros(y);
            if xs.len() != ys.len() {
                return xs.len().cmp(&ys.len());
            }
            if xs != ys {
                return xs.as_bytes().cmp(ys.as_bytes());
            }
            if x.len() != y.len() {
                return x.len().cmp(&y.len());
            }
            if x != y {
                return cmp_utf16(x, y);
            }
        } else if xd != yd {
            return if xd {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        } else if x != y {
            return cmp_utf16(x, y);
        }
    }
    ax.len().cmp(&bx.len()).then_with(|| cmp_utf16(a, b))
}

fn chunks(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut prev_digit = None;
    for (i, ch) in s.char_indices() {
        let digit = ch.is_ascii_digit();
        if let Some(prev) = prev_digit
            && digit != prev
        {
            out.push(&s[start..i]);
            start = i;
        }
        prev_digit = Some(digit);
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

fn strip_leading_zeros(digits: &str) -> &str {
    let stripped = digits.trim_start_matches('0');
    if stripped.is_empty() { "0" } else { stripped }
}

fn cmp_utf16(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Leading integer of a chapter folder name, or `None`.
pub fn parse_chapter_number(name: &str) -> Option<u64> {
    let digits: String = name.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

/// Lowercase extension without the dot, matching v0's `extOf`.
pub fn ext_of(name: &str) -> Option<String> {
    let i = name.rfind('.')?;
    if i == 0 || i + 1 == name.len() {
        return None;
    }
    Some(name[i + 1..].to_lowercase())
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// SHA-1 hex of a series folder's root-relative POSIX path.
pub fn series_id_for(rel_path_posix: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(rel_path_posix.as_bytes());
    hex_lower(&hasher.finalize())
}

/// `<seriesId>:<base64url(utf8 chapter folder name)>` without padding.
pub fn chapter_id_for(series_id: &str, folder_name: &str) -> String {
    format!(
        "{series_id}:{}",
        BASE64_URL_SAFE_NO_PAD.encode(folder_name.as_bytes())
    )
}

fn entries(dir: &Path) -> Vec<(PathBuf, String, fs::FileType)> {
    let mut out = Vec::new();
    let Ok(read) = fs::read_dir(dir) else {
        return out;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        out.push((path, name, kind));
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

fn is_series_dir(dir: &Path) -> bool {
    entries(dir).into_iter().any(|(_, name, kind)| {
        let lower = name.to_lowercase();
        if kind.is_dir() {
            matches!(lower.as_str(), "originals" | "translated" | "translations")
        } else {
            kind.is_file() && (lower == "series.json" || lower.ends_with(".khr"))
        }
    })
}

fn find_series_dirs(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
        for (path, name, kind) in entries(dir) {
            if !kind.is_dir() {
                continue;
            }
            if name.starts_with('.') {
                continue;
            }
            if SKIP_DIR_NAMES.contains(&name.to_lowercase().as_str()) {
                continue;
            }
            if is_series_dir(&path) {
                out.push(path);
                continue;
            }
            if depth < MAX_DEPTH {
                walk(&path, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, 1, &mut out);
    out
}

fn mtime_ms(path: &Path) -> Option<i64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let duration = modified.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(duration.as_millis()).ok()
}

fn list_pages(chapter_dir: &Path) -> Vec<PageFile> {
    let mut pages: Vec<(String, PageFile)> = Vec::new();
    for (path, name, kind) in entries(chapter_dir) {
        if !kind.is_file() || name.starts_with('.') {
            continue;
        }
        let Some(ext) = ext_of(&name) else {
            continue;
        };
        if !IMAGE_EXTS.contains(&ext.as_str()) {
            continue;
        }
        let mtime = mtime_ms(&path);
        pages.push((
            name,
            PageFile {
                path,
                ext,
                mtime_ms: mtime,
            },
        ));
    }
    pages.sort_by(|a, b| natural_compare(&a.0, &b.0));
    pages.into_iter().map(|(_, page)| page).collect()
}

struct SeriesMeta {
    title: Option<String>,
    artist: Option<String>,
    source: Option<String>,
}

fn read_series_meta(dir: &Path) -> Option<SeriesMeta> {
    let raw = fs::read_to_string(dir.join("series.json")).ok()?;
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let value: Value = serde_json::from_str(raw).ok()?;
    let object = value.as_object()?;
    let field = |key: &str| -> Option<String> {
        let text = object.get(key)?.as_str()?.trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    Some(SeriesMeta {
        title: field("series"),
        artist: field("artist"),
        source: field("source"),
    })
}

fn read_chapter_titles(dir: &Path) -> HashMap<String, String> {
    read_chapter_map(dir, "chapter-titles.json")
}

fn read_chapter_labels(dir: &Path) -> HashMap<String, String> {
    read_chapter_map(dir, "chapter-labels.json")
}

fn read_chapter_map(dir: &Path, file: &str) -> HashMap<String, String> {
    let Ok(raw) = fs::read_to_string(dir.join(file)) else {
        return HashMap::new();
    };
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) else {
        return HashMap::new();
    };
    map.into_iter()
        .filter_map(|(name, value)| {
            let title = value.as_str()?.trim();
            (!title.is_empty()).then(|| (name, title.to_owned()))
        })
        .collect()
}

fn relative_posix(root: &Path, dir: &Path) -> String {
    let relative = dir.strip_prefix(root).unwrap_or(dir);
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Scans every series under `root`. `resolve_project` turns a chapter's `.khr`
/// project (with its chapter id and folder-translated pages) into the pages
/// the translated variant serves.
pub fn scan_library(
    root: &Path,
    mut resolve_project: impl FnMut(&Path, &str, &[PageFile]) -> Vec<PageFile>,
) -> Vec<ScannedSeries> {
    let mut series = Vec::new();
    for dir in find_series_dirs(root) {
        series.push(build_series(root, &dir, &mut resolve_project));
    }
    series.sort_by(|a, b| {
        natural_compare(&a.title, &b.title).then_with(|| cmp_utf16(&a.rel_path, &b.rel_path))
    });
    series
}

fn build_series(
    root: &Path,
    dir: &Path,
    resolve_project: &mut impl FnMut(&Path, &str, &[PageFile]) -> Vec<PageFile>,
) -> ScannedSeries {
    let rel_path = relative_posix(root, dir);
    let id = series_id_for(&rel_path);
    let dir_entries = entries(dir);

    let mut originals_name = None;
    let mut translated_name: Option<String> = None;
    let mut projects: HashMap<String, PathBuf> = HashMap::new();
    for (path, name, kind) in &dir_entries {
        let lower = name.to_lowercase();
        if kind.is_dir() {
            if lower == "originals" && originals_name.is_none() {
                originals_name = Some(name.clone());
            } else if lower == "translated" {
                translated_name = Some(name.clone());
            } else if lower == "translations" && translated_name.is_none() {
                translated_name = Some(name.clone());
            }
        } else if kind.is_file() && lower.ends_with(".khr") {
            let stem = name[..name.len() - 4].to_owned();
            projects.insert(stem, path.clone());
        }
    }

    let collect = |variant: &Option<String>| -> HashMap<String, Vec<PageFile>> {
        let mut map = HashMap::new();
        let Some(variant) = variant else {
            return map;
        };
        for (path, name, kind) in entries(&dir.join(variant)) {
            if !kind.is_dir() || name.starts_with('.') {
                continue;
            }
            map.insert(name, list_pages(&path));
        }
        map
    };
    let mut originals = collect(&originals_name);
    let mut translated_folders = collect(&translated_name);
    let translated_titles = read_chapter_titles(dir);
    let labels = read_chapter_labels(dir);

    let mut names: HashSet<String> = HashSet::new();
    names.extend(originals.keys().cloned());
    names.extend(translated_folders.keys().cloned());
    let mut names: Vec<String> = names.into_iter().collect();
    names.sort_by(|a, b| natural_compare(a, b));

    let mut chapters = Vec::new();
    for name in names {
        let original = originals.remove(&name).unwrap_or_default();
        let folder_translated = translated_folders.remove(&name).unwrap_or_default();
        let project = projects.remove(&name);
        let translated = match &project {
            Some(path) => {
                let chapter_id = chapter_id_for(&id, &name);
                resolve_project(path, &chapter_id, &folder_translated)
            }
            None => folder_translated.clone(),
        };
        if original.is_empty() && translated.is_empty() {
            continue;
        }
        let mut updated_at = None;
        for page in original.iter().chain(folder_translated.iter()) {
            if let Some(mtime) = page.mtime_ms {
                updated_at = Some(updated_at.map_or(mtime, |current: i64| current.max(mtime)));
            }
        }
        if let Some(path) = &project
            && let Some(mtime) = mtime_ms(path)
        {
            updated_at = Some(updated_at.map_or(mtime, |current: i64| current.max(mtime)));
        }
        chapters.push(ScannedChapter {
            id: chapter_id_for(&id, &name),
            title: name.clone(),
            translated_title: translated_titles.get(&name).cloned(),
            label: labels.get(&name).cloned(),
            number: parse_chapter_number(&name),
            original,
            translated,
            updated_at,
        });
    }

    let meta = read_series_meta(dir);
    let title = meta
        .as_ref()
        .and_then(|meta| meta.title.clone())
        .unwrap_or_else(|| {
            dir.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    let depth_parent_is_root = !rel_path.contains('/');
    let parent_artist = if depth_parent_is_root {
        None
    } else {
        dir.parent()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
    };
    let artist = meta
        .as_ref()
        .and_then(|meta| meta.artist.clone())
        .or(parent_artist);
    let source = meta.and_then(|meta| meta.source);

    ScannedSeries {
        id,
        rel_path,
        title,
        artist,
        description: None,
        source,
        chapters,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn ids_match_v0_known_values() {
        assert_eq!(
            series_id_for("Artist A (Pixiv)/Series One"),
            "d7789d852b41fff612791838d3c2aac6faee6290"
        );
        assert_eq!(
            series_id_for("Artist/Series"),
            "2fcdf9ccef9f04c65fec5a377093c382825afa49"
        );
        assert_eq!(
            series_id_for("Artist (Pixiv)/01 灰原哀の当て"),
            "54594bf848a17d6dbb3abc2b0ff263e14052eb66"
        );
        assert_eq!(
            chapter_id_for("d7789d852b41fff612791838d3c2aac6faee6290", "1 First"),
            "d7789d852b41fff612791838d3c2aac6faee6290:MSBGaXJzdA"
        );
        assert_eq!(
            chapter_id_for(
                "54594bf848a17d6dbb3abc2b0ff263e14052eb66",
                "01 灰原哀の手当て"
            ),
            "54594bf848a17d6dbb3abc2b0ff263e14052eb66:MDEg54Gw5Y6f5ZOA44Gu5omL5b2T44Gm"
        );
    }

    #[test]
    fn natural_order_matches_v0() {
        let mut names = vec!["10 Tenth", "2 Second", "3 Third", "1 First"];
        names.sort_by(|a, b| natural_compare(a, b));
        assert_eq!(names, ["1 First", "2 Second", "3 Third", "10 Tenth"]);

        let mut zeros = vec!["001", "01", "1", "2", "10"];
        zeros.sort_by(|a, b| natural_compare(a, b));
        assert_eq!(zeros, ["1", "01", "001", "2", "10"]);

        assert_eq!(
            natural_compare("a02b", "a2b"),
            Ordering::Greater,
            "fewer leading zeros sorts first"
        );
        assert_eq!(natural_compare("2 Two", "10 Ten"), Ordering::Less);
        assert_eq!(natural_compare("same", "same"), Ordering::Equal);
    }

    #[test]
    fn chapter_number_and_extension() {
        assert_eq!(parse_chapter_number("01 Title"), Some(1));
        assert_eq!(parse_chapter_number("0010"), Some(10));
        assert_eq!(parse_chapter_number("Chapter 1"), None);
        assert_eq!(parse_chapter_number("0 x"), Some(0));
        assert_eq!(parse_chapter_number("٢ arabic"), None);
        assert_eq!(ext_of("01.JPG").as_deref(), Some("jpg"));
        assert_eq!(ext_of("noext"), None);
        assert_eq!(ext_of("trailing."), None);
        assert_eq!(ext_of(".hidden.png").as_deref(), Some("png"));
    }

    #[test]
    fn scans_v0_fixture_with_aliases_depth_and_projects() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let put = |rel: &str, bytes: &[u8]| {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        };
        put(
            "Artist A (Pixiv)/Series One/series.json",
            br#"{"series":"Series One","artist":"Artist A","source":"https://example.invalid/1"}"#,
        );
        put("Artist A (Pixiv)/Series One/originals/1 First/01.jpg", b"a");
        put("Artist A (Pixiv)/Series One/originals/1 First/02.PNG", b"b");
        put("Artist A (Pixiv)/Series One/originals/1 First/10.jpg", b"c");
        put(
            "Artist A (Pixiv)/Series One/originals/1 First/notes.txt",
            b"x",
        );
        put(
            "Artist A (Pixiv)/Series One/originals/1 First/.hidden.png",
            b"x",
        );
        put(
            "Artist A (Pixiv)/Series One/originals/2 Second/01.jpg",
            b"a",
        );
        put(
            "Artist A (Pixiv)/Series One/translated/2 Second/01.png",
            b"b",
        );
        put(
            "Artist A (Pixiv)/Series One/originals/10 Tenth/01.webp",
            b"c",
        );
        fs::create_dir_all(root.join("Artist A (Pixiv)/Series One/translated/10 Tenth")).unwrap();
        put(
            "Artist A (Pixiv)/Series One/translated/3 Third/01.png",
            b"d",
        );

        // Legacy alias only.
        put("Artist A (Pixiv)/Series Plain/originals/Solo/01.jpg", b"a");
        put(
            "Artist A (Pixiv)/Series Plain/translations/Solo/01.png",
            b"b",
        );

        // Both translated/ and translations/: translated/ wins.
        put(
            "Artist A (Pixiv)/Series Both/translations/Solo/01.png",
            b"legacy",
        );
        put(
            "Artist A (Pixiv)/Series Both/translated/Solo/01.webp",
            b"canonical",
        );

        // English titles for translated variants are read from the series' sidecar.
        put(
            "Artist A (Pixiv)/Series One/chapter-titles.json",
            br#"{"1 First": "1 First (EN)", "": "", "missing": "2"}"#,
        );
        put(
            "Artist A (Pixiv)/Series One/chapter-labels.json",
            br#"{"01 Project": "Machine-translated", "missing": "x", "": "y"}"#,
        );

        // Bad metadata falls back, natural order 2 before 10.
        put("Artist B/Series BadJson/series.json", b"{ nope");
        put("Artist B/Series BadJson/originals/2 Two/01.jpg", b"a");
        put("Artist B/Series BadJson/originals/10 Ten/01.jpg", b"b");

        // Depth 4 included, depth 5 excluded, skipped roots excluded.
        put("Artist C/L1/L2/Series Depth4/originals/01 x/01.jpg", b"a");
        put(
            "Artist C/L1/L2/L3/Series Depth5/originals/01 x/01.jpg",
            b"a",
        );
        put("docs/Docs Series/originals/01 x/01.jpg", b"a");
        put("node_modules/Pkg Series/originals/01 x/01.jpg", b"a");
        put(".hidden/Hidden Series/originals/01 x/01.jpg", b"a");

        // Qualifying parent hides its children.
        put("Artist D/Parent Series/originals/01 x/01.jpg", b"a");
        put(
            "Artist D/Parent Series/Child Series/originals/01 x/01.jpg",
            b"a",
        );

        // A real .khr attaches by chapter folder name (and makes its own chapter).
        let project_path = root.join("Artist A (Pixiv)/Series One/01 Project.khr");
        let mut session =
            koharu_scene::Session::create(&project_path, koharu_scene::Meta::default()).unwrap();
        let change = session
            .apply(koharu_scene::Edit {
                label: "test".into(),
                ops: vec![koharu_scene::Op::AddPage {
                    id: None,
                    index: 0,
                    size: Some(koharu_scene::Size {
                        width: 64,
                        height: 64,
                    }),
                    background: None,
                    region: None,
                    name: None,
                }],
            })
            .unwrap();
        assert_eq!(change.pages.added.len(), 1);
        drop(session);
        put(
            "Artist A (Pixiv)/Series One/originals/01 Project/01.jpg",
            b"a",
        );

        let series = scan_library(root, |khr, _id, folder| {
            if khr.ends_with("01 Project.khr") {
                vec![PageFile {
                    path: PathBuf::new(),
                    ext: "jpg".into(),
                    mtime_ms: None,
                }]
            } else {
                folder.to_vec()
            }
        });
        let titles: Vec<_> = series.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Parent Series",
                "Series BadJson",
                "Series Both",
                "Series Depth4",
                "Series One",
                "Series Plain"
            ]
        );
        let one = series.iter().find(|s| s.title == "Series One").unwrap();
        let chapter_titles: Vec<_> = one.chapters.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(
            chapter_titles,
            ["1 First", "01 Project", "2 Second", "3 Third", "10 Tenth"]
        );
        let project_chapter = &one.chapters[1];
        assert_eq!(project_chapter.number, Some(1));
        assert_eq!(project_chapter.original.len(), 1);
        assert_eq!(project_chapter.translated.len(), 1);
        let first = &one.chapters[0];
        assert_eq!(first.translated_title.as_deref(), Some("1 First (EN)"));
        assert_eq!(project_chapter.translated_title, None);
        assert_eq!(first.label, None);
        assert_eq!(project_chapter.label.as_deref(), Some("Machine-translated"));
        assert_eq!(
            first
                .original
                .iter()
                .map(|p| p.ext.as_str())
                .collect::<Vec<_>>(),
            ["jpg", "png", "jpg"]
        );
        assert_eq!(first.number, Some(1));
        let fifth = &one.chapters[4];
        assert_eq!(fifth.number, Some(10));
        assert_eq!(fifth.original.len(), 1);
        assert_eq!(fifth.translated.len(), 0);

        let both = series.iter().find(|s| s.title == "Series Both").unwrap();
        assert_eq!(both.chapters[0].translated[0].ext, "webp");
        let plain = series.iter().find(|s| s.title == "Series Plain").unwrap();
        assert_eq!(plain.chapters[0].number, None);
        assert_eq!(plain.chapters[0].translated.len(), 1);
        assert_eq!(plain.artist.as_deref(), Some("Artist A (Pixiv)"));
        assert_eq!(plain.source, None);
        let bad = series.iter().find(|s| s.title == "Series BadJson").unwrap();
        assert_eq!(
            bad.chapters
                .iter()
                .map(|c| c.title.as_str())
                .collect::<Vec<_>>(),
            ["2 Two", "10 Ten"]
        );
        let depth4 = series.iter().find(|s| s.title == "Series Depth4").unwrap();
        assert_eq!(depth4.artist.as_deref(), Some("L2"));
        let parent = series.iter().find(|s| s.title == "Parent Series").unwrap();
        assert_eq!(parent.artist.as_deref(), Some("Artist D"));
    }

    #[test]
    fn empty_folder_chapter_takes_its_pages_from_the_project() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("Artist/Series");
        fs::create_dir_all(dir.join("originals/02 Project Only")).unwrap();
        let project_path = dir.join("02 Project Only.khr");
        let mut session =
            koharu_scene::Session::create(&project_path, koharu_scene::Meta::default()).unwrap();
        session
            .apply(koharu_scene::Edit {
                label: "test".into(),
                ops: vec![koharu_scene::Op::AddPage {
                    id: None,
                    index: 0,
                    size: Some(koharu_scene::Size {
                        width: 32,
                        height: 48,
                    }),
                    background: None,
                    region: None,
                    name: None,
                }],
            })
            .unwrap();
        drop(session);

        let cache = tmp.path().join("cache");
        let series = scan_library(root, |khr, id, folder| {
            crate::project::resolve_translated(&cache, khr, id, folder, false, &mut Vec::new())
        });
        assert_eq!(series.len(), 1);
        let chapters = &series[0].chapters;
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters[0].title, "02 Project Only");
        assert_eq!(chapters[0].original.len(), 0);
        assert_eq!(chapters[0].translated.len(), 1);

        // A .khr with no chapter folder of that name is not a chapter.
        let stray = dir.join("03 Stray.khr");
        fs::copy(&project_path, &stray).unwrap();
        let series = scan_library(root, |khr, _id, folder| {
            if khr.ends_with("02 Project Only.khr") {
                vec![PageFile {
                    path: PathBuf::new(),
                    ext: "jpg".into(),
                    mtime_ms: None,
                }]
            } else {
                folder.to_vec()
            }
        });
        assert_eq!(series[0].chapters.len(), 1);
        assert_eq!(series[0].chapters[0].title, "02 Project Only");
    }
}
