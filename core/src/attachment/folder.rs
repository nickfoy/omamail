//! A folder the user chose to save attachments to. Only a folder picked through
//! the desktop's folder chooser in this run may be written to, so a request can
//! never name an arbitrary path.
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Mutex,
};

static CHOSEN: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

fn remember(folder: &Path) {
    if let Ok(mut chosen) = CHOSEN.lock() {
        chosen
            .get_or_insert_with(HashSet::new)
            .insert(folder.to_path_buf());
    }
}

/// The folder `raw` names, when the user chose it in this run and it is still a folder.
pub fn chosen(raw: &str) -> Result<PathBuf, &'static str> {
    let folder = PathBuf::from(raw);
    let known = CHOSEN
        .lock()
        .map_err(|_| "attachment_write_failed")?
        .as_ref()
        .is_some_and(|chosen| chosen.contains(&folder));
    if !known {
        return Err("folder_not_chosen");
    }
    if !folder.is_dir() {
        return Err("folder_missing");
    }
    Ok(folder)
}

/// The local path a chooser's `file://` URI names, percent-escapes decoded.
fn uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(out).ok().map(PathBuf::from)
    }
}

/// What the chooser answered: the folder, or `null` when the user cancelled.
fn answer(uris: Option<Vec<String>>) -> Result<Value, &'static str> {
    let Some(uris) = uris else {
        return Ok(json!({"folder": null}));
    };
    let folder = uris
        .first()
        .and_then(|uri| uri_path(uri))
        .filter(|path| path.is_dir())
        .ok_or("folder_chooser_failed")?;
    remember(&folder);
    Ok(json!({"folder": folder}))
}

/// Asks the desktop for a folder, waiting while the user chooses.
#[cfg(target_os = "linux")]
pub async fn choose() -> Result<Value, &'static str> {
    answer(portal::choose().await?)
}

#[cfg(not(target_os = "linux"))]
pub async fn choose() -> Result<Value, &'static str> {
    Err("folder_chooser_unavailable")
}

#[cfg(target_os = "linux")]
mod portal {
    use futures_util::StreamExt;
    use std::{collections::HashMap, time::Duration};
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    const DESKTOP: &str = "org.freedesktop.portal.Desktop";
    const ROOT: &str = "/org/freedesktop/portal/desktop";
    /// Long enough to browse to a folder; short enough that quitting is never held for long.
    const WAIT: Duration = Duration::from_secs(5 * 60);

    /// The xdg-desktop-portal FileChooser in folder mode: the URIs picked, `None` when cancelled.
    pub async fn choose() -> Result<Option<Vec<String>>, &'static str> {
        const FAILED: &str = "folder_chooser_failed";
        let conn = zbus::Connection::session()
            .await
            .map_err(|_| "folder_chooser_unavailable")?;
        let sender = conn
            .unique_name()
            .ok_or(FAILED)?
            .trim_start_matches(':')
            .replace('.', "_");
        let token = format!(
            "omamail_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        // Listen on the request's path before asking, so a quick answer is not missed.
        let path = format!("{ROOT}/request/{sender}/{token}");
        let request = zbus::Proxy::new(
            &conn,
            DESKTOP,
            path.as_str(),
            "org.freedesktop.portal.Request",
        )
        .await
        .map_err(|_| FAILED)?;
        let mut responses = request
            .receive_signal("Response")
            .await
            .map_err(|_| FAILED)?;
        let chooser = zbus::Proxy::new(&conn, DESKTOP, ROOT, "org.freedesktop.portal.FileChooser")
            .await
            .map_err(|_| "folder_chooser_unavailable")?;
        let mut options: HashMap<&str, Value> = HashMap::new();
        options.insert("handle_token", Value::from(token.as_str()));
        options.insert("directory", Value::from(true));
        options.insert("modal", Value::from(true));
        options.insert("accept_label", Value::from("Save here"));
        let _: OwnedObjectPath = chooser
            .call("OpenFile", &("", "Save attachments to", options))
            .await
            .map_err(|_| "folder_chooser_unavailable")?;
        let Ok(Some(message)) = tokio::time::timeout(WAIT, responses.next()).await else {
            let _: Result<(), _> = request.call("Close", &()).await;
            return Ok(None);
        };
        let (code, results): (u32, HashMap<String, OwnedValue>) =
            message.body().deserialize().map_err(|_| FAILED)?;
        match code {
            0 => {
                let uris = results
                    .get("uris")
                    .and_then(|v| v.try_clone().ok())
                    .and_then(|v| Vec::<String>::try_from(v).ok())
                    .ok_or(FAILED)?;
                Ok(Some(uris))
            }
            1 => Ok(None),
            _ => Err(FAILED),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_chooser_uri_is_decoded_to_its_path() {
        assert_eq!(
            uri_path("file:///home/me/My%20Files/a%25b"),
            Some(PathBuf::from("/home/me/My Files/a%b"))
        );
        assert_eq!(
            uri_path("file://localhost/tmp"),
            Some(PathBuf::from("/tmp"))
        );
        assert_eq!(uri_path("https://example.com/x"), None);
        assert_eq!(uri_path("file://host/x"), None);
        assert_eq!(uri_path("file:///bad%2"), None);
    }

    #[test]
    fn only_a_folder_the_user_chose_may_be_written_to() {
        let root = std::env::temp_dir().join(format!("omamail-folder-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let raw = root.to_str().unwrap();
        assert_eq!(chosen(raw), Err("folder_not_chosen"));
        let uri = format!("file://{}", raw.replace(' ', "%20"));
        assert_eq!(answer(Some(vec![uri])).unwrap()["folder"], json!(raw));
        assert_eq!(chosen(raw), Ok(root.clone()));
        assert_eq!(answer(None).unwrap(), json!({"folder": null}));
        let saved = super::super::store(
            &json!({"filename": "a/../b.txt", "data": "", "folder": raw}),
            b"hi",
        )
        .unwrap();
        assert_eq!(saved["path"], json!(root.join("b.txt")));
        assert_eq!(std::fs::read(root.join("b.txt")).unwrap(), b"hi");
        let elsewhere = json!({"filename": "x.txt", "data": "", "folder": "/tmp"});
        assert_eq!(
            super::super::store(&elsewhere, b"no"),
            Err("folder_not_chosen")
        );
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(chosen(raw), Err("folder_missing"));
    }
}
