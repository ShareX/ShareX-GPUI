//! One integration test binary. Each former top-level `tests/<name>.rs` runs as a module of this
//! binary, so the crate links a single test executable instead of one per file. Fixtures stay in
//! `tests/fixtures/`, reached from here as `../fixtures`.

mod azure;
mod b2;
mod box_refresh_race;
mod byte_roundtrip;
mod cloud_uploaders;
mod config_roundtrip;
mod custom_upload;
mod dropbox;
mod email;
mod file_hosts;
mod ftp;
mod gist;
mod google_uploaders;
mod history_route_snapshot;
mod imgur;
mod instance_oauth;
mod instances;
mod migration_fixtures;
mod oauth;
mod oauth_null_roundtrip;
mod oauth_signin;
mod protected;
mod proxy;
mod redirects;
mod routes;
mod s3;
mod secret_isolation;
mod sftp;
mod shorteners;
mod support;
mod text_hosts;
