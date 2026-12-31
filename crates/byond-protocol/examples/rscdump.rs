fn main() {
    let port: u16 = std::env::args().nth(1).unwrap().parse().unwrap();
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut gs = byond_protocol::driver::GameSession::connect(addr, b"").unwrap();
    let bundle = gs.fetch_rsc_bundle(800).unwrap();
    eprintln!("bundle {} bytes", bundle.len());
    let file = byond_protocol::rsc::RscFile::parse(&bundle).expect("container");
    eprintln!("flags {:#x} key {:#010x} entries:", file.flags, file.content_key);
    for (i, e) in file.entries.iter().enumerate() {
        eprintln!("  [{i}] {} ({} bytes)", e.name, e.data.len());
    }
}
