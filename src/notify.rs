use std::io::Write;

use crate::paths;
use crate::util;

pub enum Sent {
    ToastOk,
    ToastFailedFile { err: String },
    FileOk,
    Failed,
    None,
}

impl Sent {
    pub fn log_line(&self) -> String {
        match self {
            Sent::ToastOk => "notify toast ok".into(),
            Sent::ToastFailedFile { err } => {
                let err = err.replace(['\n', '\r'], " ");
                format!("notify toast failed: {err} -> file")
            }
            Sent::FileOk => "notify file ok".into(),
            Sent::Failed => "notify delivery failed".into(),
            Sent::None => "notify none".into(),
        }
    }
}

/// Send a user-visible notice. `method` is toast | file | none.
/// Toast failures fall back to file. Non-Windows always uses file for "toast".
pub fn send(method: &str, message: &str) -> Sent {
    match method {
        "none" => Sent::None,
        "file" => {
            if write_file(message).is_ok() {
                Sent::FileOk
            } else {
                Sent::Failed
            }
        }
        _ => {
            #[cfg(windows)]
            {
                match toast(message) {
                    Ok(()) => Sent::ToastOk,
                    Err(e) => {
                        if write_file(message).is_ok() {
                            Sent::ToastFailedFile { err: e }
                        } else {
                            Sent::Failed
                        }
                    }
                }
            }
            #[cfg(not(windows))]
            {
                if write_file(message).is_err() {
                    return Sent::Failed;
                }
                Sent::ToastFailedFile {
                    err: "unsupported platform".into(),
                }
            }
        }
    }
}

fn write_file(message: &str) -> std::io::Result<()> {
    let p = paths::notify_file_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let line = format!("{} {}\n", util::now(), message);
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)?
        .write_all(line.as_bytes())?;
    eprintln!("{message}");
    Ok(())
}

#[cfg(windows)]
fn toast(message: &str) -> Result<(), String> {
    // PowerShell's AUMID works without registering an AppID (no admin).
    winrt_notification::Toast::new(winrt_notification::Toast::POWERSHELL_APP_ID)
        .title("dayloop")
        .text1(message)
        .show()
        .map_err(|e| e.to_string())
}
