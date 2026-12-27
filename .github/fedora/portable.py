"""Apply the user-local package policy at build time, outside the upstream branch."""
from pathlib import Path

path = Path("src-tauri/src/updater.rs")
code = path.read_text()
changes = [
    ('pub const REPO: &str = "Schnubbirunkel/linuxmeeter";',
     'pub const REPO: &str = "josh-hemphill/linuxmeeter";'),
    ('let platform = Platform::detect();\n    let http = client()?;',
     '''// Portable builds are managed by the restore kit. Never offer a system package.
    if cfg!(target_os = "linux") {
        return Ok(UpdateInfo {
            channel, platform: Platform::Unsupported, current_version: BUILD_VERSION.into(),
            current_sha: BUILD_SHA.into(), available: false, latest: String::new(),
            release_url: format!("https://github.com/{REPO}/releases"), asset: None,
        });
    }
    let platform = Platform::detect();
    let http = client()?;'''),
    ('if platform == Platform::Unsupported {',
     'if cfg!(target_os = "linux") || platform == Platform::Unsupported {'),
]
for before, after in changes:
    if code.count(before) != 1:
        raise SystemExit("Review the upstream updater before building this revision")
    code = code.replace(before, after)
path.write_text(code)
