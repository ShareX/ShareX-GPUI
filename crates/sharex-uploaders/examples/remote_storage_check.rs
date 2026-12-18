//! Runs every Remote storage browser operation against the servers an `UploadersConfig.json` names: each FTP, FTPS and
//! SFTP account, and Amazon S3 when its settings are filled in. It works in a new folder `sharex-check-<time>` under
//! each provider's root, and removes it again at the end.
//!
//! ```sh
//! cargo run -p sharex-uploaders --example remote_storage_check -- path/to/UploadersConfig.json [known_hosts]
//! ```
//!
//! SFTP trusts a host key on first use and keeps it in `known_hosts` (a file in the temporary folder by default).
//! Credentials must be in the file as plain text: this does not read the secret store.

use sharex_uploaders::UploadData;
use sharex_uploaders::remote::TransferOptions;
use sharex_uploaders::remote_storage::{self, RemoteStorageItem, RemoteStorageProvider};
use sharex_uploaders::{Job, UploadersConfig};
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(config_path) = args.next() else {
        eprintln!("usage: remote_storage_check <UploadersConfig.json> [known_hosts]");
        std::process::exit(2);
    };
    let known_hosts = args.next().map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("sharex-check-known-hosts"));
    let text = std::fs::read_to_string(&config_path).expect("read the config");
    let config: UploadersConfig = serde_json::from_str(text.trim_start_matches('\u{feff}')).expect("parse the config");
    let options = TransferOptions { known_hosts: Some(known_hosts), ..TransferOptions::default() };

    let mut providers: Vec<Box<dyn RemoteStorageProvider>> =
        config.ftp_account_list.iter().map(|a| remote_storage::ftp_provider(a.clone(), options.clone(), true)).collect();
    if !config.amazon_s3_settings.bucket.as_deref().unwrap_or_default().is_empty() {
        providers.push(remote_storage::s3_provider(config.amazon_s3_settings.clone(), true));
    }
    let mut failed = 0;
    for provider in &providers {
        println!("== {}", provider.display_name());
        match check(provider.as_ref()) {
            Ok(()) => println!("   ok"),
            Err(e) => {
                failed += 1;
                println!("   FAILED: {e}");
            }
        }
    }
    std::process::exit(if failed == 0 { 0 } else { 1 });
}

fn find(provider: &dyn RemoteStorageProvider, job: &Job, folder: &str, name: &str) -> Result<RemoteStorageItem, String> {
    let items = provider.items(job, folder).map_err(|e| format!("list {folder}: {e:?}"))?;
    items.into_iter().find(|i| i.name == name).ok_or_else(|| format!("{name} is not listed in {folder}"))
}

fn check(provider: &dyn RemoteStorageProvider) -> Result<(), String> {
    let job = Job::default();
    let root = provider.root_path();
    let listed = provider.items(&job, &root).map_err(|e| format!("list the root: {e:?}"))?;
    println!("   root {:?}: {} items", provider.display_path(&root), listed.len());

    let folder_name = format!("sharex-check-{}", chrono::Utc::now().format("%Y%m%d%H%M%S"));
    provider.create_folder(&job, &root, &folder_name).map_err(|e| format!("create folder: {e:?}"))?;
    let folder = find(provider, &job, &root, &folder_name)?;
    println!("   created {}", folder.path);

    let data = b"ShareX remote storage check\n";
    provider.upload(&job, &folder.path, "a.txt", &UploadData::from(data)).map_err(|e| format!("upload: {e:?}"))?;
    let file = find(provider, &job, &folder.path, "a.txt")?;
    println!("   uploaded {} ({:?} bytes, modified {:?})", file.path, file.size, file.modified);
    if file.size.is_some_and(|s| s != data.len() as u64) {
        return Err(format!("the listed size is {:?}, not {}", file.size, data.len()));
    }
    if !provider.has_children(&job, &folder).map_err(|e| format!("has children: {e:?}"))? {
        return Err("the folder with a file in it says it has no children".into());
    }

    provider.rename(&job, &file, "b.txt").map_err(|e| format!("rename: {e:?}"))?;
    let renamed = find(provider, &job, &folder.path, "b.txt")?;
    if find(provider, &job, &folder.path, "a.txt").is_ok() {
        return Err("the old name is still listed after the rename".into());
    }
    let mut downloaded = Vec::new();
    provider.download(&job, &renamed, &mut downloaded).map_err(|e| format!("download: {e:?}"))?;
    if downloaded != data {
        return Err(format!("downloaded {} bytes that differ from the upload", downloaded.len()));
    }
    println!("   renamed and downloaded {}; URL {:?}", renamed.path, provider.url(&renamed));

    provider.delete(&job, &renamed).map_err(|e| format!("delete the file: {e:?}"))?;
    if provider.has_children(&job, &folder).map_err(|e| format!("has children: {e:?}"))? {
        return Err("the folder still has children after the delete".into());
    }
    provider.delete(&job, &folder).map_err(|e| format!("delete the folder: {e:?}"))?;
    if find(provider, &job, &root, &folder_name).is_ok() {
        return Err("the folder is still listed after the delete".into());
    }
    println!("   deleted the file and the folder");
    Ok(())
}
