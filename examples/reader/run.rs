fn main() {
    if let Err(error) = reader::run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
