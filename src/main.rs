fn main() {
    if let Err(err) = xtream::run() {
        eprintln!("xtream: {err}");
        std::process::exit(1);
    }
}
