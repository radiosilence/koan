fn main() {
    if let Err(error) = sando::build::configure() {
        panic!("{error}");
    }
}
