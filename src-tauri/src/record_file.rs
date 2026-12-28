//! Only the native picker supplies paths. The webview gets a single-use selection.
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Default)]
pub struct Selection(Mutex<(u32, Option<PathBuf>)>);

impl Selection {
    fn choose(&self, mut path: PathBuf) -> Result<(u32, String), String> {
        if path.extension().is_none() {
            path.set_extension("wav");
        }
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
        {
            return Err("Choose a new .wav file".into());
        }
        // The writer still uses exclusive creation, even if another app races us.
        if path.try_exists().map_err(|e| e.to_string())? {
            return Err("That file already exists. Choose a new WAV name.".into());
        }
        let name = path
            .file_name()
            .ok_or("Choose a file")?
            .to_string_lossy()
            .into_owned();
        let mut slot = self.0.lock().expect("recording selection");
        slot.0 = slot.0.wrapping_add(1);
        slot.1 = Some(path);
        Ok((slot.0, name))
    }

    pub fn take(&self, id: u32) -> Result<PathBuf, String> {
        let mut slot = self.0.lock().expect("recording selection");
        if slot.0 == id {
            if let Some(path) = slot.1.take() {
                return Ok(path);
            }
        }
        Err("Choose a new recording file".into())
    }
}

#[tauri::command]
pub async fn choose_recording_file(
    app: tauri::AppHandle,
    selection: tauri::State<'_, Selection>,
) -> Result<Option<(u32, String)>, String> {
    use tauri_plugin_dialog::DialogExt;
    let Some(file) = app
        .dialog()
        .file()
        .set_title("Choose a new recording file")
        .set_file_name("linuxmeeter.wav")
        .add_filter("Stereo WAV", &["wav"])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    selection
        .choose(file.into_path().map_err(|e| e.to_string())?)
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_selection_can_be_used_once() {
        let slot = Selection::default();
        let dir = std::env::temp_dir().join(format!("lm-picker-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let (old, _) = slot.choose(dir.join("first.WAV")).unwrap();
        let (current, name) = slot.choose(dir.join("second")).unwrap();
        assert_eq!(name, "second.wav");
        assert!(!dir.join(&name).exists());
        assert!(slot.choose(dir.join("invalid.mp3")).is_err());
        std::fs::create_dir(dir.join("existing.wav")).unwrap();
        assert!(slot.choose(dir.join("existing.wav")).is_err());
        assert!(slot.take(old).is_err());
        assert_eq!(slot.take(current).unwrap(), dir.join(name));
        assert!(slot.take(current).is_err());
        std::fs::remove_dir(dir.join("existing.wav")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
