fn main() {
    println!("cargo:rerun-if-changed=icons"); // or a new icon would not reach the program
    tauri_build::build()
}
