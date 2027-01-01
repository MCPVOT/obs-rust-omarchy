//! obs-close — close the OBS-Studio-Rust window cleanly (ConfirmOnExit=false).
use obs_rust_cli::{hypr_env, request_obs_close};

fn main() {
    hypr_env();
    match request_obs_close() {
        Some(a) => println!("obs-close: closed {a}"),
        None => println!("obs-close: OBS not running"),
    }
}
