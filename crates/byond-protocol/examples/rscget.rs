//! rscget PORT DIR ID[,ID..]: fetch resource files by number into DIR.
use byond_protocol::driver::{Event, GameSession};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut gs = GameSession::connect(([127, 0, 0, 1], a[1].parse::<u16>().unwrap()).into(), b"").unwrap();
    gs.ready().unwrap();
    let mut left = a[3].split(',').count();
    gs.request_files(a[3].split(',').map(|s| s.parse().unwrap()));
    let start = std::time::Instant::now();
    while left > 0 && start.elapsed().as_secs() < 60 {
        for e in gs.drain(20) {
            if let Event::File { id, data } = e {
                left -= 1;
                println!("{id}: {:?} bytes after {} ms", data.as_ref().map(Vec::len), start.elapsed().as_millis());
                data.map(|d| std::fs::write(format!("{}/{id}", a[2]), d).unwrap());
            }
        }
    }
}
