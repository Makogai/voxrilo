//! The model manifest, and downloads that only ever publish verified files.

use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

const REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    file: &'static str,
    pub size: u64,
    sha256: &'static str,
}

/// All are multilingual and MIT licensed; see docs/MODEL-LICENSES.md.
/// A static, so that models can be compared by address.
pub static MODELS: [Model; 3] = [
    Model {
        id: "fast",
        name: "Fast",
        file: "ggml-base-q5_1.bin",
        size: 59_707_625,
        sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
    },
    Model {
        id: "balanced",
        name: "Balanced",
        file: "ggml-small-q8_0.bin",
        size: 264_464_607,
        sha256: "49c8fb02b65e6049d5fa6c04f81f53b867b5ec9540406812c643f177317f779f",
    },
    Model {
        id: "accurate",
        name: "Accurate",
        file: "ggml-large-v3-turbo-q8_0.bin",
        size: 874_188_075,
        sha256: "317eb69c11673c9de1e1f0d459b253999804ec71ac4c23c17ecf5fbe24e259a1",
    },
];

#[derive(Debug)]
pub enum DownloadError {
    Io(io::Error),
    Network(String),
    /// Size or checksum differ from the manifest; the file was discarded.
    Corrupt,
    Cancelled,
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "The model could not be saved: {e}"),
            Self::Network(e) => write!(f, "The model could not be downloaded: {e}"),
            Self::Corrupt => f.write_str("The downloaded model was damaged and has been removed."),
            Self::Cancelled => f.write_str("The download was cancelled."),
        }
    }
}

impl std::error::Error for DownloadError {}

impl From<io::Error> for DownloadError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl Model {
    pub fn by_id(id: &str) -> Option<&'static Self> {
        MODELS.iter().find(|m| m.id == id)
    }

    pub fn path(&self, folder: &Path) -> PathBuf {
        folder.join(self.file)
    }

    /// Files are verified before they get their final name, so a size check is
    /// enough here; hashing on every start would cost up to a second.
    pub fn is_installed(&self, folder: &Path) -> bool {
        fs::metadata(self.path(folder)).is_ok_and(|m| m.len() == self.size)
    }

    fn url(&self) -> String {
        format!(
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/{REVISION}/{}",
            self.file
        )
    }

    /// Downloads, resuming a partial file, then verifies and publishes it.
    pub fn download(
        &self,
        folder: &Path,
        cancel: &AtomicBool,
        progress: impl FnMut(u64),
    ) -> Result<(), DownloadError> {
        self.fetch(&self.url(), folder, cancel, progress)
    }

    fn fetch(
        &self,
        url: &str,
        folder: &Path,
        cancel: &AtomicBool,
        mut progress: impl FnMut(u64),
    ) -> Result<(), DownloadError> {
        fs::create_dir_all(folder)?;
        let staged = self.path(folder).with_extension("part");
        let mut have = fs::metadata(&staged).map_or(0, |m| m.len());
        if have > self.size {
            fs::remove_file(&staged)?;
            have = 0;
        }
        if have < self.size {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .tls_config(secure_connections())
                .timeout_connect(Some(Duration::from_secs(15)))
                .timeout_recv_response(Some(Duration::from_secs(30)))
                .timeout_global(Some(Duration::from_secs(3600)))
                .build()
                .into();
            let mut request = agent.get(url);
            if have > 0 {
                request = request.header("Range", format!("bytes={have}-"));
            }
            let response = request
                .call()
                .map_err(|e| DownloadError::Network(e.to_string()))?;
            // A server that ignores Range sends the whole file with status 200.
            let resumed = response.status().as_u16() == 206;
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .append(resumed)
                .truncate(!resumed)
                .open(&staged)?;
            if !resumed {
                have = 0;
            }
            // One extra byte reveals an oversized reply without storing all of it.
            let mut body = response
                .into_body()
                .into_reader()
                .take(self.size - have + 1);
            let mut buffer = vec![0; 64 * 1024];
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(DownloadError::Cancelled);
                }
                let n = body
                    .read(&mut buffer)
                    .map_err(|e| DownloadError::Network(e.to_string()))?;
                if n == 0 {
                    break;
                }
                file.write_all(&buffer[..n])?;
                have += n as u64;
                progress(have);
            }
            file.sync_all()?;
            if have < self.size {
                return Err(DownloadError::Network("the connection ended early".into()));
            }
        }
        if have != self.size || sha256(&staged)? != self.sha256 {
            fs::remove_file(&staged)?;
            return Err(DownloadError::Corrupt);
        }
        fs::rename(&staged, self.path(folder))?;
        Ok(())
    }
}

/// The library never picks the system's own implementation by itself.
fn secure_connections() -> TlsConfig {
    let config = TlsConfig::builder();
    if cfg!(target_os = "linux") {
        config.build()
    } else {
        config
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build()
    }
}

