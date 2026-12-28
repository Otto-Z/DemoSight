//! The system's own windows for choosing a file. They wait for the person, so call them from
//! a thread of their own.

use std::path::{Path, PathBuf};

/// What files a dialog offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Demo,
    Notes,
    Video,
}

impl FileKind {
    /// Pairs of a name and a pattern, each ended by a zero, and one more zero at the end.
    #[cfg(windows)]
    fn filter(self) -> &'static str {
        match self {
            Self::Demo => "CS2 demo (*.dem)\0*.dem\0所有文件\0*.*\0\0",
            Self::Notes => "笔记 (*.json)\0*.json\0\0",
            Self::Video => "视频 (*.mp4)\0*.mp4\0\0",
        }
    }

    #[cfg(windows)]
    fn extension(self) -> &'static str {
        match self {
            Self::Demo => "dem",
            Self::Notes => "json",
            Self::Video => "mp4",
        }
    }
}

/// Ask for an existing file. `None` when the person cancels.
pub fn choose_file(title: &str, kind: FileKind) -> Option<PathBuf> {
    ask(title, kind, None, false)
}

/// Ask where to write a file, suggesting a name.
pub fn choose_new_file(title: &str, kind: FileKind, name: &str) -> Option<PathBuf> {
    ask(title, kind, Some(name), true)
}

/// Ask which folder to save a series of videos into, using a save dialog pre-filled with the
/// first file's name so the modern Explorer picker is shown without an overwrite prompt.
pub fn choose_save_folder(title: &str, sample_name: &str) -> Option<PathBuf> {
    let chosen = ask(title, FileKind::Video, Some(sample_name), false)?;
    chosen.parent().map(Path::to_path_buf)
}

/// Show a file in the system's file manager, without waiting for that.
#[cfg(windows)]
pub fn show_in_folder(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // The file manager reads its own command line, where only the path is quoted.
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn()?;
    Ok(())
}

#[cfg(not(windows))]
pub fn show_in_folder(_path: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Open a folder in the system's file manager, without waiting for it.
#[cfg(windows)]
pub fn open_folder(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    if !path.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "folder does not exist",
        ));
    }
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("\"{}\"", path.display()))
        .spawn()?;
    Ok(())
}

#[cfg(not(windows))]
pub fn open_folder(_path: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(windows)]
fn ask(
    title: &str,
    kind: FileKind,
    new_name: Option<&str>,
    prompt_overwrite: bool,
) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY,
        OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    const PATH_CAPACITY: usize = 32_768;
    let wide = |words: &str| -> Vec<u16> { words.encode_utf16().chain([0]).collect() };
    let filter: Vec<u16> = kind.filter().encode_utf16().collect();
    let extension = wide(kind.extension());
    let title = wide(title);
    let mut path = vec![0u16; PATH_CAPACITY];
    if let Some(name) = new_name {
        let name = wide(name);
        let len = name.len().min(PATH_CAPACITY - 1);
        path[..len].copy_from_slice(&name[..len]);
        path[len] = 0;
    }
    // SAFETY: OPENFILENAMEW is plain data for which all zeros means "use the defaults".
    let mut request: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    request.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    request.lpstrFilter = filter.as_ptr();
    request.lpstrDefExt = extension.as_ptr();
    request.lpstrTitle = title.as_ptr();
    request.lpstrFile = path.as_mut_ptr();
    request.nMaxFile = PATH_CAPACITY as u32;
    let common = OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_HIDEREADONLY | OFN_PATHMUSTEXIST;
    // SAFETY: every pointer above is zero-terminated and outlives the call, and `nMaxFile` is
    // the length of the buffer that the call writes to.
    let chosen = unsafe {
        if new_name.is_some() {
            request.Flags = common
                | if prompt_overwrite {
                    OFN_OVERWRITEPROMPT
                } else {
                    0
                };
            GetSaveFileNameW(&mut request)
        } else {
            request.Flags = common | OFN_FILEMUSTEXIST;
            GetOpenFileNameW(&mut request)
        }
    };
    if chosen == 0 {
        return None;
    }
    let length = path.iter().position(|unit| *unit == 0)?;
    Some(std::ffi::OsString::from_wide(&path[..length]).into())
}

#[cfg(not(windows))]
fn ask(
    _title: &str,
    _kind: FileKind,
    _new_name: Option<&str>,
    _prompt_overwrite: bool,
) -> Option<PathBuf> {
    None
}
