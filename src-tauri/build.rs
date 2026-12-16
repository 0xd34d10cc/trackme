use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

fn main() {
    let name = "discord-games.json.gz";
    println!("cargo:rerun-if-changed={name}");
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR")).join(name);
    match fs::copy(name, &output) {
        Ok(_) => {}
        // Standalone Cargo checks and development can run before the first refresh.
        Err(error) if error.kind() == ErrorKind::NotFound => {
            fs::write(output, []).expect("write empty game catalog");
        }
        Err(error) => panic!("could not embed game catalog: {error}"),
    }
    tauri_build::build();
}