fn sha256(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::BufRead, io::BufReader, net::TcpListener, thread};

    const BODY: &[u8] = b"hello voxrilo";
    const TEST_MODEL: Model = Model {
        id: "test",
        name: "Test",
        file: "test.bin",
        size: 13,
        sha256: "PLACEHOLDER",
    };

    struct TempFolder(PathBuf);
    impl TempFolder {
        fn new(name: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("voxrilo-dl-{}-{name}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
    }
    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Serves one request; honors Range unless told otherwise.
    fn serve(
        body: &'static [u8],
        honor_range: bool,
    ) -> (String, thread::JoinHandle<Option<usize>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/m", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut range = None;
            for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                let line = line.unwrap().to_lowercase();
                if let Some(v) = line.strip_prefix("range: bytes=") {
                    range = v.trim_end_matches('-').parse::<usize>().ok();
                }
                if line.is_empty() {
                    break;
                }
            }
            let (status, part) = match range.filter(|_| honor_range) {
                Some(from) => ("206 Partial Content", &body[from..]),
                None => ("200 OK", body),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n",
                part.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(part).unwrap();
            range
        });
        (url, server)
    }

    fn model() -> Model {
        // Leaked so that the static manifest type can hold a computed digest.
        let digest: String = Sha256::digest(BODY)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Model {
            sha256: digest.leak(),
            ..TEST_MODEL
        }
    }

    /// The other tests use plain HTTP, which says nothing about secure connections.
    #[test]
    #[ignore = "downloads 60 MB"]
    fn real_model_downloads() {
        let folder = TempFolder::new("real");
        let model = Model::by_id("fast").unwrap();
        model
            .download(&folder.0, &AtomicBool::new(false), |_| {})
            .unwrap();
        assert!(model.is_installed(&folder.0));
    }

    #[test]
    fn verified_download_is_published() {
        let folder = TempFolder::new("ok");
        let (url, server) = serve(BODY, true);
        let mut seen = 0;
        model()
            .fetch(&url, &folder.0, &AtomicBool::new(false), |n| seen = n)
            .unwrap();
        server.join().unwrap();
        assert!(model().is_installed(&folder.0));
        assert_eq!(seen, 13);
        assert!(!folder.0.join("test.part").exists());
    }

    #[test]
    fn interrupted_download_resumes() {
        let folder = TempFolder::new("resume");
        fs::write(folder.0.join("test.part"), &BODY[..5]).unwrap();
        let (url, server) = serve(BODY, true);
        model()
            .fetch(&url, &folder.0, &AtomicBool::new(false), |_| {})
            .unwrap();
        assert_eq!(server.join().unwrap(), Some(5));
        assert_eq!(fs::read(folder.0.join("test.bin")).unwrap(), BODY);
    }

    #[test]
    fn server_without_range_support_restarts_cleanly() {
        let folder = TempFolder::new("norange");
        fs::write(folder.0.join("test.part"), b"junk").unwrap();
        let (url, server) = serve(BODY, false);
        model()
            .fetch(&url, &folder.0, &AtomicBool::new(false), |_| {})
            .unwrap();
        server.join().unwrap();
        assert_eq!(fs::read(folder.0.join("test.bin")).unwrap(), BODY);
    }

    #[test]
    fn altered_or_oversized_file_is_discarded() {
        for (name, body) in [
            ("altered", b"HELLO voxrilo".as_slice()),
            ("big", b"hello voxrilo+++"),
        ] {
            let folder = TempFolder::new(name);
            let (url, server) = serve(body, true);
            let result = model().fetch(&url, &folder.0, &AtomicBool::new(false), |_| {});
            server.join().unwrap();
            assert!(
                matches!(result, Err(DownloadError::Corrupt)),
                "{name}: {result:?}"
            );
            assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 0, "{name}");
        }
    }

    #[test]
    fn short_reply_is_kept_for_resuming() {
        let folder = TempFolder::new("short");
        let (url, server) = serve(&BODY[..6], true);
        let result = model().fetch(&url, &folder.0, &AtomicBool::new(false), |_| {});
        server.join().unwrap();
        assert!(matches!(result, Err(DownloadError::Network(_))));
        assert!(!model().is_installed(&folder.0));
        assert_eq!(fs::read(folder.0.join("test.part")).unwrap(), &BODY[..6]);
    }

    #[test]
    fn manifest_ids_are_unique() {
        for m in &MODELS {
            assert_eq!(
                MODELS
                    .iter()
                    .filter(|o| o.id == m.id || o.file == m.file)
                    .count(),
                1
            );
            assert_eq!(m.sha256.len(), 64);
        }
    }
}
