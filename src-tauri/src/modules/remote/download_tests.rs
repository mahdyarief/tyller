//! A browser download of a server's file or folder: the grant checks the
//! server's paths (canonical, inside the authorized root, no secrets), and
//! the bytes come back over the agent, never from this machine.

use std::io::Cursor;

use tyller_workspace_core::env::{SshHost, WorkspaceEnv};
use tyller_workspace_core::workspace::{ReadRequest, Workspace};

use super::testing::connected;
use crate::modules::web_remote::app::download::{
    write_zip, DownloadGrantInfo, DownloadGrants, DownloadKind, ZipSource,
};
use crate::modules::workspace::{backend_for, WorkspaceRegistry};

struct Remote {
    _dir: tempfile::TempDir,
    root: String,
    outside: String,
    env: WorkspaceEnv,
}

fn remote(name: &str) -> Remote {
    let host: SshHost = connected(name);
    let env = WorkspaceEnv::Ssh { host };
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_string_lossy().replace('\\', "/");
    std::fs::create_dir_all(format!("{base}/root/src")).unwrap();
    std::fs::create_dir_all(format!("{base}/outside")).unwrap();
    std::fs::write(format!("{base}/root/src/main.ts"), "export {};\n").unwrap();
    std::fs::write(format!("{base}/root/README.md"), "# hi\n").unwrap();
    std::fs::write(format!("{base}/root/.env"), "SECRET=1\n").unwrap();
    std::fs::write(format!("{base}/outside/secret.txt"), "no").unwrap();
    let registry = WorkspaceRegistry::default();
    let root = registry
        .authorize_in(&env, &format!("{base}/root"))
        .unwrap();
    let outside = format!("{}/outside", root.trim_end_matches("/root"));
    Remote {
        _dir: dir,
        root,
        outside,
        env,
    }
}

impl Remote {
    fn at(&self, rel: &str) -> String {
        format!("{}/{rel}", self.root)
    }

    fn ws(&self) -> std::sync::Arc<dyn Workspace> {
        backend_for(&self.env)
    }
}

fn grant(r: &Remote, paths: &[String]) -> Result<DownloadGrantInfo, String> {
    DownloadGrants::default().grant(
        paths,
        &r.env,
        "device",
        std::time::Instant::now(),
    )
}

fn zip_entry_names(bytes: &[u8]) -> Vec<String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    (0..archive.len())
        .map(|index| {
            archive
                .by_index(index)
                .unwrap()
                .name()
                .unwrap()
                .trim_end_matches('/')
                .to_string()
        })
        .collect()
}

#[test]
fn a_typescript_file_and_a_folder_download_from_the_server() {
    let r = remote("download");
    let file = r.at("src/main.ts");

    let info = grant(&r, std::slice::from_ref(&file)).unwrap();
    assert_eq!(info.kind, DownloadKind::File);
    assert_eq!(info.name, "main.ts");
    let granted = r.ws();
    let read = granted
        .read(
            &file,
            ReadRequest {
                offset: 0,
                limit: 4096,
            },
        )
        .unwrap();
    assert_eq!(read.bytes, b"export {};\n");

    let folder = r.at("src");
    let info = grant(&r, std::slice::from_ref(&folder)).unwrap();
    assert_eq!(info.kind, DownloadKind::Zip);
    assert_eq!(info.name, "src.zip");

    let mut bytes = Vec::new();
    let sources = [ZipSource {
        path: granted.canonicalize(&folder).unwrap(),
        prefix: String::new(),
        dir: true,
    }];
    write_zip(&*r.ws(), &sources, &mut bytes).unwrap();
    assert_eq!(zip_entry_names(&bytes), vec!["main.ts".to_string()]);
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut archive.by_name("main.ts").unwrap(), &mut text).unwrap();
    assert_eq!(text, "export {};\n");
}

#[test]
fn the_server_refuses_a_secret_or_a_path_outside_the_root() {
    let r = remote("download-refuse");
    assert!(grant(&r, &[r.at(".env")]).is_err());
    assert!(grant(&r, &[format!("{}/secret.txt", r.outside)]).is_err());
}
