// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Single-instance routing on the desktop session bus.
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use zbus::Connection;
use zbus::fdo::RequestNameFlags;

use super::DesktopEvent;
use super::Portal;

const NAME: &str = "io.github.AkiraMiyakoda.r9view";
const OBJECT: &str = "/io/github/AkiraMiyakoda/r9view";
const INTERFACE: &str = "io.github.AkiraMiyakoda.r9view.Application1";

struct Application(Arc<dyn Fn(DesktopEvent) -> bool + Send + Sync>);

#[zbus::interface(name = "io.github.AkiraMiyakoda.r9view.Application1")]
impl Application {
    // An empty byte array requests activation without replacing the current image.
    fn open(&self, path: Vec<u8>, token: String) -> bool {
        let path = if path.is_empty() {
            None
        } else {
            if path[0] != b'/' || path.contains(&0) {
                return false;
            }
            Some(PathBuf::from(OsString::from_vec(path)))
        };
        (self.0)(DesktopEvent::Activate(path, token))
    }
}

impl Application {
    async fn register(self, path: Option<&Path>) -> r9view::Result<Option<Connection>> {
        let bus = Connection::session().await?;
        bus.object_server().at(OBJECT, self).await?;
        match bus.request_name_with_flags(NAME, RequestNameFlags::DO_NOT_QUEUE).await {
            Ok(_) => return Ok(Some(bus)),
            Err(zbus::Error::NameTaken) => {}
            Err(e) => return Err(e.into()),
        }

        let bytes = path
            .map(std::path::absolute)
            .transpose()?
            .map(|p| p.into_os_string().into_vec())
            .unwrap_or_default();
        let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
        let reply = bus
            .call_method(Some(NAME), OBJECT, Some(INTERFACE), "Open", &(bytes, token))
            .await?;
        if !reply.body().deserialize::<bool>()? {
            return Err("viewer rejected request".into());
        }
        Ok(None)
    }
}

impl Portal {
    pub(crate) fn forward_or_register(&mut self, path: Option<&Path>) -> bool {
        let service = Application(self.emit.clone());
        let result = self
            .runtime
            .block_on(async { tokio::time::timeout(Duration::from_secs(5), service.register(path)).await? });
        match result {
            Ok(None) => true,
            Ok(connection) => {
                self.instance = connection;
                false
            }
            Err(e) => {
                eprintln!("Single instance: {e}");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_and_unix_paths() {
        let (tx, rx) = std::sync::mpsc::channel();
        let app = Application(Arc::new(move |event| tx.send(event).is_ok()));
        assert!(app.open(vec![], "token".into()));
        assert!(matches!(rx.try_recv(), Ok(DesktopEvent::Activate(None, token)) if token == "token"));
        assert!(!app.open(b"relative".to_vec(), String::new()));
        assert!(!app.open(b"/bad\0name".to_vec(), String::new()));
        let name = b"/tmp/test-\xff.png";
        assert!(app.open(name.to_vec(), String::new()));
        assert!(
            matches!(rx.try_recv(), Ok(DesktopEvent::Activate(Some(path), _)) if path.as_os_str().as_encoded_bytes() == name)
        );
    }

    #[test]
    #[ignore = "run under dbus-run-session with a private session bus"]
    fn private_bus_forwarding() -> r9view::Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        runtime.block_on(async {
            let (tx, rx) = std::sync::mpsc::channel();
            let primary = Application(Arc::new(move |event| tx.send(event).is_ok()));
            let _owner = primary.register(None).await?.expect("private bus");
            for path in [Some(Path::new("relative/image.png")), None] {
                let other = Application(Arc::new(|_| false));
                assert!(other.register(path).await?.is_none());
                let DesktopEvent::Activate(received, _) = rx.try_recv()? else {
                    panic!()
                };
                assert_eq!(received, path.map(std::path::absolute).transpose()?);
            }
            Ok(())
        })
    }
}
