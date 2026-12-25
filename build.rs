fn main() {
    // Ensure web/dist exists on clean checkouts so rust-embed compiles before Vite builds.
    let _ = std::fs::create_dir_all("web/dist");
    println!("cargo:rerun-if-changed=web/dist");
}
