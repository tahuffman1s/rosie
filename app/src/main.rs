//! Rosie. `rosie` on the device; `rosie --sim OUT.png` draws the first screen to a file.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--sim") {
        let (_platform, state) = rosie_platform::sim::headless();
        let out = args.get(2).map(String::as_str).unwrap_or("rosie.png");
        state.borrow().save_png(std::path::Path::new(out)).expect("write png");
        return;
    }
    match rosie_platform::eros::open() {
        Ok(_) => {}
        Err(e) => {
            eprintln!("rosie: {e}");
            std::process::exit(1);
        }
    }
}
