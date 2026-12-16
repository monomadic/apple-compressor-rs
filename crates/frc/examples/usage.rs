//! Print FRC's processing profile ("usage") for each WIDTHxHEIGHT argument.
fn main() {
    for arg in std::env::args().skip(1) {
        let (w, h) = arg.split_once('x').expect("WIDTHxHEIGHT");
        let (w, h): (usize, usize) = (w.parse().unwrap(), h.parse().unwrap());
        match frc::usage_for_size(w, h) {
            Ok(u) => println!("{w}x{h} usage {u}"),
            Err(e) => println!("{w}x{h} error {e}"),
        }
    }
}
