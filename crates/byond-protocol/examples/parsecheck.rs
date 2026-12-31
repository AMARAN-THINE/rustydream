fn main() {
    for line in std::io::stdin().lines() {
        let line = line.unwrap();
        let parts: Vec<&str> = line.splitn(3, ' ').collect();
        if parts[0] != "26" { continue; }
        let f: Vec<u8> = parts[2].replace(' ', "").as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect();
        match byond_protocol::datum::parse(&f) {
            Some(d) => println!("ref={:#x} name={:?} family={:?} overlays={:?} image={:?}",
                d.reference, d.name, d.text, d.overlays, d.pixel),
            None => println!("PARSE FAIL len={} first16={}", f.len(),
                f.iter().take(16).map(|b| format!("{:02x}", b)).collect::<Vec<_>>().join(" ")),
        }
    }
}
