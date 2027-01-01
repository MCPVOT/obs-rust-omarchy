//! obs-open — focus the OBS-Studio-Rust window, or launch it in obs.slice if closed.
use obs_rust_cli::{hypr_dispatch, hypr_env, launch_obs, obs_window_address};

fn main() {
    hypr_env();
    match obs_window_address() {
        Some(a) => {
            hypr_dispatch(&format!("hl.dsp.focus({{ window = \"address:{a}\" }})"));
            println!("obs-open: focused");
        }
        None => match launch_obs() {
            Ok(unit) => println!("obs-open: launched ({unit})"),
            Err(e) => {
                eprintln!("obs-open: {e}");
                std::process::exit(1);
            }
        },
    }
}
